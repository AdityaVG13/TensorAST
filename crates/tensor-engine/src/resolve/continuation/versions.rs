//! Parse-version identity for equal-score ties, learned black-box from the
//! reference parser (scratch grammars, `--log` traces; no implementation read).
//!
//! Readings that stand in one *equivalent* state at one input position form ONE
//! version. Equivalence is the reference's table identity, not ours: two states
//! agree when their reductions agree by produced symbol, width and dynamic
//! precedence (lookahead sets are ignored) and their shift/goto successors agree.
//!
//! Two readings that complete identical stacks are then decided by HOW they met:
//! - still one version since the last round boundary (`trail` equal): the
//!   reduction popping both paths compares the candidate subtrees (structural
//!   order, see `Ties::normalize`); `x();` with `c=choice(a,b)`, a/b both
//!   `id ( )`, picks the earlier-declared rule either way round;
//! - separate versions that merged with identical stacks: the earlier version
//!   is kept. `dcl=choice(ctor,fsig)` with a shift (`ctor`) versus a reduce
//!   (`_fname`) keeps `ctor` in both declaration orders; reduce/reduce between
//!   `_x`/`_y` under `a`/`b` keeps the LATER-declared `_y` reading.
//!
//! Version order at the conflict cell: a shift keeps the original version (0),
//! reductions open new versions in production order; without a shift the last
//! reduction continues in the original version. A continuing reading whose
//! reduction chain reaches the state where an earlier-opened sibling waits
//! merges INTO that sibling, which therefore becomes the earlier version
//! (Swift `case let n as Int`).
//!
//! Versions form one ordered LIST, and a reading's place in it is not fixed
//! at the conflict: every later fork applies the same rule, so a reduction
//! that is not the version-0 action of a NESTED cell moves its reading to a
//! new slot appended after every existing version (spawns of one round in
//! parent order, later generations after earlier ones). A merge keeps the
//! lowest slot of its members. Kotlin `val p = P<Int> { it }`: the call
//! reading (shift `<`, version 0) survives only through the non-last
//! reduction at `{` (the last one, `_simple_user_type`, dies on `{`), so it
//! is logged as version 2 behind the binary reading (version 1, renumbered
//! to 0 after the death), and the oracle keeps `binary_expression`
//! (`interfaces_sealed.kt`, `build.gradle.kts` `tasks.withType<K> {`).
//! Slots are encoded prefix-free: `[0, rank]` at a round boundary, and a
//! spawn of rank `i` from slot `K` is `[K[0] + 1, K.., i]`, so plain
//! lexicographic order is version order.
//!
//! Merged versions (readings that shifted one token into one equivalent
//! state at one position, `joined`) stay ONE version while each reduction's
//! pops land in one state for all of them. A pop whose paths go to different
//! states splits the version: the first path continues, every other path is
//! pushed at its goto state and PAUSES there as a later version. If the
//! continuing chain then reaches a paused path's state over the same
//! predecessor in the same round, it merges into it: with the same top
//! symbol the paused (existing) node is kept and nothing is compared; with a
//! different symbol both are kept and the next pop compares subtrees. Readings
//! that meet any other way (shift, accept) compare subtrees.
//! Evidence (reference CLI 0.25.10, `--log`):
//! - /tmp/ta-kw/rs/d3 and d4 (`post: choice(_prim, call, member)` visible,
//!   `call: seq(post, args)`, `fn: seq(params, body)`, `body: seq('=>', _e)`,
//!   input `return (x) => f(y);`): the `call` pop splits; the outer-call path
//!   pauses at the `post` state; the body path's chain `post _unary body fn
//!   post` merges into it without a `select` line, and the outer `call` wins
//!   with `call` declared before (d3) AND after (d4) `fn`. d5 (`pc: call`
//!   between) shows the shared `pc`/`post` pops run once for both paths.
//! - d1/d2 (`_post` hidden, so the tops are `fn` vs `call`): `select_earlier
//!   symbol:_unary` at the next pop; symbol order decides (d1 call, d2 fn).
//! - Kotlin `val p = create<M>("m") { x }`: split at the `expression` pop, the
//!   call path pauses at the property's expression state, the binary chain
//!   merges into it silently: `call_expression` (`build.gradle.kts`). Kotlin
//!   `val p = P<Int> { it }`: the split is at `lambda_literal`, the call path
//!   pauses at `annotated_lambda` and never meets in-round; both finish and
//!   `select_earlier` keeps `binary_expression`.

use std::collections::{BTreeSet, HashMap};

use crate::compile::{CompileError, control::Budget};
use crate::grammar::{Alias, PreparedGrammar, Sym, SymKind, Visibility};
use crate::lr::{Automaton, LrAction};

