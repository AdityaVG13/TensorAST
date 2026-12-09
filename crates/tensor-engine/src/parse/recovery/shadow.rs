//! Differential shadow-mode verification harness (`#[cfg(feature = "shadow_audit")]`).
//!
//! Compares the baseline universal parser against candidate mechanisms
//! (`EndCell`, `MaskedDfa`, `RecoveryDag`) without affecting default/release
//! builds or reading environment variables in library code.

use crate::dump::dump2;
use crate::language::Language;
use crate::sha256::{hex, sha256};
use crate::tree::{NodeRef, Tree};
use std::cell::Cell;

thread_local! {
    static LEGACY_END_CELL: Cell<bool> = const { Cell::new(false) };
    static LEGACY_MASKED_DFA: Cell<bool> = const { Cell::new(false) };
    static LEGACY_RECOVERY_DAG: Cell<bool> = const { Cell::new(false) };
}

struct FlagGuard {
    cell: &'static std::thread::LocalKey<Cell<bool>>,
    prev: bool,
}

impl Drop for FlagGuard {
    fn drop(&mut self) {
        self.cell.with(|flag| flag.set(self.prev));
    }
}

pub(in crate::parse::recovery) fn legacy_end_cell_active() -> bool {
    LEGACY_END_CELL.with(Cell::get)
}

pub(in crate::parse) fn legacy_masked_dfa_active() -> bool {
    LEGACY_MASKED_DFA.with(Cell::get)
}

pub(in crate::parse::recovery) fn legacy_recovery_dag_active() -> bool {
    LEGACY_RECOVERY_DAG.with(Cell::get)
}

fn with_legacy_flag<T>(cell: &'static std::thread::LocalKey<Cell<bool>>, f: impl FnOnce() -> T) -> T {
    let prev = cell.with(|flag| flag.replace(true));
    let _guard = FlagGuard { cell, prev };
    f()
}

const MAX_RECORDED_MISMATCHES: usize = 16;

/// Candidate universal engine mechanism evaluated against the baseline parse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShadowMode {
    /// Invention 1: `PublicState` + materialized `END` cell / `END`-borrow separation.
    EndCell,
    /// Invention 3: unified token DFA with lexical modes as masks.
    MaskedDfa,
    /// Invention 2: identity-merged bounded recovery version DAG.
    RecoveryDag,
}

impl ShadowMode {
    /// Stable CLI/report identifier for this shadow candidate mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EndCell => "end-cell",
            Self::MaskedDfa => "masked-dfa",
            Self::RecoveryDag => "recovery-dag",
        }
    }

    /// Parse an explicit CLI flag value into a [`ShadowMode`].
    #[must_use]
    pub fn from_flag(label: &str) -> Option<Self> {
        match label {
            "end-cell" | "end_cell" | "EndCell" => Some(Self::EndCell),
            "masked-dfa" | "masked_dfa" | "MaskedDfa" => Some(Self::MaskedDfa),
            "recovery-dag" | "recovery_dag" | "RecoveryDag" => Some(Self::RecoveryDag),
            _ => None,
        }
    }
}

/// Structural mismatch recorded between baseline and candidate trees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShadowMismatch {
    /// Preorder node path where the difference occurred (e.g., `"0"` for root).
    pub path: String,
    /// Inclusive start byte in the baseline tree (or `0` when absent).
    pub baseline_start: u32,
    /// Exclusive end byte in the baseline tree (or `0` when absent).
    pub baseline_end: u32,
    /// Inclusive start byte in the candidate tree (or `0` when absent).
    pub candidate_start: u32,
    /// Exclusive end byte in the candidate tree (or `0` when absent).
    pub candidate_end: u32,
    /// Summary of the structural or digest divergence.
    pub detail: String,
}

/// Aggregate differential comparison report produced by [`parse_with_shadow`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShadowReport {
    /// Candidate mechanism evaluated in shadow mode.
    pub mode: ShadowMode,
    /// Whether baseline and candidate produced identical `TSDUMP/2` output.
    pub matched: bool,
    /// Lowercase SHA-256 hex digest of the baseline `TSDUMP/2` rendering.
    pub baseline_sha256: String,
    /// Lowercase SHA-256 hex digest of the candidate `TSDUMP/2` rendering.
    pub candidate_sha256: String,
    /// Whether the baseline tree root has an error (`has_error()`).
    pub baseline_has_error: bool,
    /// Whether the candidate tree root has an error (`has_error()`).
    pub candidate_has_error: bool,
    /// Total stored node count in the baseline tree.
    pub baseline_node_count: usize,
    /// Total stored node count in the candidate tree.
    pub candidate_node_count: usize,
    /// Bounded list of structural mismatches when `matched` is `false`.
    pub mismatches: Vec<ShadowMismatch>,
}

/// Parse `source` with the default engine and a legacy fallback shadow mode,
/// returning the default [`Tree`] alongside a [`ShadowReport`].
#[must_use]
pub fn parse_with_shadow<'l>(
    language: &'l Language,
    source: &[u8],
    mode: ShadowMode,
) -> (Tree<'l>, ShadowReport) {
    let baseline = crate::parse::parse(language, source);
    let candidate = run_candidate(language, source, mode);
    let report = compare_trees(mode, &baseline, &candidate);
    (baseline, report)
}

