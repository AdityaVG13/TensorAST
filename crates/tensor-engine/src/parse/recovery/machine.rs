//! Append-only symbolic history, token observation snapshots, and one-step
//! tree-free transitions for the unified symbolic recovery machine (`Machine`).
//!
//! Layer 2 (`facts -> machine`): imports only from `super::facts` and external
//! `crate::...` modules, with zero knowledge of competing frontiers, EOF pricing,
//! nomination, session scheduling, or `Builder` publication.

mod arena;
mod core;
mod extract;
mod resume;
mod return_ops;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::parse) enum ObsOrigin {
    StateLexer(u16),
    ErrorLexer,
    ExternalScanner {
        row: Option<u32>,
        mask_id: Option<u16>,
        zero_width: bool,
        eof_substituted: bool,
    },
    UnrecognizedRun,
    PhysicalEof,
    RangeBoundary,
    SourceNul,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::parse) struct Observation {
    pub token: crate::lexer::Token,
    pub after: crate::parse::deferred::ProbeCursor,
    pub provenance: ObsOrigin,
    pub origin: crate::states::PublicState,
    pub receiver: crate::table::StateId,
    pub keyword_fallback: Option<crate::lexer::Token>,
}

impl Observation {
    pub(in crate::parse) fn substituted_tail(self, end: u32) -> bool {
        self.token.start < self.token.end
            && self.token.end >= end
            && matches!(
                self.provenance,
                ObsOrigin::ExternalScanner {
                    eof_substituted: true,
                    ..
                }
            )
    }

    pub(in crate::parse::recovery) fn at_end(self) -> bool {
        self.token.symbol == crate::language::END
            || matches!(
                self.provenance,
                ObsOrigin::PhysicalEof | ObsOrigin::RangeBoundary
            )
    }
}

#[cfg(test)]
pub(crate) use arena::MergeEdge;
pub(crate) use arena::{Arena, IslandId, JournalId, StackId, StackValue};
pub(super) use core::{Extra, Finish, Head, HeadPhase, Machine, Operator, RecoveryOutcome, Step};
pub(super) use extract::{
    EofOwners, PreShiftInsert, PreShiftPrefix, ReturnTarget, extract_steps, preferred_eof_unit,
    preferred_eof_unit_info, try_insert_with_pre_shift,
};
pub(super) use return_ops::{
    complete_before_list_separator, extend_span, kept_bare_terminal, same_line_pop,
    shallow_skip_rejects_opener,
};