/// Mix one equivalence class into a version trail.
pub(super) fn mix(trail: u64, class: u32) -> u64 {
    (trail ^ u64::from(class).wrapping_add(0x9e37_79b9_7f4a_7c15))
        .wrapping_mul(0x0100_0000_01b3)
        .rotate_left(29)
}

type Signature = Vec<(u8, Option<Sym>, u32, i64, i64, u32)>;

/// A production's child aliases and fields, in step order, plus the
/// production itself when a child inherits fields.
type ChildInfo<'g> = (
    Vec<(Option<&'g Alias>, Option<&'g str>)>,
    Option<(usize, usize)>,
);

/// Hidden or auxiliary variables whose children carry fields (directly or
/// through further unaliased hidden children): a parent inherits them.
pub(crate) fn field_carriers(
    grammar: &PreparedGrammar,
    stage: &'static str,
    budget: &Budget,
) -> Result<Vec<bool>, CompileError> {
    let hidden = |v: &crate::grammar::Variable| {
        matches!(v.visibility, Visibility::Hidden | Visibility::Auxiliary)
    };
    let mut carries = vec![false; grammar.variables.len()];
    budget.alloc(stage, carries.len(), 1)?;
    loop {
        let mut changed = false;
        for (index, variable) in grammar.variables.iter().enumerate() {
            if carries[index] || !hidden(variable) {
                continue;
            }
            let found = variable
                .productions
                .iter()
                .flat_map(|p| &p.steps)
                .any(|step| {
                    step.field.is_some()
                        || (step.alias.is_none()
                            && step.symbol.kind == SymKind::NonTerminal
                            && carries.get(usize::from(step.symbol.index)) == Some(&true))
                });
            budget.work(stage, variable.productions.len())?;
            if found {
                carries[index] = true;
                changed = true;
            }
        }
        if !changed {
            return Ok(carries);
        }
    }
}

/// Whether `production` has an unaliased child that inherits fields
/// (`carriers` from [`field_carriers`]): such a production is its own
/// reduction identity.
pub(crate) fn inherits_fields(production: &crate::grammar::Production, carriers: &[bool]) -> bool {
    production.steps.iter().any(|step| {
        step.alias.is_none()
            && step.symbol.kind == SymKind::NonTerminal
            && carriers.get(usize::from(step.symbol.index)) == Some(&true)
    })
}

/// Reductions agree only when their productions also agree in child aliases
/// and fields (the reference's production identity). Scratch grammar
/// `decl: seq(t, choice(x, y), ';')`, `x`/`y` both `id ( id )`, conflict
/// `[x, y]`: plain, `x` and `y` reach ONE state and the `decl` pop compares
/// (`select_earlier`, `x`); with `field('d', $.x)` the `;` states differ and
/// the versions condense at the `decl` goto, keeping version 0 (`y`).
/// A child that inherits fields (a hidden child whose own children carry
/// fields) makes the production its own identity: `decl: seq(_spec,
/// choice(seq(a, ';'), seq(b, ';')))` with `_spec: field('t', kw)` splits
/// the `;` states and keeps version 0 (`b`); with `_spec: kw`, or with
/// `field('s', kw)` directly in `decl`, they share one state (`a`). C++
/// `void f() { A a(B()->e); }` keeps `init_declarator` this way (hidden
/// `_declaration_specifiers` carries `type:`).
fn signature<'g>(
    grammar: &'g PreparedGrammar,
    automaton: &Automaton,
    state: &crate::lr::LrState,
    carriers: &[bool],
    ids: &mut HashMap<ChildInfo<'g>, u32>,
    budget: &Budget,
) -> Result<Signature, CompileError> {
    let mut signature = Vec::new();
    for (symbol, actions) in &state.actions {
        for action in actions {
            budget.work("resolve", 1)?;
            match *action {
                LrAction::Reduce { production } => {
                    let reference = automaton
                        .productions
                        .get(production as usize)
                        .ok_or_else(|| CompileError::new("resolve", "missing class production"))?;
                    let rule = grammar
                        .variables
                        .get(usize::from(reference.variable))
                        .and_then(|v| v.productions.get(usize::from(reference.index)))
                        .ok_or_else(|| CompileError::new("resolve", "missing class production"))?;
                    budget.work("resolve", rule.steps.len())?;
                    let children = rule
                        .steps
                        .iter()
                        .map(|step| (step.alias.as_ref(), step.field.as_deref()))
                        .collect::<Vec<_>>();
                    let own = inherits_fields(rule, carriers).then(|| {
                        (
                            usize::from(reference.variable),
                            usize::from(reference.index),
                        )
                    });
                    let info = (children, own);
                    let next = u32::try_from(ids.len())
                        .map_err(|_| CompileError::new("resolve", "too many production ids"))?;
                    let id = *ids.entry(info).or_insert(next);
                    signature.push((
                        0u8,
                        None,
                        u32::from(reference.variable),
                        i64::try_from(rule.steps.len()).unwrap_or(i64::MAX),
                        i64::from(rule.dynamic_prec),
                        id,
                    ));
                }
                LrAction::Accept => signature.push((1, None, 0, 0, 0, 0)),
                LrAction::Shift { extra: false, .. } => {
                    signature.push((2, Some(*symbol), 0, 0, 0, 0));
                }
                LrAction::Shift { extra: true, .. } | LrAction::Deferred { .. } => {}
            }
        }
    }
    for (symbol, _) in &state.gotos {
        signature.push((3, Some(*symbol), 0, 0, 0, 0));
    }
    signature.sort_unstable();
    signature.dedup();
    super::super::retain::<(u8, Sym)>(budget, signature.len())?;
    Ok(signature)
}

