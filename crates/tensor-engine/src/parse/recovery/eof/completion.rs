//! EOF potential-reduction classification, reservation counting, and reachability filtering.
//! Layer 1 of `eof/*` above `primitives` (strictly acyclic).

use super::super::facts::VERSION_INDEX_CAP;
use super::super::machine::{Head, Machine, Observation, StackValue};
use super::super::trace::{self, RecoveryEvent};
use super::primitives::{
    completes_accepting_document, insertion_versions, is_unnamed_literal, journal_reduce_actions,
    top_non_extra,
};
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, SymbolId};
use crate::parse::input::Input;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

/// Classification of whether a fresh EOF head with shifts should keep its raw leaf or
/// expand potential reductions.
pub(in crate::parse::recovery) enum EofCompletion {
    Ordinary,
    Raw,
    ProjectOperand(Option<Action>),
    CompleteHandle(StackValue),
}

/// Count additional version-table heads reserved while a MISSING insertion is resolved at EOF.
/// A head whose `END` column is directly populated and observes the held EOF reduces in place;
/// other heads expose all distinct non-empty reductions across `table.action_cells(state)` up to
/// `limit`.
pub(in crate::parse::recovery) fn count_eof_missing_copies(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    raw_inserted: Head,
    held: Option<Observation>,
    limit: usize,
) -> Result<usize, Refusal> {
    let cap = limit.max(1);
    let end_byte = input.end_byte();
    let mut queue = Vec::with_capacity(cap);
    queue.push(raw_inserted);
    let mut cursor = 0;
    while cursor < queue.len() && queue.len() < cap {
        let base = queue[cursor];
        let state = machine.arena.stack(base.stack).value.state;
        work.require(base.cursor.pos as usize, 1)?;
        let end_direct = !machine.language().table.actions(state, END).is_empty()
            && (held.is_some_and(|h| {
                input.observe_at(state, base.cursor, Phase::Recover) == Some((h.token, h.after))
            }) || base.cursor.pos == end_byte);
        work.require_checkpoint(base.cursor.pos as usize)?;
        if end_direct {
            cursor += 1;
            continue;
        }
        let mut actions: Vec<Action> = Vec::new();
        for (_, cell) in machine.language().table.action_cells(state) {
            work.require(base.cursor.pos as usize, 1)?;
            for &act in cell {
                if let Action::Reduce { child_count, .. } = act
                    && child_count > 0
                    && !actions.contains(&act)
                {
                    actions.push(act);
                }
            }
        }
        for act in actions {
            work.require(base.cursor.pos as usize, 1)?;
            let Some(reduced) = machine.apply_potential_reduce(base, act)? else {
                continue;
            };
            if completes_accepting_document(machine, reduced.stack)? {
                continue;
            }
            queue.push(reduced);
            if queue.len() >= cap {
                break;
            }
        }
        cursor += 1;
    }
    Ok(queue.len().saturating_sub(1))
}

fn is_longer_visible_prefix(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    seed: Head,
    slot: StackValue,
    look: Observation,
    production: u32,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let short = &language.productions[production as usize];
    let pos = seed.cursor.pos;
    Ok(slot.visible_weight == 1
        && slot.span.0 < slot.span.1
        && slot.flags & FLAG_EXTRA == 0
        && !slot.contained_err
        && slot.span.1 == pos
        && look.after.snapshot == seed.cursor.snapshot
        && !machine.is_nonterminal_or_aux(slot.symbol)
        && !language.is_named(slot.symbol)
        && short.rhs.as_ref() == [slot.symbol]
        && language.grammar_is_visible(short.lhs)
        && input.eof_after_observed_syntax(slot.span.0, pos)
        && machine.productions_of(short.lhs, pos)?.any(|longer| {
            longer.rhs.len() > 1
                && longer.rhs.starts_with(&short.rhs)
                && longer.children.starts_with(&short.children)
        }))
}

fn is_line_break_literal_handle(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    seed: Head,
    look: Observation,
    slot: StackValue,
    previous: Option<StackValue>,
    reds: &[Action],
) -> bool {
    let language = machine.language();
    let Some(body) = previous else {
        return false;
    };
    body.flags & FLAG_EXTRA == 0
        && !body.contained_err
        && body.span.0 < body.span.1
        && body.visible_weight > 0
        && slot.flags & FLAG_EXTRA == 0
        && !slot.contained_err
        && slot.span.1 == seed.cursor.pos
        && !language.is_visible(slot.symbol)
        && !machine.is_nonterminal_or_aux(slot.symbol)
        && look.after.snapshot == seed.cursor.snapshot
        && matches!(
            language.table.actions(body.state, slot.symbol),
            [Action::Shift { state, extra: false }] if *state == slot.state
        )
        && matches!(
            reds,
            [Action::Reduce { production, child_count: 2 }]
                if language.productions.get(*production as usize).is_some_and(|rule| {
                    language.grammar_is_visible(rule.lhs)
                        && rule.children.last().is_some_and(|c| c.alias.is_none() && c.field == 0)
                })
        )
        && input.shifted_line_break(slot.span.0, slot.span.1)
}

