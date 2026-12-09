//! When a match completes and which matches survive: laws observed on the
//! reference cursor (`ta-query-observer`), stated with their probes.
use super::super::types::{CaptureQuantifier, Expr, Selector, Step, charge, order};
use super::model::{Completed, Matcher, effective_top};

/// Identity is the ordered list of (node, capture id), scoped to one pattern
/// at one origin. Iterating the index would incorrectly reorder completions.
#[derive(Default)]
pub(super) struct CaptureLists(std::collections::BTreeSet<Box<[(usize, u32)]>>);

impl CaptureLists {
    pub(super) fn first(
        &mut self,
        matcher: &Matcher<'_, '_, '_>,
        origin: usize,
        captures: &mut [(usize, u32)],
        more: bool,
    ) -> Option<bool> {
        let byte = matcher.nodes[origin].node.start_byte();
        if !charge(matcher.control, byte, 1)
            || !order(captures, |&(node, _)| node, matcher.control, byte)
        {
            return None;
        }
        if self.0.is_empty() && !more {
            return Some(true);
        }
        let width = captures.len().saturating_add(1);
        let levels = self.0.len().checked_ilog2().unwrap_or(0) as usize + 1;
        if !matcher.charge(origin, width.saturating_mul(levels)) {
            return None;
        }
        Some(if more {
            self.0.insert(Box::from(&*captures))
        } else {
            !self.0.contains(&*captures)
        })
    }
}

/// Containment law: a completed match is dropped when another match of the
/// same pattern, rooted under the same parent, holds a strict superset of its
/// captures (both states meet at one step and the larger list survives). Text
/// predicates apply afterwards. Equal lists from different roots both stay
/// (swift highlights repeats them), and no oracle output in the corpus holds a
/// strict-subset pair. Oracle: go `func f(a, b, c) {}` with
/// `(parameter_list "(" @o ("," @s (_))* ")" @c)` gives only the two-separator
/// match; ruby `# c\nclass A\nend` with `((comment)* @doc . (class) @c)` gives
/// only doc+class, not a second match rooted at the class.
pub(super) fn drop_contained(
    matcher: &Matcher<'_, '_, '_>,
    completed: &mut Vec<Completed<'_, '_>>,
    kept: &[Vec<(usize, u32)>],
    byte: u32,
) -> bool {
    use std::collections::BTreeMap;
    let control = matcher.control;
    // Strict containment is impossible when all nonempty lists have equal width.
    let mut width = None;
    let mut comparable = false;
    for (index, row) in completed.iter().enumerate() {
        if !charge(control, byte, 1) {
            return false;
        }
        let len = kept[index].len();
        if !row.provisional && len != 0 && *width.get_or_insert(len) != len {
            comparable = true;
            break;
        }
    }
    if !comparable {
        return true;
    }
    let mut groups: BTreeMap<(usize, Option<usize>), Vec<usize>> = BTreeMap::new();
    for (index, matched) in completed.iter().enumerate() {
        if !charge(control, byte, 1) {
            return false;
        }
        if !matched.provisional {
            groups
                .entry((
                    matched.matched.pattern_index,
                    matcher.nodes[matched.origin].parent,
                ))
                .or_default()
                .push(index);
        }
    }
    let mut dropped = vec![false; completed.len()];
    for members in groups.values() {
        if members.len() < 2 {
            continue;
        }
        let mut by_node: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &member in members {
            for &(node, _) in &kept[member] {
                if !charge(control, byte, 1) {
                    return false;
                }
                by_node.entry(node).or_default().push(member);
            }
        }
        for &subset in members {
            let small = &kept[subset];
            let Some(&(first, _)) = small.first() else {
                continue;
            };
            for &superset in by_node.get(&first).map_or(&[][..], Vec::as_slice) {
                let large = &kept[superset];
                if !charge(control, byte, small.len() + 1) {
                    return false;
                }
                if large.len() > small.len() && small.iter().all(|c| large.contains(c)) {
                    dropped[subset] = true;
                    break;
                }
            }
        }
    }
    let mut index = 0;
    completed.retain(|_| {
        let keep = !dropped[index];
        index += 1;
        keep
    });
    true
}

/// A pattern rooted at a supertype with child steps does not check the root's
/// supertype ancestry: the root acts as `(_)`, while the children still pass
/// the structure check. A leaf supertype root or a nested supertype step does
/// check it. With a leading anchor the oracle reports no match at all.
/// Oracle (moonbit `fn main {\n  let a = 1\n  let (b, c) = (1, 2)\n}`):
/// `(_pattern (lowercase_identifier) @x) @p` gives p = `function_identifier`
/// (3..7), `let_expression` (12..21) and `tuple_pattern` twice;
/// `(_pattern (tuple_pattern) @x) @p` gives p = `let_expression` (24..43);
/// `(_pattern) @p` and `(let_expression (_pattern (lowercase_identifier) @x)
/// @q)` keep the ancestry check; `(_pattern . (lowercase_identifier) @x)` is
/// empty. Returns `Some(None)` for a pattern that never matches.
#[allow(clippy::option_option)]
pub(super) fn supertype_root(step: &Step) -> Option<Option<Step>> {
    let Expr::Node(Selector::Super(_, None), sequence, _) = &effective_top(step).expr else {
        return None;
    };
    if sequence.steps.first()?.anchor {
        return Some(None);
    }
    let mut root = step.clone();
    named_top(&mut root);
    Some(Some(root))
}

// Follows `effective_top` through single-step wrapper groups.
fn named_top(step: &mut Step) {
    let wrapper = step.captures.is_empty()
        && step.field.is_none()
        && !step.anchor
        && matches!(step.quant, CaptureQuantifier::One);
    match &mut step.expr {
        Expr::Group(sequence) if wrapper && sequence.steps.len() == 1 => {
            named_top(&mut sequence.steps[0]);
        }
        Expr::Node(selector, ..) => *selector = Selector::Named,
        _ => {}
    }
}
