//! Unified EOF, layout exhaustion, and clean trial probes for the symbolic recovery machine.
//! Layer 4 in `facts -> machine -> frontier -> eof -> nominate -> session -> publish`.
//! Never imports `Builder` or higher layers (`nominate`, `session`, `publish`).
//!
//! Pure facade over strictly acyclic submodules (`eof/*`, zero back-imports into `super`):
//! `primitives` -> `gates` -> {`sibling_gates`, `terminator_gates`, `exhausted`}
//! `gates` + `terminator_gates` -> `slot_viability`
//! `primitives` -> {`cost`, `completion`}
//! `primitives` + `sibling_gates` + `slot_viability` -> `closer`
//! `primitives` + `gates` + `sibling_gates` -> `arbitration`

mod arbitration;
mod closer;
mod completion;
mod cost;
mod exhausted;
mod gates;
mod primitives;
mod sibling_gates;
mod slot_viability;
mod terminator_gates;

pub(super) use arbitration::{extra_end_prices_out, record_finished};
pub(super) use closer::eof_return_with_closer;
pub(super) use completion::{
    EofCompletion, count_eof_missing_copies, empty_suffix_completion, eof_completion,
    filter_eof_potential_pasts, retain_eof_reachable,
};
pub(super) use cost::{best_halted_past, layout_return_price};
pub(super) use exhausted::{
    ExhaustedOutcome, bind_completed_pasts, closer_padding_cursor, eof_insertion_competitor,
    eof_return_from_optional_group, prefer_unprojected_eof_past, receives_layout_boundary,
    resolve_exhausted_layout, retain_physical_end, rotate_crossed_layout_root,
};
pub(super) use gates::{
    EofMissingOutcome, EofReduceMode, resolve_materialized_end_cell, return_before_optional_body,
};
pub(super) use primitives::{
    TrialEnd, clean_shifted_opener, completes_accepting_document, extract_journal_steps,
    extract_stack_entries, extract_stack_values, extract_states, insertion_versions,
    is_empty_end_return, journal_reduce_actions, observes_held, push_zero_width_head,
    reduce_sim_states, run_midstream_trial, same_stack_slot, stack_accepts_end, stack_contains,
    top_non_extra, trial_return_end, walk_hidden_units,
};
pub(super) use sibling_gates::{eof_terminator_completion, return_to_sibling_caller};
pub(super) use slot_viability::{
    complete_word_before_eof_literal, completes_document_root, eof_alias_has_owner,
    eof_missing_reaches_goal, filter_eof_owners_targets,
};
pub(super) use terminator_gates::leaf_body_closer;