pub(in crate::parse::recovery) fn eof_completion(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    seed: Head,
    work: Work<'_>,
) -> Result<EofCompletion, Refusal> {
    let Some(look) = seed.look else {
        return Ok(EofCompletion::Ordinary);
    };
    let pos = seed.cursor.pos;
    let language = machine.language();
    let top_node = machine.arena.stack(seed.stack);
    let slot = top_node.value;
    let reds = machine.potential_reductions(slot.state)?;
    let has_shift = machine.state_has_shift(slot.state)?;
    let has_empty_suffix = match reds.first() {
        Some(&a) if has_shift => empty_suffix_completion(machine, Some(slot.state), a, pos, work)?,
        _ => false,
    };
    if !has_shift || has_empty_suffix {
        work.require_checkpoint(pos as usize)?;
        return Ok(EofCompletion::Ordinary);
    }
    work.require_checkpoint(pos as usize)?;
    if !reds.is_empty()
        && let Some(leaf) = eof_literal_before_extras(machine, input, seed, look, work)?
    {
        return Ok(EofCompletion::CompleteHandle(leaf));
    }
    let previous = top_node.parent.map(|pid| machine.arena.stack(pid).value);
    let observed = slot.visible_weight == 1 && slot.span.0 < slot.span.1;
    if let [
        action @ Action::Reduce {
            production,
            child_count: 1,
        },
    ] = reds
    {
        if is_longer_visible_prefix(machine, input, seed, slot, look, *production)? {
            work.require_checkpoint(pos as usize)?;
            return Ok(EofCompletion::Ordinary);
        }
        let short = &language.productions[*production as usize];
        let prev_sym = previous
            .filter(|s| s.flags & FLAG_EXTRA == 0)
            .map(|s| s.symbol);
        if short.dynamic_precedence < 0
            || (observed
                && crate::parse::actions::eof_unit_has_leaf(
                    language,
                    *action,
                    slot.symbol,
                    prev_sym,
                ))
        {
            return Ok(EofCompletion::ProjectOperand(None));
        }
    }
    if observed
        && let Some(caller) = previous
            .filter(|s| s.flags & FLAG_EXTRA == 0 && !machine.is_nonterminal_or_aux(s.symbol))
        && let Some(action) = crate::parse::actions::eof_operand_projection(
            language,
            reds,
            caller.state,
            pos,
            work.control(),
        )
    {
        work.require_checkpoint(pos as usize)?;
        return Ok(EofCompletion::ProjectOperand(Some(action)));
    }
    work.require_checkpoint(pos as usize)?;
    if is_line_break_literal_handle(machine, input, seed, look, slot, previous, reds) {
        work.require_checkpoint(pos as usize)?;
        return Ok(EofCompletion::CompleteHandle(slot));
    }
    let observed_literal = |v: StackValue| {
        is_unnamed_literal(machine, v.symbol) && input.ordinary_token(v.symbol, v.span.0, v.span.1)
    };
    let padded_literal = slot.span.1 == pos
        && pos < look.token.start
        && look.after.pos == input.end_byte()
        && look.after.snapshot == seed.cursor.snapshot
        && input.separator_span(pos, look.token.start)
        && observed_literal(slot);
    if !reds.is_empty()
        && slot.flags & FLAG_EXTRA == 0
        && !slot.contained_err
        && slot.span.0 < slot.span.1
        && slot.span.1 == pos
        && look.after.snapshot == seed.cursor.snapshot
        && (input.eof_after_observed_syntax(slot.span.0, pos) || padded_literal)
    {
        work.require_checkpoint(pos as usize)?;
        return Ok(EofCompletion::CompleteHandle(slot));
    }
    work.require_checkpoint(pos as usize)?;
    Ok(EofCompletion::Raw)
}

