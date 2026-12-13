//! Sibling observation of exercised return states and open recovery-quote tracking.
//!
//! Layer 1 inside `session/` (depends only on `context`).
//! Inspects sibling frontiers that returned or paused on the same leading skip chain,
//! including unary transparent-unit chains behind a parked shift, and tracks open
//! quote terminals shifted right after an in-session `ERROR`.

use super::super::facts::TRIAL_STEP_CAP;
use super::super::frontier::Frontier;
use super::super::machine::{
    Head, HeadPhase, JournalId, Machine, Observation, StackId, StackValue, Step,
};
use super::super::nominate::CohortPast;
use super::context::{MAX_UNIT_CHAIN, collect_leading_skips, first_two_non_extra_states};
use crate::control::{Refusal, Work};
use crate::language::{Language, ProductionInfo, SymbolId};
use crate::lexer::Token;
use crate::parse::deferred::ProbeCursor;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

struct PeerObsQuery<'a> {
    cursor: ProbeCursor,
    look: Observation,
    raw_skips: &'a [(Token, ProbeCursor, bool)],
}

#[derive(Default)]
struct PeerObsAcc {
    rejected: Vec<StateId>,
    returned: Vec<StateId>,
    shifts: Vec<(StateId, StateId, usize)>,
}

#[derive(Clone, Copy)]
struct RivalShiftTarget {
    below_state: StateId,
    current_state: StateId,
    next_state: StateId,
    symbol: SymbolId,
    shifted_caller: StateId,
    pos: u32,
}

/// Keep recovery open while a quote terminal shifted immediately after an in-session `ERROR`
/// remains open on the stack (`recover_versions_replay.rs:222-258`), preventing early exit
/// from zeroing `err_cost` before the quote closes or reaches EOF.
pub(super) fn recovery_quote(
    machine: &Machine<'_>,
    head: Head,
    held: Option<(StackId, Token)>,
    work: Work<'_>,
) -> Result<Option<(StackId, Token)>, Refusal> {
    let as_token = |v: StackValue| Token {
        symbol: v.symbol,
        start: v.span.0,
        end: v.span.1,
    };
    if let Some((held_id, open)) = held {
        let mut cur = Some(head.stack);
        while let Some(id) = cur {
            work.require(head.cursor.pos as usize, 1)?;
            let node = machine.arena.stack(id);
            if id == held_id && as_token(node.value) == open {
                return Ok(Some((held_id, open)));
            }
            cur = node.parent;
        }
    }
    let quote_id = head.stack;
    let quote_node = machine.arena.stack(quote_id);
    let Some(error_id) = quote_node.parent else {
        return Ok(None);
    };
    let error_node = machine.arena.stack(error_id);
    let Some(before_id) = error_node.parent else {
        return Ok(None);
    };
    let before = machine.arena.stack(before_id).value;
    let error = error_node.value;
    let quote = quote_node.value;
    let open = as_token(quote);
    let last_was_shift = head.journal.is_some_and(|jid| {
        matches!(
            machine.arena.journal(jid).step,
            Step::Shift { look, .. } if look.token == open
        )
    });
    let keep = before.flags & FLAG_EXTRA == 0
        && machine
            .language()
            .symbol(before.symbol)
            .is_some_and(|s| s.role == crate::language::SymbolRole::NonTerminal)
        && error.is_error_node
        && error.err_cost > 0
        && error.span.1 == open.start
        && quote.flags & FLAG_EXTRA == 0
        && open.start < open.end
        && open.end == head.cursor.pos
        && last_was_shift
        && machine.is_quote_terminal(open.symbol);
    Ok(keep.then_some((quote_id, open)))
}

fn peer_shift_target(machine: &Machine<'_>, peer: &Frontier, look: Observation) -> Option<StateId> {
    if !matches!(peer.head.phase, HeadPhase::Normal) || peer.head.cursor != look.after {
        return None;
    }
    let jid = peer.head.journal?;
    match machine.arena.journal(jid).step {
        Step::Shift {
            look: s_look,
            target,
            extra: false,
        } if s_look.token == look.token => Some(target),
        _ => None,
    }
}

