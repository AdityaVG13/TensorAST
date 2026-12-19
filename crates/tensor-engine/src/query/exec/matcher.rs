//! Sibling-sequence and node-arm traversal for [`Matcher`].

use super::super::types::{CaptureQuantifier, Expr, Sequence, Step};
use super::model::{Found, Matcher, optional_empty, repeated};

struct SeqCursor<'a> {
    sequence: &'a Sequence,
    siblings: &'a [usize],
    step_index: usize,
    origin: usize,
    only_first: bool,
}

impl Matcher<'_, '_, '_> {
    pub(super) fn at(&self, step: &Step, index: usize) -> Vec<Found> {
        if !self.charge(index, 1) {
            return Vec::new();
        }
        let siblings = self.nodes[index]
            .parent
            .map(|parent| self.nodes[parent].children.as_slice());
        if (matches!(step.expr, Expr::Group(_))
            || matches!(
                step.quant,
                CaptureQuantifier::OneOrMore | CaptureQuantifier::ZeroOrMore
            ))
            && let Some(siblings) = siblings
        {
            let position = self.nodes[index].position;
            if repeated(step) && self.repeat_continuation(step, siblings, position, index) {
                return Vec::new();
            }
            let mut found = self.one(step, siblings, position);
            if repeated(step) && !self.prefixes.get() {
                let mut retained = Vec::new();
                for matched in found {
                    if !self.charge(index, 1) {
                        return Vec::new();
                    }
                    if self.atom(step, siblings, matched.next).is_empty() {
                        retained.push(matched);
                    }
                }
                found = retained;
            }
            return optional_empty(step, index, found);
        }
        optional_empty(step, index, self.one(step, &[index], 0))
    }

    fn repeat_continuation(
        &self,
        step: &Step,
        siblings: &[usize],
        position: usize,
        origin: usize,
    ) -> bool {
        // Nodes consume one sibling; groups and alternatives can consume several.
        // Only an actual unit boundary continues a prior repeated start.
        let from = if matches!(step.expr, Expr::Node(..)) {
            position.saturating_sub(1)
        } else {
            0
        };
        for previous in from..position {
            if !self.charge(origin, 1) {
                return false;
            }
            for head in self.atom(step, siblings, previous) {
                if !self.charge(origin, 1) {
                    return false;
                }
                if head.next == position {
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn atom(&self, step: &Step, siblings: &[usize], position: usize) -> Vec<Found> {
        let Some(&index) = siblings.get(position) else {
            return Vec::new();
        };
        let node = self.nodes[index].node;
        if !self.charge(index, 1) {
            return Vec::new();
        }
        if step.field.is_some_and(|field| node.field_id() != field) {
            return Vec::new();
        }
        let mut found = match &step.expr {
            Expr::Node(selector, children, negated) => {
                if !self.accepts_node(index, selector, negated) {
                    return Vec::new();
                }
                if children.steps.is_empty() {
                    vec![Found {
                        captures: Vec::new(),
                        first: index,
                        next: position + 1,
                        finish: index * 2,
                        provisional: false,
                    }]
                } else {
                    let mut matches = if self.budget.is_some()
                        && self.count(index, &children.steps, |s| !s.captures.is_empty()) > 1
                        && !self.any(index, &children.steps, |s| {
                            s.quant != CaptureQuantifier::One
                        }) {
                        self.live_sequence(
                            children,
                            index,
                            !step.captures.is_empty(),
                            &|step, siblings, position| self.one(step, siblings, position),
                        )
                    } else {
                        self.sequence(children, &self.nodes[index].children, 0, index, false)
                    };
                    for m in &mut matches {
                        if !self.charge(index, 1) {
                            return Vec::new();
                        }
                        m.first = index;
                        m.next = position + 1;
                    }
                    matches
                }
            }
            Expr::Alternation(alternatives) => self.alternation(
                alternatives,
                siblings,
                position,
                &|step, siblings, position| self.one(step, siblings, position),
                &|alternatives, arm, found, siblings, position| {
                    self.waiting_arm_death(alternatives, arm, found, siblings, position)
                },
            ),
            Expr::Group(sequence) => self
                .sequence(sequence, siblings, position, index, true)
                .into_iter()
                .take_while(|_| self.charge(index, 1))
                .filter(|m| m.first == index)
                .collect(),
        };
        for matched in &mut found {
            if !self.charge(index, 1) {
                return Vec::new();
            }
            // Attach after inner alternatives/groups; stable tree-order sorting
            // then preserves textual @b @a order even when a was declared first.
            for &capture in &step.captures {
                if !self.charge(index, 1) {
                    return Vec::new();
                }
                matched.captures.push((index, capture));
            }
        }
        found
    }

    pub(super) fn one(&self, step: &Step, siblings: &[usize], position: usize) -> Vec<Found> {
        let first = self.atom(step, siblings, position);
        if !matches!(
            step.quant,
            CaptureQuantifier::OneOrMore | CaptureQuantifier::ZeroOrMore
        ) {
            return first;
        }
        let mut active = first;
        let mut complete = Vec::new();
        while let Some(matched) = active.pop() {
            let index = siblings.get(position).copied().unwrap_or(0);
            if !self.charge(index, 1) {
                return Vec::new();
            }
            let next = self.atom(step, siblings, matched.next);
            let Some(mut prefix) = self.copy(index, &matched) else {
                return Vec::new();
            };
            prefix.provisional |= !next.is_empty();
            if let Some(&last) = siblings.get(prefix.next.saturating_sub(1)) {
                prefix.finish = self.nodes[last].exit;
            }
            complete.push(prefix);
            for tail in next {
                let Some(mut joined) = self.copy(index, &matched) else {
                    return Vec::new();
                };
                for capture in tail.captures {
                    if !self.charge(index, 1) {
                        return Vec::new();
                    }
                    joined.captures.push(capture);
                }
                joined.next = tail.next;
                joined.finish = tail.finish;
                active.push(joined);
            }
        }
        for i in 0..complete.len() / 2 {
            if !self.charge(siblings.get(position).copied().unwrap_or(0), 1) {
                return Vec::new();
            }
            let other = complete.len() - i - 1;
            complete.swap(i, other);
        }
        complete
    }

    pub(super) fn step_captures(&self, origin: usize, step: &Step) -> bool {
        self.charge(origin, 1)
            && (!step.captures.is_empty()
                || match &step.expr {
                    Expr::Node(_, sequence, _) | Expr::Group(sequence) => {
                        self.any(origin, &sequence.steps, |step| {
                            self.step_captures(origin, step)
                        })
                    }
                    Expr::Alternation(arms) => {
                        self.any(origin, arms, |step| self.step_captures(origin, step))
                    }
                })
    }

    fn step_requires_sibling(step: &Step) -> bool {
        if matches!(
            step.quant,
            CaptureQuantifier::ZeroOrOne | CaptureQuantifier::ZeroOrMore
        ) {
            return false;
        }
        match &step.expr {
            Expr::Node(..) => true,
            Expr::Group(seq) => seq.steps.iter().any(Self::step_requires_sibling),
            Expr::Alternation(arms) => !arms.is_empty() && arms.iter().all(Self::step_requires_sibling),
        }
    }

    fn step_has_captures_static(step: &Step) -> bool {
        !step.captures.is_empty()
            || match &step.expr {
                Expr::Node(_, seq, _) | Expr::Group(seq) => {
                    seq.steps.iter().any(Self::step_has_captures_static)
                }
                Expr::Alternation(arms) => arms.iter().any(Self::step_has_captures_static),
            }
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn sequence(
        &self,
        sequence: &Sequence,
        siblings: &[usize],
        from: usize,
        origin: usize,
        only_first: bool,
    ) -> Vec<Found> {
        self.sequence_inner(sequence, siblings, from, origin, only_first, only_first)
    }

    #[allow(clippy::too_many_lines)]
    fn sequence_inner(
        &self,
        sequence: &Sequence,
        siblings: &[usize],
        from: usize,
        origin: usize,
        only_first: bool,
        need_next: bool,
    ) -> Vec<Found> {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum NullableMode {
            Required,
            Trailing,
            Interior,
        }
        enum SeqPhase {
            Step {
                position: usize,
                pending_head: Option<(std::vec::IntoIter<Found>, Found)>,
            },
            AfterSkipped,
        }
        struct SeqFrame {
            from: usize,
            step_index: usize,
            only_first: bool,
            nullable: NullableMode,
            commit_body: bool,
            continuations: std::collections::BTreeSet<usize>,
            consuming_entries: Vec<usize>,
            out: Vec<Found>,
            phase: SeqPhase,
        }

        let root_need_next = need_next;
        let root_only_first = only_first;
        let step_count = sequence.steps.len();
        let mut remaining_required = vec![0_usize; step_count + 1];
        let mut suffix_captures = vec![false; step_count + 1];
        for i in (0..step_count).rev() {
            remaining_required[i] =
                remaining_required[i + 1] + usize::from(Self::step_requires_sibling(&sequence.steps[i]));
            suffix_captures[i] =
                suffix_captures[i + 1] || Self::step_has_captures_static(&sequence.steps[i]);
        }

        let mut memo: std::collections::HashMap<(usize, usize, bool), Vec<Found>> =
            std::collections::HashMap::new();
        let mut frames: Vec<SeqFrame> = Vec::new();
        let mut pending: Option<(usize, usize, bool)> = Some((from, 0, only_first));
        let mut child_result: Option<Vec<Found>> = None;

        'driver: loop {
            if let Some((from, step_index, only_first)) = pending.take() {
                if !self.charge(origin, 1) {
                    return Vec::new();
                }
                if siblings.len().saturating_sub(from) < remaining_required[step_index] {
                    child_result = Some(Vec::new());
                } else if let Some(cached) = memo.get(&(step_index, from, only_first)) {
                    let mut copied = Vec::with_capacity(cached.len());
                    for item in cached {
                        let Some(c) = self.copy(origin, item) else {
                            return Vec::new();
                        };
                        copied.push(c);
                    }
                    child_result = Some(copied);
                } else if step_index == step_count {
                    child_result = Some(self.sequence_base(sequence, siblings, from, origin));
                } else {
                    let step = &sequence.steps[step_index];
                    let nullable = if !matches!(
                        step.quant,
                        CaptureQuantifier::ZeroOrOne | CaptureQuantifier::ZeroOrMore
                    ) {
                        NullableMode::Required
                    } else if step_index + 1 < step_count {
                        NullableMode::Interior
                    } else {
                        NullableMode::Trailing
                    };
                    let atom = super::model::effective_top(step);
                    let commit_body = step.quant == CaptureQuantifier::One
                        && matches!(&atom.expr, Expr::Node(_, children, _) if !children.steps.is_empty())
                        && !self.step_captures(origin, step);
                    frames.push(SeqFrame {
                        from,
                        step_index,
                        only_first,
                        nullable,
                        commit_body,
                        continuations: std::collections::BTreeSet::new(),
                        consuming_entries: Vec::new(),
                        out: Vec::new(),
                        phase: SeqPhase::Step {
                            position: from,
                            pending_head: None,
                        },
                    });
                }
            }

            let Some(mut frame) = frames.pop() else {
                return child_result.unwrap_or_default();
            };
            let cx = SeqCursor {
                sequence,
                siblings,
                step_index: frame.step_index,
                origin,
                only_first: frame.only_first,
            };
            let step = &sequence.steps[frame.step_index];
            let need_first = (frame.step_index == 0 && root_only_first)
                || (frame.step_index > 0
                    && matches!(
                        sequence.steps[frame.step_index - 1].quant,
                        CaptureQuantifier::ZeroOrOne | CaptureQuantifier::ZeroOrMore
                    ));
            let need_next = root_need_next;

            match frame.phase {
                SeqPhase::AfterSkipped => {
                    let skipped_tails = child_result.take().unwrap_or_default();
                    if self
                        .finish_skipped_suffix(
                            &cx,
                            frame.from,
                            &frame.consuming_entries,
                            skipped_tails,
                            &mut frame.out,
                        )
                        .is_none()
                    {
                        return Vec::new();
                    }
                    dedup_sequence_out(&mut frame.out, need_next, need_first);
                    if frame.out.len() <= 4096 && memo.len() < 65_536 {
                        memo.insert(
                            (frame.step_index, frame.from, frame.only_first),
                            frame.out.clone(),
                        );
                    }
                    child_result = Some(frame.out);
                }
                SeqPhase::Step {
                    mut position,
                    mut pending_head,
                } => {
                    'positions: loop {
                        let mut heads = if let Some((heads, head)) = pending_head.take() {
                            let tails = child_result.take().unwrap_or_default();
                            for tail in tails {
                                let Some(joined) = self.join_sequence_tail(
                                    &cx,
                                    position,
                                    &head,
                                    tail,
                                    &mut frame.consuming_entries,
                                ) else {
                                    return Vec::new();
                                };
                                frame.out.push(joined);
                            }
                            heads
                        } else {
                            if position >= siblings.len()
                                || siblings.len().saturating_sub(position)
                                    < remaining_required[frame.step_index]
                            {
                                break 'positions;
                            }
                            if !self.charge(origin, 1) {
                                return Vec::new();
                            }
                            if frame.only_first && position != frame.from {
                                break 'positions;
                            }
                            if frame.continuations.contains(&position) {
                                position += 1;
                                continue 'positions;
                            }
                            if step.anchor
                                && self.any(origin, &siblings[frame.from..position], |&i| {
                                    self.nodes[i].node.is_named()
                                })
                            {
                                break 'positions;
                            }
                            self.one(step, siblings, position).into_iter()
                        };
                        while let Some(next_head) = heads.next() {
                            if !self.charge(origin, 1) {
                                return Vec::new();
                            }
                            if repeated(step) {
                                frame.continuations.insert(next_head.next);
                            }
                            let continues = repeated(step)
                                && !self.atom(step, siblings, next_head.next).is_empty();
                            if continues
                                && frame.step_index + 1 == step_count
                                && !self.prefixes.get()
                            {
                                continue;
                            }
                            let child_from = next_head.next;
                            let child_step = frame.step_index + 1;
                            frame.phase = SeqPhase::Step {
                                position,
                                pending_head: Some((heads, next_head)),
                            };
                            frames.push(frame);
                            pending = Some((child_from, child_step, continues));
                            continue 'driver;
                        }
                        let atom = super::model::effective_top(step);
                        if frame.commit_body
                            && let Expr::Node(selector, _, negated) = &atom.expr
                            && atom.field.is_none_or(|field| {
                                self.nodes[siblings[position]].node.field_id() == field
                            })
                            && self.accepts_node(siblings[position], selector, negated)
                        {
                            break 'positions;
                        }
                        position += 1;
                    }
                    if frame.nullable == NullableMode::Interior
                        || (frame.nullable == NullableMode::Trailing && frame.out.is_empty())
                    {
                        let child_from = frame.from;
                        let child_step = frame.step_index + 1;
                        let child_only_first = frame.only_first;
                        frame.phase = SeqPhase::AfterSkipped;
                        frames.push(frame);
                        pending = Some((child_from, child_step, child_only_first));
                    } else {
                        dedup_sequence_out(&mut frame.out, need_next, need_first);
                        if frame.out.len() <= 4096 && memo.len() < 65_536 {
                            memo.insert(
                                (frame.step_index, frame.from, frame.only_first),
                                frame.out.clone(),
                            );
                        }
                        child_result = Some(frame.out);
                    }
                }
            }
        }
    }

    fn sequence_base(
        &self,
        sequence: &Sequence,
        siblings: &[usize],
        from: usize,
        origin: usize,
    ) -> Vec<Found> {
        if sequence.trailing_anchor
            && self.any(origin, &siblings[from..], |&i| {
                self.nodes[i].node.is_named()
            })
        {
            return Vec::new();
        }
        vec![Found {
            captures: Vec::new(),
            first: origin,
            next: from,
            finish: origin * 2,
            provisional: false,
        }]
    }

    fn join_sequence_tail(
        &self,
        cx: &SeqCursor<'_>,
        position: usize,
        head: &Found,
        tail: Found,
        consuming_entries: &mut Vec<usize>,
    ) -> Option<Found> {
        let step = &cx.sequence.steps[cx.step_index];
        let interior_nullable = matches!(
            step.quant,
            CaptureQuantifier::ZeroOrOne | CaptureQuantifier::ZeroOrMore
        ) && cx.step_index + 1 < cx.sequence.steps.len();
        let waiting = if tail.captures.is_empty() {
            self.waiting_death(
                cx.sequence,
                cx.step_index,
                cx.siblings,
                position,
                head.next,
                head.captures.is_empty() && !cx.only_first,
            )
        } else {
            None
        };
        let mut joined = self.copy(cx.origin, head)?;
        for capture in tail.captures {
            if !self.charge(cx.origin, 1) {
                return None;
            }
            joined.captures.push(capture);
        }
        joined.finish = joined.finish.max(tail.finish);
        if let Some(death) = waiting {
            joined.finish = joined.finish.max(death);
        }
        joined.provisional |= tail.provisional;
        if repeated(step) && cx.step_index + 1 < cx.sequence.steps.len() {
            joined.provisional = tail.provisional;
        }
        joined.next = tail.next;
        if interior_nullable && !joined.provisional {
            if !self.charge(cx.origin, 1) {
                return None;
            }
            consuming_entries.push(tail.first);
        }
        Some(joined)
    }

    fn finish_skipped_suffix(
        &self,
        cx: &SeqCursor<'_>,
        from: usize,
        consuming_entries: &[usize],
        skipped_tails: Vec<Found>,
        out: &mut Vec<Found>,
    ) -> Option<()> {
        // Choices converge at suffix entry, not their final completion.
        // Different suffix starts may share an end without one dominating
        // the other; only a consuming branch can claim that entry.
        for mut skipped in skipped_tails {
            if !self.charge(cx.origin, 1) {
                return None;
            }
            if self.any(cx.origin, consuming_entries, |&entry| {
                entry == skipped.first
            }) {
                continue;
            }
            if cx.step_index + 1 == cx.sequence.steps.len() {
                // The skipped step's waiting state dies at the last child
                // it rejects, or on leaving the parent when no child is
                // left: moonbit `(if_expression (block_expression) @c . (_)?)`
                // with the block last completes after the block's subtree.
                // It dies when the cursor ascends past the if: when the if
                // has a next sibling that happens on moving there, after
                // that sibling's entry matches rooted shallower (moonbit
                // `(block_expression (_) @s)` at a following
                // `let_mut_expression` streams first); when the if is its
                // parent's last child it dies on leaving (stack.mbt: an if
                // ending a case_clause completes before the next
                // case_clause's `(match_expression (case_clause) @c)`).
                skipped.finish = match cx.siblings.last() {
                    Some(&last) if from >= cx.siblings.len() => {
                        self.nodes[last].exit + usize::from(self.has_next_sibling(last))
                    }
                    Some(&last) => last * 2,
                    None => cx.origin * 2,
                };
            } else if skipped.captures.is_empty()
                && let Some(death) =
                    self.waiting_death(cx.sequence, cx.step_index, cx.siblings, from, from, false)
            {
                skipped.finish = skipped.finish.max(death);
            }
            out.push(skipped);
        }
        Some(())
    }

    /// A completed match stays pending while another state of the same pattern
    /// and root is still waiting with a superset of its captures; it completes
    /// when that state dies.
    fn waiting_death(
        &self,
        sequence: &Sequence,
        step_index: usize,
        siblings: &[usize],
        position: usize,
        after: usize,
        alternation: bool,
    ) -> Option<usize> {
        let step = &sequence.steps[step_index];
        let &last = siblings.last()?;
        if repeated(step) {
            // The extension consumes further units, then needs the next step.
            let next = sequence.steps.get(step_index + 1)?;
            let mut at = after;
            while let Some(unit) = self.atom(step, siblings, at).first() {
                if !self.charge(last, 1) || unit.next <= at {
                    break;
                }
                at = unit.next;
            }
            return if at == after {
                None
            } else if at >= siblings.len() {
                Some(self.nodes[last].exit)
            } else if next.anchor {
                Some(siblings[at] * 2)
            } else {
                Some(last * 2)
            };
        }
        let Expr::Alternation(branches) = &step.expr else {
            return None;
        };
        if !alternation
            || branches.len() < 2
            || step.anchor
            || !step.captures.is_empty()
            || step.quant != CaptureQuantifier::One
        {
            return None;
        }
        // Another branch waits for a later sibling; a field-constrained one
        // only while a later sibling carries that field.
        let matched = *siblings.get(position)?;
        let mut death = None;
        for &sibling in siblings.get(position + 1..)? {
            if !self.charge(sibling, 1) {
                return None;
            }
            if step
                .field
                .is_none_or(|field| self.nodes[sibling].node.field_id() == field)
            {
                death = Some(sibling * 2);
            }
        }
        death.filter(|&death| death > matched * 2)
    }

    /// The same law for node arms of one alternation entered at one node: a
    /// completed arm stays pending while another arm that entered the same node
    /// (and cannot complete there) waits inside it holding a superset of the
    /// completed arm's inner captures.
    fn waiting_arm_death(
        &self,
        alternatives: &[Step],
        arm: usize,
        found: &Found,
        siblings: &[usize],
        position: usize,
    ) -> Option<usize> {
        let &entry = siblings.get(position)?;
        let completed = alternatives.get(arm)?;
        if !matches!(completed.expr, Expr::Node(..)) {
            return None;
        }
        let inner: Vec<(usize, u32)> = found
            .captures
            .iter()
            .filter(|&&(node, capture)| !(node == entry && completed.captures.contains(&capture)))
            .copied()
            .collect();
        let node = self.nodes[entry].node;
        let children = &self.nodes[entry].children;
        let mut death = None;
        for (index, other) in alternatives.iter().enumerate() {
            if !self.charge(entry, 1) {
                return None;
            }
            let Expr::Node(selector, sequence, negated) = &other.expr else {
                continue;
            };
            if index == arm
                || other.captures != completed.captures
                || other.quant != CaptureQuantifier::One
                || other.anchor
                || !negated.is_empty()
                || sequence.trailing_anchor
                || other.field.is_some_and(|field| node.field_id() != field)
                || !self.selector(selector, node)
                || !self.atom(other, siblings, position).is_empty()
            {
                continue;
            }
            // The longest matched prefix of the other arm is the waiting state.
            for waiting_at in (1..sequence.steps.len()).rev() {
                let waiting = &sequence.steps[waiting_at];
                if waiting.anchor {
                    continue;
                }
                let prefix = Sequence {
                    steps: sequence.steps[..waiting_at].to_vec(),
                    trailing_anchor: false,
                };
                let mut held = false;
                for partial in self.sequence_inner(&prefix, children, 0, entry, false, true) {
                    if !self.charge(entry, inner.len() + 1)
                        || !inner.iter().all(|c| partial.captures.contains(c))
                    {
                        continue;
                    }
                    held = true;
                    for &child in children.get(partial.next..).unwrap_or_default() {
                        if !self.charge(child, 1) {
                            return None;
                        }
                        if waiting
                            .field
                            .is_none_or(|field| self.nodes[child].node.field_id() == field)
                        {
                            death = death.max(Some(child * 2));
                        }
                    }
                }
                if held {
                    break;
                }
            }
        }
        death.filter(|&death| death > found.finish)
    }
}

fn dedup_sequence_out(out: &mut Vec<Found>, need_next: bool, need_first: bool) {
    if out.len() <= 1 {
        return;
    }
    let mut seen = std::collections::HashSet::with_capacity(out.len());
    out.retain(|m| {
        seen.insert((
            m.captures.clone(),
            if need_next { m.next } else { 0 },
            if need_first { m.first } else { 0 },
            m.finish,
            m.provisional,
        ))
    });
}

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used)]
mod tests {
    use super::super::super::types::{CaptureQuantifier, Expr, Selector, Sequence, Step};
    use super::super::model::{Matcher, Visit, entries};
    use crate::parse::parse;
    use crate::query::{Query, QueryCursor};