fn eof_literal_before_extras(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    seed: Head,
    look: Observation,
    work: Work<'_>,
) -> Result<Option<StackValue>, Refusal> {
    let pos = seed.cursor.pos;
    let last = machine.arena.stack(seed.stack).value;
    if last.flags & FLAG_EXTRA == 0
        || last.span.1 != pos
        || look.after.pos != input.end_byte()
        || look.after.snapshot != seed.cursor.snapshot
        || (pos < look.token.start && !input.separator_span(pos, look.token.start))
    {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    }
    let mut end = last.span.1;
    let mut cur = Some(seed.stack);
    while let Some(id) = cur {
        work.require(end as usize, 1)?;
        let node = machine.arena.stack(id);
        let s = node.value;
        if s.state != last.state
            || s.contained_err
            || s.span.0 >= s.span.1
            || s.span.1 > end
            || (s.span.1 < end && !input.separator_span(s.span.1, end))
        {
            work.require_checkpoint(end as usize)?;
            return Ok(None);
        }
        if s.flags & FLAG_EXTRA == 0 {
            let ok = is_unnamed_literal(machine, s.symbol)
                && input.ordinary_token(s.symbol, s.span.0, s.span.1);
            work.require_checkpoint(end as usize)?;
            return Ok(ok.then_some(s));
        }
        end = s.span.0;
        cur = node.parent;
    }
    Ok(None)
}

/// Filter EOF potential-reduction pasts for `ProjectOperand` / `CompleteHandle`.
pub(in crate::parse::recovery) fn filter_eof_potential_pasts(
    machine: &Machine<'_>,
    seed: Head,
    pasts: &mut Vec<Head>,
    projection: bool,
    observed_handle: Option<StackValue>,
    work: Work<'_>,
) -> Result<(), Refusal> {
    let language = machine.language();
    let pos = seed.cursor.pos;
    let seed_journal = seed.journal;
    let initial_dynamic = seed.dynamic;
    let extract_chain = |head: Head| -> Result<Vec<Action>, Refusal> {
        Ok(journal_reduce_actions(
            machine,
            head.journal,
            seed_journal,
            usize::MAX,
            false,
            pos,
            work,
        )?
        .1)
    };
    if projection {
        let leaf = top_non_extra(machine, seed.stack, pos, work)?.map(|(_, _, v)| v);
        let mut kept = Vec::with_capacity(pasts.len());
        for &past in pasts.iter() {
            let chain = extract_chain(past)?;
            let keep = chain.is_empty()
                || matches!(chain.as_slice(), [alias] if leaf.is_some_and(|l| {
                    crate::parse::actions::aliases_visible_leaf(language, *alias, l.symbol)
                }))
                || chain.iter().any(|&action| {
                    matches!(action, Action::Reduce { production, child_count: 2.. }
                    if language.productions.get(production as usize).is_some_and(|rule| {
                        language.is_visible(rule.lhs)
                            || past.dynamic < initial_dynamic
                            || rule.children.iter().any(|c| c.field != 0 || c.alias.is_some())
                    }))
                });
            if keep {
                kept.push(past);
            }
        }
        *pasts = kept;
    }
    if let Some(leaf) = observed_handle {
        let mut kept = Vec::with_capacity(pasts.len());
        for &past in pasts.iter() {
            let chain = extract_chain(past)?;
            let keep = chain.is_empty()
                || matches!(chain.as_slice(), [alias]
                    if crate::parse::actions::aliases_visible_leaf(language, *alias, leaf.symbol))
                || top_non_extra(machine, past.stack, pos, work)?.is_some_and(|(_, _, top)| {
                    !top.contained_err
                        && top.span.0 < leaf.span.0
                        && top.span.1 == leaf.span.1
                        && chain.iter().any(|&a| {
                            matches!(
                                a,
                                Action::Reduce {
                                    child_count: 2..,
                                    ..
                                }
                            )
                        })
                        && chain.iter().any(|&a| {
                            matches!(a, Action::Reduce { production, .. }
                            if language.productions.get(production as usize).is_some_and(|r| {
                                language.is_visible(r.lhs)
                                    || r.children.iter().any(|c| c.field != 0 || c.alias.is_some())
                            }))
                        })
                });
            if keep {
                kept.push(past);
            }
        }
        *pasts = kept;
    }
    Ok(())
}

