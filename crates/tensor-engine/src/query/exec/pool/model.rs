//! Shared data structures and selection predicates for the fixed-pool scheduler.

use super::super::super::types::{
    CaptureQuantifier, Expr, FieldId, Pattern, Query, QueryCursor, Selector, Sequence, Step,
};
use super::super::model::{Found, Matcher, effective_top};

pub(super) type VictimKey = (usize, usize, Option<std::cmp::Reverse<usize>>, usize);
pub(in crate::query::exec) type LiveEnds = std::collections::BTreeMap<(usize, usize), usize>;

#[derive(Default)]
pub(in crate::query::exec) struct CaptureTrace {
    pub(in crate::query::exec) live_ends: LiveEnds,
    pub(in crate::query::exec) first_pressure: Option<usize>,
}

fn is_fixed_step(step: &Step) -> bool {
    if !matches!(
        step.quant,
        CaptureQuantifier::One | CaptureQuantifier::ZeroOrOne
    ) {
        return false;
    }
    match &step.expr {
        Expr::Node(_, seq, _) => seq.steps.iter().enumerate().all(|(index, child)| {
            if matches!(child.quant, CaptureQuantifier::OneOrMore) {
                is_fixed_repeat_unit(child)
            } else {
                (child.quant != CaptureQuantifier::ZeroOrOne || index + 1 < seq.steps.len())
                    && is_fixed_step(child)
            }
        }),
        Expr::Group(seq) => {
            if seq.steps.len() != 1
                || !step.captures.is_empty()
                || step.field.is_some()
                || step.anchor
            {
                return false;
            }
            is_fixed_step(&seq.steps[0])
        }
        Expr::Alternation(_) => false,
    }
}

// Node-only units have no nested assignment owners to suspend. Descendant
// queries and multi-step groups need their own resumable unit capability.
fn is_fixed_repeat_unit(step: &Step) -> bool {
    match &step.expr {
        Expr::Node(_, seq, _) => seq.steps.is_empty(),
        Expr::Group(seq) => {
            seq.steps.len() == 1
                && step.captures.is_empty()
                && step.field.is_none()
                && !step.anchor
                && seq.steps[0].quant == CaptureQuantifier::One
                && is_fixed_repeat_unit(&seq.steps[0])
        }
        Expr::Alternation(_) => false,
    }
}

/// Whether a run executes on this pool rather than the general matcher: a
/// finite match limit over a fixed query. Capture pauses follow the same test.
pub(in crate::query::exec) fn selected(cursor: &QueryCursor, query: &Query) -> bool {
    cursor.budget().is_some() && is_fixed_query(query)
}

fn is_fixed_query(query: &Query) -> bool {
    let mut any_live = false;
    for p in &query.patterns {
        if p.disabled {
            continue;
        }
        // A directive emits capture-free matches outside list scheduling.
        if p.directive {
            continue;
        }
        any_live = true;
        if p.step.field.is_some()
            || p.step.anchor
            || effective_top(&p.step).quant != CaptureQuantifier::One
        {
            return false;
        }
        if !is_fixed_step(&p.step) {
            return false;
        }
    }
    any_live
}

/// A first-capture fork owns one empty list. Only its first suffix can borrow it,
/// even after that suffix has been delivered.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ScanList {
    Absent,
    Available,
    Lent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Continuation {
    Search,
    AdjacentSuffix,
    Repeat,
    Spent,
    Exhausted,
}

pub(super) struct BodyReturn<'q> {
    pub(super) origin: usize,
    pub(super) parent: usize,
    pub(super) seq: &'q Sequence,
    pub(super) step: usize,
    pub(super) next: usize,
    pub(super) confirming: Option<usize>,
    pub(super) outer: Option<std::rc::Rc<Self>>,
}

pub(super) struct Waiter<'q> {
    pub(super) pattern: usize,
    pub(super) parent: usize,
    pub(super) seq: &'q Sequence,
    pub(super) step: usize,
    pub(super) continuation: Continuation,
    pub(super) found: Found,
    pub(super) owns: bool,
    pub(super) scan_list: ScanList,
    pub(super) global: usize,
    pub(super) choices: Vec<NullableChoice>,
    pub(super) body: Option<std::rc::Rc<BodyReturn<'q>>>,
}

