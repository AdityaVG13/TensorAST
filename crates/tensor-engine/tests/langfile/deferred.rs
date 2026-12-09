use super::replace_section;
use super::fixture::{Block, literal_langfile};
use super::wire::{rejects_poison, section};
use tensor_engine::Language;

#[test]
#[allow(clippy::too_many_lines)]
fn balanced_group_calls_returns_and_summary_indices_are_validated_without_compiler() {
    use tensor_engine::{
        lexer::Token,
        parse::deferred::{choose, DecisionCache, Mechanism, ProbeCursor, ProbeToken},
        table::Action,
    };
    // One consuming call, one epsilon return, one action leaf. Mutants: dropping
    // GroupOp in the wire, conflating summary ids, unchecked return addresses,
    // accepting a nonconsuming call or a return without a caller.
    let mut deferred = Block::default();
    deferred.count(1);
    deferred.u8(4);
    deferred.u8(0);
    deferred.u16(0);
    deferred.u32(3);
    deferred.count(1);
    deferred.u32(3);
    deferred.u32(0);
    deferred.u32(0);
    deferred.u32(0);
    deferred.u64(0); // v2: no recognizer metadata on a finite group plan
    deferred.count(3);
    deferred.u32(u32::MAX);
    deferred.u32(0);
    deferred.count(1);
    deferred.u32(0);
    deferred.u16(0);
    deferred.u16(0);
    deferred.count(1);
    let call = deferred.0.len();
    deferred.u32(1);
    deferred.u32(u32::MAX);
    deferred.u32(1);
    deferred.u32(2);
    deferred.u32(0);
    deferred.count(1);
    deferred.u16(1);
    deferred.count(1);
    let transfer = deferred.0.len();
    deferred.u16(1);
    deferred.align();
    deferred.u32(u32::MAX);
    deferred.u32(0);
    deferred.count(0);
    deferred.count(1);
    let ret = deferred.0.len();
    deferred.u32(0);
    deferred.u32(u32::MAX);
    deferred.u32(2);
    deferred.u32(0);
    deferred.u32(0);
    deferred.count(0);
    deferred.count(1);
    deferred.u16(0);
    deferred.align();
    deferred.u32(0);
    deferred.u32(0);
    deferred.count(0);
    deferred.count(0);
    let langfile = replace_section(&literal_langfile(), 4, deferred.finish());
    let language = Language::from_bytes(&langfile).expect("valid call/return graph");
    assert_eq!(
        language.deferred.summary(0).unwrap().mechanism,
        Mechanism::BalancedGroups
    );
    let mut probes = 0;
    assert_eq!(
        choose(
            &language.deferred,
            0,
            &mut DecisionCache::default(),
            |_, from| {
                probes += 1;
                Some(ProbeToken {
                    token: Token {
                        symbol: 1,
                        start: from.pos,
                        end: from.pos + 1,
                    },
                    after: ProbeCursor {
                        pos: from.pos + 1,
                        snapshot: 0,
                    },
                    extras: 0,
                })
            },
            ProbeCursor {
                pos: 0,
                snapshot: 0
            }
        ),
        Some(Action::Accept)
    );
    assert_eq!(
        probes, 1,
        "epsilon return must not lex or lose the endpoint"
    );
    let base = section(&langfile, 4);
    for (offset, value, width) in [
        (call, 3, 4),
        (call + 8, 3, 4),
        (call + 12, 3, 4),
        (call + 16, u64::from(u32::MAX), 4),
        (transfer, 0, 2),
        (ret, u64::from(u32::MAX), 4),
        (ret + 8, 0, 4),
    ] {
        rejects_poison(&langfile, base + offset, value, width);
    }
    #[cfg(feature = "compiler")]
    assert_eq!(
        langfile,
        language.to_bytes(),
        "group namespace is wire-canonical"
    );
}