pub(in crate::parse::recovery) fn empty_suffix_completion(
    machine: &Machine<'_>,
    grouped_at: Option<StateId>,
    action: Action,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let Action::Reduce { production, .. } = action else {
        return Ok(false);
    };
    let Some(short) = language.productions.get(production as usize) else {
        return Ok(false);
    };
    if short.rhs.is_empty() {
        return Ok(false);
    }
    let transparent =
        !language.is_visible(short.lhs) && short.children.iter().all(|c| c.alias.is_none());
    let grouping = if transparent {
        None
    } else {
        let Some(state) = grouped_at else {
            return Ok(false);
        };
        let mut opener = None;
        for (sym, cell) in language.table.action_cells(state) {
            work.require(pos as usize, cell.len().saturating_add(1))?;
            for &cand in cell {
                match cand {
                    Action::Shift {
                        state: target,
                        extra: false,
                    } => {
                        if opener.is_some_and(|prior| prior != (sym, target)) {
                            return Ok(false);
                        }
                        opener = Some((sym, target));
                    }
                    Action::Reduce { .. }
                        if !crate::parse::actions::same_node(language, cand, action) =>
                    {
                        return Ok(false);
                    }
                    Action::Deferred { .. } | Action::Accept => return Ok(false),
                    _ => {}
                }
            }
        }
        let Some((open, target)) = opener else {
            return Ok(false);
        };
        let Some(close) = machine.paired_closer(open) else {
            return Ok(false);
        };
        Some((open, close, target))
    };
    for longer in machine.productions_of(short.lhs, pos)? {
        work.require(pos as usize, short.rhs.len().saturating_add(1))?;
        let Some(suffix) = longer.rhs.strip_prefix(short.rhs.as_ref()) else {
            continue;
        };
        if suffix.is_empty() {
            continue;
        }
        let Some((open, close, target)) = grouping else {
            return Ok(true);
        };
        if !longer.children.starts_with(&short.children) {
            continue;
        }
        let matches_group = |rhs: &[SymbolId]| {
            let [first, next, ..] = rhs else {
                return false;
            };
            *first == open
                && rhs.last() == Some(&close)
                && (language.table.goto(target, *next).is_some()
                    || matches!(
                        language.table.actions(target, *next),
                        [Action::Shift { extra: false, .. }]
                    ))
        };
        if matches_group(suffix)
            || matches!(suffix, [only] if machine.productions_of(*only, pos)?.any(|p| matches_group(&p.rhs)))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Prune EOF potential-reduction pasts back to those reachable inside `insertion_versions`
/// when the EOF expansion overflows `VERSION_INDEX_CAP`.
pub(in crate::parse::recovery) fn retain_eof_reachable(
    machine: &mut Machine<'_>,
    seed: Head,
    pasts: &mut Vec<Head>,
    stored: usize,
    work: Work<'_>,
) -> Result<(), Refusal> {
    let pos = seed.cursor.pos;
    let versions = insertion_versions(machine, seed, stored, true, work)?;
    let versions_len = versions.len();
    let before_pasts = pasts.len();
    if stored.saturating_add(versions_len) <= VERSION_INDEX_CAP {
        trace::emit(|| RecoveryEvent::RetainEofReachable {
            pos,
            before_pasts,
            after_pasts: before_pasts,
            versions_len,
            cap: VERSION_INDEX_CAP,
        });
        return Ok(());
    }
    let keys: Vec<(Head, usize, StateId, &[Action])> = versions
        .iter()
        .map(|(head, chain)| {
            let node = machine.arena.stack(head.stack);
            (*head, node.height, node.value.state, chain.as_slice())
        })
        .collect();
    let seed_journal = seed.journal;
    let mut kept: Vec<Head> = Vec::with_capacity(pasts.len());
    for &past in pasts.iter() {
        work.require(pos as usize, keys.len().max(1))?;
        if past.journal == seed_journal {
            kept.push(past);
            continue;
        }
        let node = machine.arena.stack(past.stack);
        let (len, st) = (node.height, node.value.state);
        if keys
            .iter()
            .any(|&(_, klen, kst, _)| klen == len && kst == st)
        {
            kept.push(past);
            continue;
        }
        let (reached, past_chain) =
            journal_reduce_actions(machine, past.journal, seed_journal, 64, false, pos, work)?;
        if reached
            && !past_chain.is_empty()
            && let Some((v_head, klen, kst, _)) = keys
                .iter()
                .filter(|&&(_, _, _, vc)| {
                    !vc.is_empty() && vc.len() < past_chain.len() && past_chain.starts_with(vc)
                })
                .max_by_key(|&&(_, _, _, vc)| vc.len())
                .copied()
            && !kept.iter().any(|&kh| {
                let kn = machine.arena.stack(kh.stack);
                kn.height == klen && kn.value.state == kst
            })
        {
            kept.push(v_head);
        }
    }
    let after_pasts = kept.len();
    *pasts = kept;
    trace::emit(|| RecoveryEvent::RetainEofReachable {
        pos,
        before_pasts,
        after_pasts,
        versions_len,
        cap: VERSION_INDEX_CAP,
    });
    Ok(())
}
