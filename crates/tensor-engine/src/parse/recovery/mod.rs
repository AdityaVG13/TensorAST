//! Tree-free grammar facts and unified symbolic recovery machine (USRM).
#![allow(
    clippy::too_many_lines,
    clippy::similar_names,
    clippy::if_not_else,
    clippy::single_match_else,
    clippy::ref_option,
    clippy::manual_let_else,
    clippy::needless_continue,
    clippy::redundant_else,
    clippy::implicit_clone,
    clippy::cast_possible_truncation,
    clippy::unnecessary_wraps,
    clippy::elidable_lifetime_names,
    clippy::redundant_closure_for_method_calls,
    clippy::many_single_char_names,
    clippy::option_option,
    clippy::items_after_statements,
    clippy::assigning_clones,
    clippy::needless_pass_by_value
)]

mod dag;
mod eof;
mod facts;
mod frontier;
mod machine;
mod nominate;
mod publish;
mod session;
#[cfg(feature = "shadow_audit")]
pub(crate) mod shadow;
pub mod trace;

pub(crate) use facts::RecoveryIndex;
pub(in crate::parse) use frontier::progress_dominates;
pub(in crate::parse) use machine::{ObsOrigin, Observation};
pub(in crate::parse) use publish::{attach, hold_repeated_entry, tail};
pub(in crate::parse) use session::{PreparedPlan, rejected, rejected_joined};
#[cfg(feature = "shadow_audit")]
pub use shadow::{ShadowMismatch, ShadowMode, ShadowReport, parse_with_shadow};
pub use trace::{LawId, RecoveryEvent, RecoveryTrace};

impl crate::language::Language {
    pub(crate) fn recovery_index(
        &self,
        work: crate::control::Work<'_>,
        position: usize,
    ) -> Result<&RecoveryIndex, crate::control::Refusal> {
        let slot = &self.derived.3;
        if let Some(index) = slot.get() {
            return Ok(index);
        }
        let index = RecoveryIndex::derive(self, work, position)?;
        Ok(slot.get_or_init(|| index))
    }
}

/// Unified symbolic recovery entry point (permanent sole recovery engine).
#[allow(clippy::too_many_arguments)]
pub(in crate::parse) fn run(
    language: &crate::language::Language,
    source: &[u8],
    builder: &mut crate::parse::builder::Builder,
    stack: &mut Vec<crate::parse::Entry>,
    frames: &mut Vec<usize>,
    input: &mut crate::parse::input::Input<'_, '_, '_>,
    pos: &mut u32,
    actual: Option<crate::parse::provenance::ObservedToken>,
) -> bool {
    let mut publication = publish::Publication {
        language,
        builder,
        stack,
        frames,
        input,
        pos,
    };
    let entry_pos = *publication.pos;
    let entry_state = publication.stack.last().map_or(0, |e| e.state);
    let in_extra = !publication.frames.is_empty();
    let at_end = actual.is_some_and(|o| o.token.symbol == crate::language::END)
        || (actual.is_none()
            && publication.input.separator_end(entry_pos) >= publication.input.end_byte());
    if actual.is_none() && publication.frames.is_empty() {
        match publication.try_exhausted_layout(source) {
            Ok(Some(resumed)) => {
                trace::emit(|| RecoveryEvent::EnterRecovery {
                    pos: entry_pos,
                    state: entry_state,
                    look: None,
                    at_end,
                    in_extra,
                });
                return resumed;
            }
            Ok(None) => {}
            Err(_) => return false,
        }
    }
    let (mut machine, seed) = match publication.seed_with_lookahead(actual) {
        Ok(Some(seeded)) => {
            let look = actual
                .map(|o| o.token.symbol)
                .or_else(|| seeded.1.look.map(|o| o.token.symbol));
            trace::emit(|| RecoveryEvent::EnterRecovery {
                pos: entry_pos,
                state: entry_state,
                look,
                at_end,
                in_extra,
            });
            seeded
        }
        Ok(None) => {
            let look = actual.map(|o| o.token.symbol).or(Some(if at_end {
                crate::language::END
            } else {
                crate::language::ERROR
            }));
            trace::emit(|| RecoveryEvent::EnterRecovery {
                pos: entry_pos,
                state: entry_state,
                look,
                at_end,
                in_extra,
            });
            return publication.recover_on_abort(source, actual, at_end);
        }
        Err(_) => return false,
    };
    // Reuse an already-proved multi-owner plan from `session::rejected_joined` if it matches.
    if publication.frames.is_empty()
        && publication.input.contextual_end.is_none()
        && let Some(look) = seed.look
        && let Some(states) = publication.summarize_states()
        && let Some(plan) = publication.input.take_prepared_if(
            &states,
            seed.cursor,
            look.token,
            look.after,
            |_| true,
        )
    {
        return publication.replay_prepared(plan).unwrap_or(false);
    }
    match session::run(
        &mut machine,
        publication.input,
        source,
        seed,
        frontier::Policy::TransitiveProgress,
    ) {
        Ok(Some(res)) => {
            #[cfg(all(test, feature = "compiler"))]
            experiment::record_stats(res.stats);
            publication
                .replay(&machine, res.winner, res.normal_path)
                .unwrap_or(false)
        }
        Ok(None) => publication.recover_on_abort(source, actual, at_end),
        Err(_) => false,
    }
}

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#[path = "../../../tests/parse/recovery_experiment.rs"]
pub(super) mod experiment;

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]
#[path = "../../../tests/parse/recovery_index.rs"]
mod tests;

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#[path = "../../../tests/parse/recovery_arena.rs"]
mod arena_tests;

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#[path = "../../../tests/parse/recovery_machine.rs"]
mod machine_tests;

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#[path = "../../../tests/parse/recovery_replay.rs"]
mod replay_tests;

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#[path = "../../../tests/parse/recovery_condense.rs"]
mod condense_tests;

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#[path = "../../../tests/parse/recovery_deferred.rs"]
mod deferred_tests;

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#[path = "../../../tests/parse/recovery_eof.rs"]
mod eof_tests;

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#[path = "../../../tests/parse/recovery_extra_frame.rs"]
mod extra_frame_tests;

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#[path = "../../../tests/parse/recovery_nested_eof_caller.rs"]
mod nested_eof_caller_tests;

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#[path = "../../../tests/parse/recovery_end_cell.rs"]
mod end_cell_tests;

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#[path = "../../../tests/parse/recovery_dag.rs"]
mod dag_tests;