impl Waiter<'_> {
    pub(super) fn definite(&self, query: &Query) -> bool {
        self.seq.steps.get(self.step).is_some_and(|step| {
            query.patterns[self.pattern]
                .definite_steps
                .iter()
                .any(|range| range.contains(&effective_top(step).offset))
        })
    }

    pub(super) fn is_step(&self) -> bool {
        self.step + 1 == self.seq.steps.len()
            && self.seq.steps[self.step].quant == CaptureQuantifier::OneOrMore
    }

    pub(super) fn is_loop(&self) -> bool {
        self.continuation == Continuation::Repeat && self.is_step()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct NullableChoice {
    pub(super) owner: usize,
    pub(super) parent: usize,
    pub(super) step: usize,
    pub(super) skipped: bool,
}

impl NullableChoice {
    pub(super) fn at_suffix(self, parent: usize, step: usize) -> bool {
        self.parent == parent && self.step + 1 == step
    }
}

pub(super) struct Pending {
    pub(super) pattern: usize,
    pub(super) origin: usize,
    pub(super) found: Found,
    // The first terminal suffix can use its empty nullable source's list.
    // It owns a separate list if that source retires before delivery.
    pub(super) borrowed_from: Option<usize>,
    // A terminal line survives list copies; its fallback is not yet a match
    // while that same greedy instruction can still consume another unit.
    pub(super) lineage: Option<usize>,
    // Only a list selected at a capture pause needs an immutable snapshot.
    pub(super) exposed: bool,
    // Returned prefix captures do not license releasing an unreturned tail.
    pub(super) delivered: usize,
    pub(super) before_pressure: usize,
}

pub(super) struct PoolResult {
    pub(super) pattern: usize,
    pub(super) origin: usize,
    pub(super) found: Found,
    pub(super) held_from: Option<usize>,
}

impl Pending {
    pub(super) fn deliver_one(&mut self, matcher: &Matcher<'_, '_, '_>) {
        self.delivered += 1;
        if matcher.first_pressure.get().is_none() {
            self.before_pressure = self.delivered;
        }
    }

    pub(super) fn release(self, matcher: &Matcher<'_, '_, '_>) -> PoolResult {
        // A list already in the completed queue can still wait behind a
        // competing prefix. Static definite-step timing cannot release it
        // before the capacity event it actually waited through.
        let held_from = matcher
            .first_pressure
            .get()
            .filter(|&at| self.lineage.is_none() && self.found.finish < at)
            .and_then(|_| self.found.captures.get(self.before_pressure))
            .map(|&(node, _)| node);
        PoolResult {
            pattern: self.pattern,
            origin: self.origin,
            found: self.found,
            held_from,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum SkipSite {
    SuffixEntry,
    EnteredBody,
}

pub(super) struct FixedRoot<'q> {
    pub(super) pattern: usize,
    pub(super) step: &'q Step,
    pub(super) selector: &'q Selector,
    pub(super) seq: &'q Sequence,
    pub(super) negated: &'q [FieldId],
}

impl<'q> FixedRoot<'q> {
    pub(super) fn from_pattern(pattern: usize, row: &'q Pattern) -> Option<Self> {
        if row.disabled || !row.rooted {
            return None;
        }
        let step = effective_top(&row.step);
        let Expr::Node(selector, seq, negated) = &step.expr else {
            return None;
        };
        Some(Self {
            pattern,
            step,
            selector,
            seq,
            negated,
        })
    }

    pub(super) fn matches(&self, matcher: &Matcher<'_, '_, '_>, pos: usize) -> bool {
        self.step
            .field
            .is_none_or(|f| matcher.nodes[pos].node.field_id() == f)
            && matcher.accepts_node(pos, self.selector, self.negated)
    }

    pub(super) fn captures(&self, pos: usize) -> Vec<(usize, u32)> {
        self.step.captures.iter().map(|&id| (pos, id)).collect()
    }
}