pub(super) fn retire_replayed_activation(
    machine: &Machine<'_>,
    live: &mut [Frontier],
    work: Work<'_>,
) -> Result<(), Refusal> {
    if live.len() < 2 || !machine.language().scanner.has_delayed_bodies() {
        return Ok(());
    }
    for index in 0..live.len() {
        let returned = &live[index];
        let head = returned.head;
        if head.phase != HeadPhase::Normal || returned.alt.is_some() || head.in_extra() {
            continue;
        }
        for peer in live.iter() {
            work.require(head.cursor.pos as usize, 1)?;
            if peer.owner == returned.owner
                && peer.head.phase == HeadPhase::Normal
                && peer.head.journal != head.journal
                && machine
                    .shared_return(head, peer.head, work)?
                    .is_some_and(|r| r.replayed_activation())
            {
                live[index].head.phase = HeadPhase::Halted;
                break;
            }
        }
    }
    Ok(())
}

fn find_return_in_journal(
    machine: &Machine<'_>,
    start: Option<JournalId>,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(StateId, Option<JournalId>)>, Refusal> {
    let mut cur = start;
    for _ in 0..TRIAL_STEP_CAP {
        let Some(jid) = cur else { break };
        work.require(pos as usize, 1)?;
        let node = machine.arena.journal(jid);
        if let Step::Return { caller_state, .. } = node.step {
            return Ok(Some((caller_state, node.parent)));
        }
        cur = node.parent;
    }
    Ok(None)
}

fn inspect_observed_peer(
    machine: &Machine<'_>,
    peer: &Frontier,
    peer_index: usize,
    query: &PeerObsQuery<'_>,
    acc: &mut PeerObsAcc,
    work: Work<'_>,
) -> Result<(), Refusal> {
    let shifted = peer_shift_target(machine, peer, query.look);
    let rejected_here = matches!(peer.head.phase, HeadPhase::PausedAtError)
        && peer.head.cursor == query.cursor
        && peer
            .head
            .look
            .is_some_and(|l| (l.token, l.after) == (query.look.token, query.look.after));
    if shifted.is_none() && !rejected_here {
        return Ok(());
    }
    let Some((ret_state, ret_parent)) =
        find_return_in_journal(machine, peer.head.journal, query.cursor.pos, work)?
    else {
        return Ok(());
    };
    let peer_skips = collect_leading_skips(machine, ret_parent, None, query.cursor.pos, work)?;
    if peer_skips.is_empty()
        || query.raw_skips.get(..peer_skips.len()) != Some(peer_skips.as_slice())
    {
        return Ok(());
    }
    match (
        shifted,
        machine
            .language()
            .table
            .actions(ret_state, query.look.token.symbol),
    ) {
        (None, [Action::Deferred { .. }]) => acc.rejected.push(ret_state),
        (Some(_), [Action::Shift { extra: false, .. }]) => acc.returned.push(ret_state),
        _ => {}
    }
    if let Some(target) = shifted
        && let Some((_, caller_state)) =
            first_two_non_extra_states(machine, peer.head.stack, query.cursor.pos, work)?
    {
        acc.shifts.push((caller_state, target, peer_index));
    }
    Ok(())
}

/// A skip and a return from the same ERROR island can advance in the same round.
/// Record which callers sibling frontiers have already exercised on `look`
/// (`recover_versions_finish_cost::observed_return_states`).
pub(super) fn observed_return_states(
    machine: &Machine<'_>,
    live: &[Frontier],
    cohort: &[CohortPast],
    index: usize,
    look: Observation,
    work: Work<'_>,
) -> Result<Vec<StateId>, Refusal> {
    let mut covered = Vec::new();
    let raw = &live[index];
    if live.len() < 2 || raw.island_skips == 0 || look.token.start == look.token.end {
        return Ok(covered);
    }
    let HeadPhase::ErrorMode(current_island) = raw.head.phase else {
        return Ok(covered);
    };
    let cursor = raw.head.cursor;
    let symbol = look.token.symbol;
    let raw_skips = collect_leading_skips(
        machine,
        raw.head.journal,
        Some(current_island),
        cursor.pos,
        work,
    )?;
    if raw_skips.is_empty() {
        return Ok(covered);
    }
    let query = PeerObsQuery {
        cursor,
        look,
        raw_skips: &raw_skips,
    };
    let mut acc = PeerObsAcc::default();
    for (peer_index, peer) in live.iter().enumerate() {
        work.require(cursor.pos as usize, 1)?;
        if peer_index == index || peer.owner != raw.owner || peer.head.frame != raw.head.frame {
            continue;
        }
        inspect_observed_peer(machine, peer, peer_index, &query, &mut acc, work)?;
    }
    if !acc.rejected.is_empty() && !acc.shifts.is_empty() {
        covered.extend(acc.rejected);
        covered.extend(acc.returned);
    }
    let parked = if let [(shifted_caller, _, peer_index)] = acc.shifts.as_slice() {
        parked_shift_after_units(
            machine,
            cohort,
            *peer_index,
            &live[*peer_index],
            (cursor, look, *shifted_caller),
            work,
        )?
    } else {
        false
    };
    if acc.shifts.len() > 1 || parked {
        let table = &machine.language().table;
        work.require(cursor.pos as usize, acc.shifts.len())?;
        covered.extend(acc.shifts.into_iter().filter_map(|(caller, target, _)| {
            matches!(
                table.actions(caller, symbol),
                [Action::Shift { state, extra: false }] if *state == target
            )
            .then_some(caller)
        }));
    }
    Ok(covered)
}

fn unary_rule_for(language: &Language, action: Action) -> Option<&ProductionInfo> {
    match action {
        Action::Reduce {
            production,
            child_count: 1,
        } => language.productions.get(production as usize),
        _ => None,
    }
}

fn is_transparent_unit(language: &Language, rule: &ProductionInfo) -> bool {
    rule.plain_step(0)
        && !language.grammar_is_visible(rule.lhs)
        && language.symbol(rule.lhs).is_some_and(|s| !s.supertype)
}

fn collect_unary_reduce_chain(
    machine: &Machine<'_>,
    final_jid: JournalId,
    pos: u32,
    work: Work<'_>,
) -> Result<Vec<Action>, Refusal> {
    let mut unary_chain = Vec::new();
    let mut cur = machine.arena.journal(final_jid).parent;
    for _ in 0..MAX_UNIT_CHAIN {
        let Some(jid) = cur else { break };
        work.require(pos as usize, 1)?;
        let node = machine.arena.journal(jid);
        match node.step {
            Step::Reduce {
                action: act @ Action::Reduce { child_count: 1, .. },
                ..
            } => {
                unary_chain.push(act);
                cur = node.parent;
            }
            _ => break,
        }
    }
    unary_chain.reverse();
    Ok(unary_chain)
}

fn has_rival_parked_shift(
    language: &Language,
    actions: &[Action],
    recorded: Action,
    target: RivalShiftTarget,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    for &arm in actions {
        work.require(target.pos as usize, 1)?;
        if arm == recorded {
            continue;
        }
        if matches!(arm, Action::Shift { extra: false, .. })
            && target.current_state != target.shifted_caller
            && target.next_state == target.shifted_caller
        {
            return Ok(true);
        }
        let Some(mut rival) = unary_rule_for(language, arm)
            .filter(|r| is_transparent_unit(language, r))
            .and_then(|r| language.table.goto(target.below_state, r.lhs))
        else {
            continue;
        };
        for _ in 0..MAX_UNIT_CHAIN {
            work.require(target.pos as usize, 1)?;
            let act = crate::parse::actions::action(language, rival, target.symbol);
            if matches!(act, Some(Action::Shift { extra: false, .. })) {
                if rival != target.shifted_caller {
                    return Ok(true);
                }
                break;
            }
            let Some(next) = act
                .and_then(|a| unary_rule_for(language, a))
                .filter(|r| is_transparent_unit(language, r))
                .and_then(|r| language.table.goto(target.below_state, r.lhs))
            else {
                break;
            };
            if next == rival {
                break;
            }
            rival = next;
        }
    }
    Ok(false)
}

/// A committed shift can also have a sibling behind the same held token via a unary
/// deferred reduction chain (`recover_versions_finish_cost::parked_shift_after_units`).
fn parked_shift_after_units(
    machine: &Machine<'_>,
    cohort: &[CohortPast],
    peer_index: usize,
    peer: &Frontier,
    look_at: (ProbeCursor, Observation, StateId),
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let (cursor, look, shifted_caller) = look_at;
    let Some(past) = cohort
        .iter()
        .find(|p| p.owner == peer_index && p.cursor == cursor)
    else {
        return Ok(false);
    };
    if past
        .look
        .is_some_and(|held| (held.token, held.after) != (look.token, look.after))
    {
        return Ok(false);
    }
    let Some(final_jid) = peer.head.journal else {
        return Ok(false);
    };
    let unary_chain = collect_unary_reduce_chain(machine, final_jid, cursor.pos, work)?;
    if unary_chain.is_empty() {
        return Ok(false);
    }
    let Some((operand_state, below_state)) =
        first_two_non_extra_states(machine, past.head.stack, cursor.pos, work)?
    else {
        return Ok(false);
    };
    let language = machine.language();
    let mut state = operand_state;
    let mut parked = false;
    for &recorded in &unary_chain {
        work.require(cursor.pos as usize, 1)?;
        let Some(rule) = unary_rule_for(language, recorded) else {
            return Ok(false);
        };
        if parked && !is_transparent_unit(language, rule) {
            return Ok(false);
        }
        match crate::parse::actions::action(language, state, look.token.symbol) {
            Some(a) if a == recorded => {}
            Some(Action::Deferred { decision }) => {
                let Some(plan) = crate::parse::deferred::plan(
                    &language.deferred.plans,
                    decision,
                    work.control(),
                    cursor.pos,
                ) else {
                    work.require_checkpoint(cursor.pos as usize)?;
                    return Ok(false);
                };
                if !plan.actions.contains(&recorded) {
                    return Ok(false);
                }
                if !parked && is_transparent_unit(language, rule) {
                    let Some(next_state) = language.table.goto(below_state, rule.lhs) else {
                        return Ok(false);
                    };
                    parked = has_rival_parked_shift(
                        language,
                        &plan.actions,
                        recorded,
                        RivalShiftTarget {
                            below_state,
                            current_state: state,
                            next_state,
                            symbol: look.token.symbol,
                            shifted_caller,
                            pos: cursor.pos,
                        },
                        work,
                    )?;
                }
            }
            _ => return Ok(false),
        }
        let Some(next) = language.table.goto(below_state, rule.lhs) else {
            return Ok(false);
        };
        state = next;
    }
    Ok(parked && state == shifted_caller)
}

#[cfg(all(test, feature = "compiler"))]
mod parked_shift_tests {
    use super::super::super::frontier::{PastTag, returned_frontier};
    use super::super::super::machine::{ObsOrigin, Operator, RecoveryOutcome};
    use super::*;
    use crate::control::{Invocation, Phase, RefusalKind};
    use crate::parse::input::Input;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn build_grammar(visible_expr: bool) -> String {
        let expr_name = if visible_expr { "expr" } else { "_expr" };
        let name = if visible_expr {
            "obs_parked_sr_visible_fixture"
        } else {
            "obs_parked_sr_fixture"
        };
        format!(
            r#"{{
        "name": "{name}",
        "conflicts": [["{expr_name}", "call"]],
        "rules": {{
            "prog": {{
                "type": "SEQ",
                "members": [
                    {{ "type": "STRING", "value": "p" }},
                    {{
                        "type": "CHOICE",
                        "members": [
                            {{ "type": "SYMBOL", "name": "bin" }},
                            {{ "type": "SYMBOL", "name": "call" }},
                            {{
                                "type": "SEQ",
                                "members": [
                                    {{ "type": "STRING", "value": "x" }},
                                    {{ "type": "STRING", "value": "w" }}
                                ]
                            }}
                        ]
                    }}
                ]
            }},
            "id": {{ "type": "STRING", "value": "y" }},
            "{expr_name}": {{ "type": "SYMBOL", "name": "id" }},
            "bin": {{
                "type": "SEQ",
                "members": [
                    {{ "type": "SYMBOL", "name": "{expr_name}" }},
                    {{ "type": "STRING", "value": "=" }},
                    {{ "type": "STRING", "value": "z" }}
                ]
            }},
            "call": {{
                "type": "SEQ",
                "members": [
                    {{ "type": "SYMBOL", "name": "id" }},
                    {{ "type": "STRING", "value": "=" }},
                    {{ "type": "STRING", "value": "w" }}
                ]
            }}
        }}
    }}"#
        )
    }

    fn test_tag() -> PastTag {
        PastTag {
            owner: 0,
            origin: None,
            is_twin: false,
            unowned_alias: false,
            floor_depth: 0,
        }
    }

    fn skip_next(
        machine: &mut Machine<'_>,
        input: &mut Input<'_, '_, '_>,
        head: Head,
        obs_state: StateId,
    ) -> TestResult<Head> {
        let public = machine.arena.stack(head.stack).value.public;
        let (tok, after) = input
            .observe_at(obs_state, head.cursor, Phase::Recover)
            .ok_or("skip token missing")?;
        let mut prepared = head;
        prepared.look = Some(input.build_observation(
            obs_state,
            head.cursor,
            tok,
            after,
            ObsOrigin::ErrorLexer,
            public,
        ));
        let RecoveryOutcome::Continue(skipped) =
            machine.apply(input, prepared, Operator::SkipUnit)?
        else {
            return Err("skip rejected".into());
        };
        Ok(skipped)
    }

    fn observe_and_shift(
        machine: &mut Machine<'_>,
        input: &mut Input<'_, '_, '_>,
        head: Head,
    ) -> TestResult<(Head, Observation)> {
        let RecoveryOutcome::Continue(obs) = machine.apply(input, head, Operator::Observe)? else {
            return Err("observe rejected".into());
        };
        let look = obs.look.ok_or("missing observation")?;
        let RecoveryOutcome::Continue(next) = machine.apply(input, obs, Operator::Shift)? else {
            return Err("shift rejected".into());
        };
        Ok((next, look))
    }

    fn advance_reduce_then_shift_eq(
        lang: &Language,
        machine: &mut Machine<'_>,
        input: &mut Input<'_, '_, '_>,
        mut head: Head,
    ) -> TestResult<(StateId, Head, Observation)> {
        for _ in 0..8 {
            let obs = if head.look.is_some() {
                head
            } else {
                let RecoveryOutcome::Continue(obs) =
                    machine.apply(input, head, Operator::Observe)?
                else {
                    return Err("observe in loop rejected".into());
                };
                obs
            };
            let look = obs.look.ok_or("missing look in loop")?;
            let state = machine.arena.stack(obs.stack).value.state;
            match lang.table.actions(state, look.token.symbol) {
                [Action::Shift { extra: false, .. }] => {
                    let RecoveryOutcome::Continue(shifted) =
                        machine.apply(input, obs, Operator::Shift)?
                    else {
                        return Err("final shift rejected".into());
                    };
                    return Ok((state, shifted, look));
                }
                [act @ Action::Reduce { .. }] => {
                    let RecoveryOutcome::Continue(reduced) =
                        machine.apply(input, obs, Operator::Reduce(*act))?
                    else {
                        return Err("reduce rejected".into());
                    };
                    head = reduced;
                }
                [Action::Deferred { decision }] => {
                    let plan = crate::parse::deferred::plan(
                        &lang.deferred.plans,
                        *decision,
                        None,
                        obs.cursor.pos,
                    )
                    .ok_or("deferred plan missing")?;
                    let reduce_act = plan
                        .actions
                        .iter()
                        .copied()
                        .find(|a| matches!(a, Action::Reduce { .. }))
                        .ok_or("deferred reduce arm missing")?;
                    let RecoveryOutcome::Continue(reduced) =
                        machine.apply(input, obs, Operator::Reduce(reduce_act))?
                    else {
                        return Err("deferred reduce rejected".into());
                    };
                    head = reduced;
                }
                other => {
                    return Err(format!("unexpected actions at state {state}: {other:?}").into());
                }
            }
        }
        Err("exceeded reduce loop limit".into())
    }

    fn run_case(lang: &Language, expect_hit: bool) -> TestResult {
        let source = b"pxy=z";
        let mut input =
            Input::with_ranges_and_control(lang, source, &[], None).ok_or("input init failed")?;
        let (mut machine, start) = Machine::start(lang, None, input.recovery_start(0))?;
        let (head_p, _) = observe_and_shift(&mut machine, &mut input, start)?;
        let p_state = machine.arena.stack(head_p.stack).value.state;
        let island = machine.arena.push_island(None, head_p.cursor.pos)?;

        let mut raw_head = head_p;
        raw_head.phase = HeadPhase::ErrorMode(island);
        raw_head = skip_next(&mut machine, &mut input, raw_head, p_state)?;
        raw_head = skip_next(&mut machine, &mut input, raw_head, p_state)?;
        let raw = Frontier {
            island_skips: 2,
            island_origin: head_p.cursor,
            ..returned_frontier(raw_head, test_tag(), 700, 0, 0, 1, None, 0)
        };

        let mut peer1_head = head_p;
        peer1_head.phase = HeadPhase::ErrorMode(island);
        peer1_head = skip_next(&mut machine, &mut input, peer1_head, p_state)?;
        peer1_head.phase = HeadPhase::Normal;
        peer1_head.look = None;
        peer1_head.journal = Some(machine.arena.push_journal(
            peer1_head.journal,
            peer1_head.cursor.pos,
            Step::Return {
                popped: 0,
                span: (peer1_head.cursor.pos, peer1_head.cursor.pos),
                weight: 0,
                keep: 1,
                caller_state: p_state,
            },
        )?);
        let (peer1_after_y, _) = observe_and_shift(&mut machine, &mut input, peer1_head)?;
        let RecoveryOutcome::Continue(peer1_past_obs) =
            machine.apply(&mut input, peer1_after_y, Operator::Observe)?
        else {
            return Err("observe eq on past rejected".into());
        };
        let look_eq = peer1_past_obs.look.ok_or("missing eq look on past")?;
        let cohort = [CohortPast {
            owner: 1,
            head: peer1_after_y,
            cursor: peer1_after_y.cursor,
            look: Some(look_eq),
            cost: 604,
            dynamic: 0,
            nodes: 1,
            born: false,
            nominees: 0..0,
        }];
        let (shifted_caller, peer1_shifted, shifted_look_eq) =
            advance_reduce_then_shift_eq(lang, &mut machine, &mut input, peer1_after_y)?;
        assert_eq!(shifted_look_eq.token, look_eq.token);
        let peer1 = returned_frontier(peer1_shifted, test_tag(), 604, 1, 1, 1, None, 1);

        let live = [raw, peer1];
        let work = Work::new(None, Phase::Recover);
        let covered = observed_return_states(&machine, &live, &cohort, 0, shifted_look_eq, work)?;
        if expect_hit {
            assert!(
                covered.contains(&shifted_caller),
                "expected shifted_caller {shifted_caller} in {covered:?}"
            );
            assert!(
                observed_return_states(&machine, &live, &[], 0, shifted_look_eq, work)?.is_empty(),
                "missing cohort past must not trigger"
            );
            let fuel = Invocation::new(1);
            let tight = Work::new(Some(&fuel), Phase::Recover);
            let Err(err) =
                observed_return_states(&machine, &live, &cohort, 0, shifted_look_eq, tight)
            else {
                return Err("expected fuel refusal".into());
            };
            assert_eq!(err.kind, RefusalKind::Fuel);
        } else {
            assert!(
                covered.is_empty(),
                "visible unary reduction must not trigger parked shift, got {covered:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn parked_shift_detects_direct_shift_rival_for_transparent_unit_only() -> TestResult {
        let transparent_compiled = crate::compile_grammar_json(&build_grammar(false), None)?;
        let transparent_loaded = Language::from_bytes(&transparent_compiled.to_bytes())?;
        for lang in [&transparent_compiled, &transparent_loaded] {
            run_case(lang, true)?;
        }

        let visible_compiled = crate::compile_grammar_json(&build_grammar(true), None)?;
        let visible_loaded = Language::from_bytes(&visible_compiled.to_bytes())?;
        for lang in [&visible_compiled, &visible_loaded] {
            run_case(lang, false)?;
        }
        Ok(())
    }
}