/// Partition-refined reference-equivalent state classes.
pub(super) fn state_classes(
    grammar: &PreparedGrammar,
    automaton: &Automaton,
    budget: &Budget,
) -> Result<Vec<u32>, CompileError> {
    let count = automaton.states.len();
    super::super::retain::<u32>(budget, count.saturating_mul(2))?;
    let mut intern = HashMap::new();
    let mut ids = HashMap::new();
    let carriers = field_carriers(grammar, "resolve", budget)?;
    let mut classes = Vec::with_capacity(count);
    for state in &automaton.states {
        let key = signature(grammar, automaton, state, &carriers, &mut ids, budget)?;
        let next = u32::try_from(intern.len())
            .map_err(|_| CompileError::new("resolve", "too many state classes"))?;
        classes.push(*intern.entry(key).or_insert(next));
    }
    let mut known = intern.len();
    loop {
        let mut refined = HashMap::new();
        let mut next_classes = Vec::with_capacity(count);
        for (id, state) in automaton.states.iter().enumerate() {
            let mut key = vec![(None, classes[id])];
            for (symbol, actions) in &state.actions {
                for action in actions {
                    budget.work("resolve", 1)?;
                    if let LrAction::Shift {
                        state: target,
                        extra: false,
                    } = *action
                    {
                        key.push((Some(*symbol), classes[target as usize]));
                    }
                }
            }
            for &(symbol, target) in &state.gotos {
                budget.work("resolve", 1)?;
                key.push((Some(symbol), classes[target as usize]));
            }
            super::super::retain::<(Sym, u32)>(budget, key.len())?;
            let next = u32::try_from(refined.len())
                .map_err(|_| CompileError::new("resolve", "too many state classes"))?;
            next_classes.push(*refined.entry(key).or_insert(next));
        }
        classes = next_classes;
        if refined.len() == known {
            return Ok(classes);
        }
        known = refined.len();
    }
}

/// Final version rank per conflict action (0 = earliest version).
///
/// `ranks` orders reductions by `(child count, variable, production index)`:
/// the reference lists a cell's reductions shortest first, then by declaration,
/// so reduce/reduce continues the LONGEST in version 0 whatever the rule order
/// (Perl `A[S];` keeps `array_access_variable` over `array_ref` in a spaced
/// call, with either rule declared first). `waiting[i]` holds the classes a
/// reduction sibling waits in, `visits[i]` the classes its own reduction chain
/// passes through before shifting the conflict token.
pub(super) fn order(
    actions: &[LrAction],
    ranks: &[Option<(usize, u16, u16)>],
    waiting: &[BTreeSet<u32>],
    visits: &[BTreeSet<u32>],
) -> Vec<u16> {
    let shift = actions
        .iter()
        .position(|a| matches!(a, LrAction::Shift { extra: false, .. } | LrAction::Accept));
    let mut reduces = (0..actions.len())
        .filter(|&i| matches!(actions[i], LrAction::Reduce { .. }))
        .collect::<Vec<_>>();
    reduces.sort_by_key(|&i| (ranks.get(i).copied().flatten(), i));
    let mut processing = Vec::new();
    if let Some(shift) = shift {
        processing.push(shift);
        processing.extend(reduces);
    } else if let Some(last) = reduces.pop() {
        processing.push(last);
        processing.extend(reduces);
    }
    for i in 0..actions.len() {
        if !processing.contains(&i) {
            processing.push(i);
        }
    }
    let mut versions = vec![0; processing.len()];
    crate::parse::deferred::version_law::place_after_hosts(
        &processing,
        &mut versions,
        |reading, host| {
            Some(reading) != shift
                && Some(host) != shift
                && waiting
                    .get(host)
                    .zip(visits.get(reading))
                    .is_some_and(|(w, v)| !w.is_disjoint(v))
        },
    );
    let mut out = vec![u16::MAX; actions.len()];
    for (rank, reading) in versions.into_iter().enumerate() {
        out[reading] = u16::try_from(rank).unwrap_or(u16::MAX);
    }
    out
}