    #[test]
    fn sequence_dedup_preserves_distinct_finish_multiplicity() {
        let grammar = r#"{
            "name": "abstract_finish_mult",
            "extras": [{ "type": "PATTERN", "value": "[ \t\n]+" }],
            "rules": {
                "prog": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "a" } },
                "a": { "type": "STRING", "value": "a" }
            }
        }"#;
        let language = crate::compile_grammar_json(grammar, None).expect("compile");
        let query = Query::new(&language, "(prog (a) (a))").expect("query");
        let a_sym = language
            .symbols
            .iter()
            .position(|s| &*s.name == "a")
            .and_then(|i| u16::try_from(i).ok())
            .expect("a sym");
        let tree = parse(&language, b"a a a");
        let cursor = QueryCursor::new();
        let nodes = entries(Visit::root(tree.root(), &cursor), &cursor, None);
        let matcher = Matcher::new(&query, None, &nodes, None, false);
        let seq = Sequence {
            steps: vec![
                Step {
                    expr: Expr::Node(Selector::Symbol(a_sym), Sequence::default(), Vec::new()),
                    captures: Vec::new(),
                    quant: CaptureQuantifier::One,
                    field: None,
                    anchor: false,
                    offset: 0,
                },
                Step {
                    expr: Expr::Node(Selector::Symbol(a_sym), Sequence::default(), Vec::new()),
                    captures: Vec::new(),
                    quant: CaptureQuantifier::One,
                    field: None,
                    anchor: false,
                    offset: 1,
                },
            ],
            trailing_anchor: false,
        };
        let found = matcher.sequence(&seq, &nodes[0].children, 0, 0, false);
        let finishes: Vec<usize> = found.iter().map(|m| m.finish).collect();
        // Siblings at node indices [1, 2, 3]: pairs (1,2) -> finish 4, (1,3) -> finish 6, (2,3) -> finish 6.
        // Distinct `m.finish` values (4 and 6) must NOT be collapsed.
        assert_eq!(finishes, vec![4, 6]);
    }
}