fn run_candidate<'l>(language: &'l Language, source: &[u8], mode: ShadowMode) -> Tree<'l> {
    let cell = match mode {
        ShadowMode::EndCell => &LEGACY_END_CELL,
        ShadowMode::MaskedDfa => &LEGACY_MASKED_DFA,
        ShadowMode::RecoveryDag => &LEGACY_RECOVERY_DAG,
    };
    with_legacy_flag(cell, || crate::parse::parse(language, source))
}

/// Compare two parsed trees for exact `TSDUMP/2` parity and summarize differences.
#[must_use]
fn compare_trees(
    mode: ShadowMode,
    baseline: &Tree<'_>,
    candidate: &Tree<'_>,
) -> ShadowReport {
    let base_dump = dump2(baseline);
    let cand_dump = dump2(candidate);
    let base_sha = hex(&sha256(base_dump.as_bytes()));
    let cand_sha = hex(&sha256(cand_dump.as_bytes()));
    let matched = base_sha == cand_sha && base_dump == cand_dump;

    let mut mismatches = Vec::new();
    if !matched {
        collect_node_diffs("0", baseline.root(), candidate.root(), &mut mismatches);
        if mismatches.is_empty() {
            mismatches.push(ShadowMismatch {
                path: String::from("0"),
                baseline_start: baseline.root().start_byte(),
                baseline_end: baseline.root().end_byte(),
                candidate_start: candidate.root().start_byte(),
                candidate_end: candidate.root().end_byte(),
                detail: String::from("TSDUMP/2 digest differs without node-header mismatch"),
            });
        }
    }

    ShadowReport {
        mode,
        matched,
        baseline_sha256: base_sha,
        candidate_sha256: cand_sha,
        baseline_has_error: baseline.root().has_error(),
        candidate_has_error: candidate.root().has_error(),
        baseline_node_count: baseline.nodes().len(),
        candidate_node_count: candidate.nodes().len(),
        mismatches,
    }
}

fn collect_node_diffs(
    path: &str,
    base: NodeRef<'_, '_>,
    cand: NodeRef<'_, '_>,
    out: &mut Vec<ShadowMismatch>,
) {
    let mut stack = vec![(path.to_owned(), base, cand)];
    while let Some((path, base, cand)) = stack.pop() {
        if out.len() >= MAX_RECORDED_MISMATCHES {
            break;
        }
        let differs = base.kind_id() != cand.kind_id()
            || base.start_byte() != cand.start_byte()
            || base.end_byte() != cand.end_byte()
            || base.is_named() != cand.is_named()
            || base.is_extra() != cand.is_extra()
            || base.is_missing() != cand.is_missing()
            || base.is_error() != cand.is_error()
            || base.has_error() != cand.has_error()
            || base.field_id() != cand.field_id()
            || base.child_count() != cand.child_count();

        if differs {
            out.push(ShadowMismatch {
                path,
                baseline_start: base.start_byte(),
                baseline_end: base.end_byte(),
                candidate_start: cand.start_byte(),
                candidate_end: cand.end_byte(),
                detail: format!(
                    "base(sym={},span={}..{},err={}/{},children={}) != cand(sym={},span={}..{},err={}/{},children={})",
                    base.kind_id(),
                    base.start_byte(),
                    base.end_byte(),
                    base.is_error(),
                    base.has_error(),
                    base.child_count(),
                    cand.kind_id(),
                    cand.start_byte(),
                    cand.end_byte(),
                    cand.is_error(),
                    cand.has_error(),
                    cand.child_count(),
                ),
            });
            continue;
        }

        for i in (0..base.child_count()).rev() {
            if let (Some(bc), Some(cc)) = (base.child(i), cand.child(i)) {
                stack.push((format!("{path}.{i}"), bc, cc));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ShadowMode, collect_node_diffs};
    use crate::language::Language;
    use crate::tree::{Node, Tree};

    #[test]
    fn shadow_mode_flags_round_trip() {
        for mode in [
            ShadowMode::EndCell,
            ShadowMode::MaskedDfa,
            ShadowMode::RecoveryDag,
        ] {
            assert_eq!(ShadowMode::from_flag(mode.as_str()), Some(mode));
        }
        assert_eq!(ShadowMode::from_flag("unknown"), None);
    }

    #[test]
    fn collect_node_diffs_handles_deep_trees_iteratively() {
        let language = Language::default();
        let depth = 8_000_usize;
        let mut base_nodes = Vec::with_capacity(depth + 1);
        let mut children = Vec::with_capacity(depth);
        for i in 0..=depth {
            let parent = if i == 0 {
                u32::MAX
            } else {
                u32::try_from(i - 1).unwrap_or(u32::MAX)
            };
            let child_count = u32::from(i < depth);
            let first_child = if i < depth {
                children.push(u32::try_from(i + 1).unwrap_or(u32::MAX));
                u32::try_from(i).unwrap_or(u32::MAX)
            } else {
                0
            };
            base_nodes.push(Node {
                symbol: 1,
                start: 0,
                end: 1,
                first_child,
                child_count,
                parent,
                ..Node::default()
            });
        }
        let mut cand_nodes = base_nodes.clone();
        cand_nodes[depth].end = 2;
        let base = Tree::from_parts(&language, base_nodes, children.clone(), 0, b"xy");
        let cand = Tree::from_parts(&language, cand_nodes, children, 0, b"xy");
        let mut mismatches = Vec::new();
        collect_node_diffs("0", base.root(), cand.root(), &mut mismatches);
        assert_eq!(mismatches.len(), 1);
        assert_eq!(mismatches[0].baseline_end, 1);
        assert_eq!(mismatches[0].candidate_end, 2);
    }
}
