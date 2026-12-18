//! Potential-reduction expansion, missing-token nomination, shallow-first return summaries,
//! cohort alignment/arbitration, and mid-stream repair competitors.
//! Layer 5 in `facts -> machine -> frontier -> eof -> nominate -> session -> publish`.
//! Never imports `session`, `publish`, `Builder`, or materializes syntax trees.

mod boundary;
mod cohort;
mod missing;
mod potential;
mod repair;

pub(super) use boundary::{prepare_boundary, single_document_body};
pub(super) use cohort::{
    CohortPast, capture_cohort, completed_repair_return, order_captured_returns, parked_return,
    record_nominees, resolve_cohort_action,
};
pub(super) use missing::{MissingCandidate, collect_return_targets, nominate_missing};
pub(super) use potential::expand_potential_pasts;
pub(super) use repair::{
    emit_missing_frontier, insertion_competitor, passed_caller_closer,
    retain_completed_group_return, retain_word_before_scanner_end,
    retry_missing_after_empty_answer, seals_group_before_punctuation, skipped_name_opener,
    try_twin_missing,
};