#[test]
fn recognizer_start_and_rank_metadata_are_validated_without_compiler() {
    use tensor_engine::parse::deferred::Mechanism;
    // Pins the late A3 fallback schema independently of the compiler. Mutants:
    // dropping the start token/state, treating ranks as optional on reductions,
    // accepting opaque metadata on finite plans, or unbounded candidate counts.
    let mut deferred = Block::default();
    deferred.count(1);
    deferred.u8(5);
    deferred.u8(0);
    deferred.u16(0);
    deferred.u32(0);
    deferred.count(2);
    deferred.u32(0);
    deferred.u32(1);
    deferred.u32(0);
    deferred.u32(0); // Shift 1
    deferred.u32(1);
    deferred.u32(0);
    deferred.u32(1);
    deferred.u32(0); // Reduce production 0
    let presence = deferred.0.len();
    deferred.u32(1);
    deferred.u32(0);
    let start = deferred.0.len();
    deferred.u32(0);
    deferred.u16(1);
    deferred.u16(0);
    deferred.count(2);
    let ranks = deferred.0.len();
    deferred.u64(0); // Shift has no rank
    deferred.u64(1); // Reduce: Some((0, 0))
    deferred.count(0); // no finite nodes
    let langfile = replace_section(&literal_langfile(), 4, deferred.finish());
    let language = Language::from_bytes(&langfile).expect("valid recognizer metadata");
    assert_eq!(
        language.deferred.summary(0).unwrap().mechanism,
        Mechanism::Recognizers
    );
    let base = section(&langfile, 4);
    for (offset, value, width) in [
        (8, 4, 1),
        (12, 1, 4),
        (presence, 2, 4),
        (start, 4, 4),
        (start + 4, 3, 2),
        (ranks, 2, 1),
        (ranks, 1, 1),
        (ranks + 2, 1, 2),
        (ranks + 8, 0, 1),
    ] {
        rejects_poison(&langfile, base + offset, value, width);
    }
    #[cfg(feature = "compiler")]
    assert_eq!(
        langfile,
        language.to_bytes(),
        "recognizer metadata is lossless"
    );
}

#[test]
fn forged_consuming_probe_that_discards_output_terminates() {
    use tensor_engine::{
        lexer::Token,
        parse::deferred::{choose, DecisionCache, ProbeCursor, ProbeToken},
    };
    // Structurally valid self-loop: probe output is cursor 1, but the edge
    // transfers cursor 0. A guard looking only at token.end would loop forever.
    let original = literal_langfile();
    let mut deferred = Block::default();
    deferred.count(1);
    deferred.u8(1);
    deferred.u8(0);
    deferred.u8(0);
    deferred.u8(0);
    deferred.u32(1); // CombinedStates, one node
    deferred.count(1);
    deferred.u32(3);
    deferred.u32(0);
    deferred.u32(0);
    deferred.u32(0); // candidate Accept
    deferred.u64(0); // no recognizer metadata
    deferred.count(1);
    deferred.u32(u32::MAX);
    deferred.u32(0); // nonleaf
    deferred.count(1);
    deferred.u32(0);
    deferred.u16(0);
    deferred.u16(0); // probe state 0, register 0
    deferred.count(1);
    deferred.u32(0);
    deferred.u32(u32::MAX); // target self, no reused output
    deferred.u32(0);
    deferred.u32(0);
    deferred.u32(0); // no group operation
    deferred.count(1);
    deferred.u16(1); // token x
    deferred.count(1);
    deferred.u16(0); // retain old cursor, discard advanced output
    let forged = replace_section(&original, 4, deferred.finish());
    let language = Language::from_bytes(&forged).expect("structurally valid graph");
    let mut calls = 0;
    let action = choose(
        &language.deferred,
        0,
        &mut DecisionCache::default(),
        |_, from| {
            calls += 1;
            assert!(calls < 16, "cycle guard failed");
            Some(ProbeToken {
                token: Token {
                    symbol: 1,
                    start: from.pos,
                    end: from.pos + 1,
                },
                after: ProbeCursor {
                    pos: from.pos + 1,
                    snapshot: 0,
                },
                extras: 0,
            })
        },
        ProbeCursor {
            pos: 0,
            snapshot: 0,
        },
    );
    assert_eq!(action, None);
}
