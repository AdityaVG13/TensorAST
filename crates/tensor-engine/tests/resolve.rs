//! Black-box fixtures: CLI v0.25.10 `generate src/grammar.json`, `build -o
//! probe.dylib`, then `ta-oracle-new --library ./probe.dylib NAME --dump2`.
//! Scratch roots: /private/tmp/ta-e7-oracle/{look,combined,tie,sum} and
//! /private/tmp/ta-w2a-lex. No generated implementation source was read.
//! Engine tests await the single orchestrator build; admission is not a claim.

#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use tensor_engine::compile::control::Budget;
use tensor_engine::lr::LrAction;
use tensor_engine::parse::deferred::{
    self, DecisionCache, DecisionSummary, Mechanism, ProbeCursor, ProbeToken,
};
use tensor_engine::table::Action;
use tensor_engine::{dump::dump2, grammar, lr, parse, resolve};

use crate::support::{lang_cache, par};
use lang_cache::compile_grammar_json;

const LOOK: &str = r#"{
 "name":"e7_look","rules":{
  "source":{"type":"CHOICE","members":[
   {"type":"SEQ","members":[{"type":"SYMBOL","name":"a"},{"type":"STRING","value":"!"},{"type":"STRING","value":"u"}]},
   {"type":"SEQ","members":[{"type":"SYMBOL","name":"b"},{"type":"STRING","value":"!"},{"type":"STRING","value":"v"}]}]},
  "a":{"type":"SYMBOL","name":"id"},
  "b":{"type":"SYMBOL","name":"id"},
  "id":{"type":"PATTERN","value":"x"}},
 "extras":[],"conflicts":[["a","b"]]
}"#;

const COMBINED: &str = r#"{
 "name":"e7_combined","rules":{
  "source":{"type":"CHOICE","members":[
   {"type":"SEQ","members":[{"type":"SYMBOL","name":"a"},{"type":"REPEAT","content":{"type":"STRING","value":"m"}},{"type":"STRING","value":"!"}]},
   {"type":"SEQ","members":[{"type":"SYMBOL","name":"b"},{"type":"REPEAT","content":{"type":"STRING","value":"m"}},{"type":"STRING","value":"?"}]}]},
  "a":{"type":"SYMBOL","name":"id"},
  "b":{"type":"SYMBOL","name":"id"},
  "id":{"type":"PATTERN","value":"x"}},
 "extras":[],"conflicts":[["a","b"]]
}"#;

const TIE: &str = r#"{
 "name":"e7_tie","rules":{
  "source":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"b"},{"type":"SYMBOL","name":"a"}]},
  "a":{"type":"SYMBOL","name":"id"},
  "b":{"type":"SYMBOL","name":"id"},
  "id":{"type":"PATTERN","value":"x"}},
 "extras":[],"conflicts":[["a","b"]]
}"#;

const DYNAMIC: &str = r#"{
 "name":"e7_tie","rules":{
  "source":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"b"},{"type":"SYMBOL","name":"a"}]},
  "a":{"type":"PREC_DYNAMIC","value":1,"content":{"type":"PREC_DYNAMIC","value":4,"content":{"type":"SYMBOL","name":"id"}}},
  "b":{"type":"PREC_DYNAMIC","value":3,"content":{"type":"SYMBOL","name":"id"}},
  "id":{"type":"PATTERN","value":"x"}},
 "extras":[],"conflicts":[["a","b"]]
}"#;

const SUM: &str = r#"{
 "name":"e7_sum","rules":{
  "source":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"left"},{"type":"SYMBOL","name":"right"}]},
  "left":{"type":"SEQ","members":[{"type":"SYMBOL","name":"a"},{"type":"STRING","value":"!"}]},
  "right":{"type":"PREC_DYNAMIC","value":4,"content":{"type":"SEQ","members":[{"type":"SYMBOL","name":"b"},{"type":"STRING","value":"!"}]}},
  "a":{"type":"PREC_DYNAMIC","value":3,"content":{"type":"SYMBOL","name":"id"}},
  "b":{"type":"PREC_DYNAMIC","value":1,"content":{"type":"SYMBOL","name":"id"}},
  "id":{"type":"PATTERN","value":"x"}},
 "extras":[],"conflicts":[["a","b"]]
}"#;

/// Resolve and validate every declared-conflict cell in `json`. Uses the
/// lookahead-merged automaton unless `resolve` refuses stationary cycles from
/// merge-added reductions (e.g. Rust), falling back to the exact automaton.
fn analyzed(json: &str) -> Vec<DecisionSummary> {
    let input = grammar::load::from_json(json, &Budget::default()).unwrap();
    let grammar = grammar::prepare::prepare(&input, &Budget::default()).unwrap();
    let raw = lr::build(&grammar, &Budget::default(), lr::MergeLaw::Lookahead).unwrap();
    let (conflicts, real_states, resolved, tables) = {
        let conflicts = raw.conflict_cells().len();
        let real_states = raw.states.len();
        match resolve::resolve(&grammar, raw, &Budget::default()) {
            Ok((resolved, tables)) => (conflicts, real_states, resolved, tables),
            Err(error) if error.kind == tensor_engine::CompileErrorKind::Unsupported => {
                let exact = lr::build(&grammar, &Budget::default(), lr::MergeLaw::Exact).unwrap();
                let conflicts = exact.conflict_cells().len();
                let real_states = exact.states.len();
                let (resolved, tables) = resolve::resolve(&grammar, exact, &Budget::default()).unwrap();
                (conflicts, real_states, resolved, tables)
            }
            Err(error) => panic!("{error}"),
        }
    };
    assert!(
        conflicts > 0,
        "fixture must exercise an actual declared-conflict cell"
    );
    assert!(resolved.conflict_cells().is_empty());
    assert_eq!(resolved.decision_base as usize, real_states);
    assert_eq!(tables.len(), conflicts);
    let mut found = 0;
    for state in &resolved.states[..real_states] {
        for (_, actions) in &state.actions {
            for action in actions {
                if let LrAction::Deferred { decision } = *action {
                    assert!(tables.summary(decision).is_some());
                    found += 1;
                }
                if let LrAction::Shift { state, .. } = *action {
                    assert!(
                        (state as usize) < real_states,
                        "real shift enters a decision context"
                    );
                }
            }
        }
        assert!(state.gotos.iter().all(|e| (e.1 as usize) < real_states));
    }
    assert_eq!(found, conflicts);
    (0..tables.len())
        .map(|id| tables.summary(u32::try_from(id).unwrap()).unwrap())
        .collect()
}

fn dump(json: &str, source: &[u8]) -> String {
    let language = compile_grammar_json(json, None).unwrap();
    dump2(&parse::parse(&language, source))
}

fn first_deferred(language: &tensor_engine::Language, balanced_only: bool) -> u32 {
    let table = &language.table;
    (0..u32::try_from(table.state_count()).unwrap())
        .flat_map(|s| table.action_cells(s))
        .flat_map(|(_, actions)| actions)
        .find_map(|action| match *action {
            Action::Deferred { decision }
                if !balanced_only
                    || language
                        .deferred
                        .summary(decision)
                        .is_some_and(|s| s.mechanism == Mechanism::BalancedGroups) =>
            {
                Some(decision)
            }
            _ => None,
        })
        .unwrap()
}

fn probe_token<'a>(
    language: &'a tensor_engine::Language,
    source: &'a [u8],
    calls: &'a std::cell::Cell<usize>,
    keep_snapshot: bool,
) -> impl FnMut(u32, ProbeCursor) -> Option<ProbeToken> + 'a {
    move |state, from| {
        calls.set(calls.get() + 1);
        let mode = language.table.modes(state)?.0;
        let token = tensor_engine::lexer::next_token(&language.lexer, mode, source, from.pos)?;
        Some(ProbeToken {
            token,
            after: ProbeCursor {
                pos: token.end,
                snapshot: if keep_snapshot { from.snapshot } else { 0 },
            },
            extras: 0,
        })
    }
}

// Exhaustion is an explicit refusal, not a shorter proof or recognizer fallback.
#[test]
fn compilation_budget_refuses_instead_of_truncating_a_conflict() {
    let input = grammar::load::from_json(LOOK, &Budget::default()).unwrap();
    let prepared = grammar::prepare::prepare(&input, &Budget::default()).unwrap();
    let raw = lr::build(&prepared, &Budget::default(), lr::MergeLaw::Lookahead).unwrap();
    assert!(!raw.conflict_cells().is_empty());
    let resolve_work = |work| {
        let mut limits = tensor_engine::compile::CompileLimits::default();
        limits.max_stage_work[4] = work;
        tensor_engine::compile::control::Budget::new(limits)
    };
    let denied = resolve::resolve(&prepared, raw.clone(), &resolve_work(0));
    assert!(
        denied.is_err(),
        "zero work must not admit a declared conflict"
    );
    let error = denied.err().unwrap();
    assert_eq!(error.stage, "resolve");
    assert_eq!(error.kind, tensor_engine::CompileErrorKind::Resource);
    let (resolved, tables) = resolve::resolve(&prepared, raw, &resolve_work(100_000))
        .expect("a sufficient budget preserves the complete finite proof");
    assert!(resolved.conflict_cells().is_empty());
    assert!(!tables.is_empty());
}

// Kills action[0], a one-token-only resolver, and forgotten Deferred assembly.
#[test]
fn two_token_decision_matches_both_oracle_readings() {
    let summaries = analyzed(LOOK);
    assert!(
        summaries
            .iter()
            .any(|s| matches!(s.mechanism, Mechanism::Lookahead(2 | 3)))
    );
    let expected = concat!(
        "TSDUMP/2\n",
        "0\tsource\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t3\n",
        "0.0\ta\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.0\tid\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
        "0.1\t!\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
        "0.2\tu\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n",
    );
    assert_eq!(dump(LOOK, b"x!u"), expected);
    let other = expected
        .replace("0.0\ta\t", "0.0\tb\t")
        .replace("0.2\tu\t", "0.2\tv\t");
    assert_eq!(dump(LOOK, b"x!v"), other);
}

// Kills a fixed token window disguised as subset construction; m* is unbounded.
#[test]
fn finite_combined_states_handle_unbounded_flat_prefix() {
    assert!(
        analyzed(COMBINED)
            .iter()
            .any(|s| s.mechanism == Mechanism::CombinedStates)
    );
    let expected = concat!(
        "TSDUMP/2\n",
        "0\tsource\t0\t6\t0\t0\t0\t6\t-\tn\t-\t-\t-\t-\t6\n",
        "0.0\tb\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.0\tid\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
        "0.1\tm\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
        "0.2\tm\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n",
        "0.3\tm\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
        "0.4\tm\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n",
        "0.5\t?\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n",
    );
    assert_eq!(dump(COMBINED, b"xmmmm?"), expected);
    let language = compile_grammar_json(COMBINED, None).unwrap();
    let source = format!("x{}?", "m".repeat(1024));
    let tree = parse::parse(&language, source.as_bytes());
    assert!(!tree.root().has_error());
    assert_eq!(tree.root().child(0).unwrap().kind(), "b");
    assert_eq!(tree.root().child_count(), 1026);
}

// Kills treating prec.dynamic as static precedence, nested annotation summing,
// and tie selection based on CHOICE order rather than production declaration.
#[test]
fn true_ties_use_dynamic_precedence_then_oracle_rule_order() {
    assert!(
        analyzed(TIE)
            .iter()
            .any(|s| s.mechanism == Mechanism::RuleOrder)
    );
    assert!(
        analyzed(DYNAMIC)
            .iter()
            .any(|s| s.mechanism == Mechanism::DynamicPrecedence)
    );
    let expected = concat!(
        "TSDUMP/2\n",
        "0\tsource\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0\ta\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.0\tid\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
    );
    assert_eq!(dump(TIE, b"x"), expected);
    assert_eq!(
        dump(DYNAMIC, b"x"),
        expected.replace("0.0\ta\t", "0.0\tb\t")
    );
    // Independent CLI sr_probe_0..3: the completed enclosing constituent,
    // not the initial Shift/Reduce tag or an alias, orders an equal mixed tie.
    for reverse in [false, true] {
        for alias in [false, true] {
            let expr = r#""expr":{"type":"SEQ","members":[{"type":"SYMBOL","name":"id"},{"type":"STRING","value":";"}]}"#;
            let decl = r#""decl":{"type":"SEQ","members":[{"type":"SYMBOL","name":"ty"},{"type":"STRING","value":";"}]}"#;
            let ty = if alias {
                r#"{"type":"ALIAS","content":{"type":"SYMBOL","name":"id"},"value":"type_id","named":true}"#
            } else {
                r#"{"type":"SYMBOL","name":"id"}"#
            };
            let rules = if reverse {
                format!("{decl},{expr}")
            } else {
                format!("{expr},{decl}")
            };
            let json = format!(
                r#"{{"name":"mixed_tie","rules":{{"source":{{"type":"CHOICE","members":[{{"type":"SYMBOL","name":"expr"}},{{"type":"SYMBOL","name":"decl"}}]}},{rules},"ty":{ty},"id":{{"type":"PATTERN","value":"x"}}}},"extras":[],"conflicts":[["expr","ty"]]}}"#
            );
            let mut expected = concat!(
                "TSDUMP/2\n",
                "0\tsource\t0\t2\t0\t0\t0\t2\t-\tn\t-\t-\t-\t-\t1\n",
                "0.0\texpr\t0\t2\t0\t0\t0\t2\t-\tn\t-\t-\t-\t-\t2\n",
                "0.0.0\tid\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
                "0.0.1\t;\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n"
            )
            .to_owned();
            if reverse {
                let child = if alias { "type_id" } else { "id" };
                expected = expected.replace("\texpr\t", "\tdecl\t").replace(
                    "0.0.0\tid\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
                    &format!("0.0.0\tty\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n0.0.0.0\t{child}\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n")
                );
            }
            assert_eq!(
                dump(&json, b"x;"),
                expected,
                "reverse={reverse} alias={alias}"
            );
        }
    }
}

// Kills choosing the highest immediate reduction (3) rather than summing each
// finished reading: right = b(1) + right(4) = 5, left = a(3) + left(0) = 3.
#[test]
fn dynamic_scores_include_later_reductions() {
    assert!(analyzed(SUM).iter().any(|s| s.dynamic_ties));
    assert_eq!(
        dump(SUM, b"x!"),
        concat!(
            "TSDUMP/2\n",
            "0\tsource\t0\t2\t0\t0\t0\t2\t-\tn\t-\t-\t-\t-\t1\n",
            "0.0\tright\t0\t2\t0\t0\t0\t2\t-\tn\t-\t-\t-\t-\t2\n",
            "0.0.0\tb\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
            "0.0.0.0\tid\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
            "0.0.1\t!\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
        )
    );
}

// Kills the former silent action-zero return on unknown decision ids. A failed
// probe is NOT asserted to return None: a failed candidate dies like a GLR
// version and the survivor continues, so the driver reports the error at the
// failing token rather than at the (valid) conflict lookahead.
#[test]
fn unknown_decision_ids_never_choose_the_first_action() {
    let language = compile_grammar_json(LOOK, None).unwrap();
    assert_eq!(
        deferred::choose(
            &language.deferred,
            u32::MAX,
            &mut DecisionCache::default(),
            |_, _| None,
            ProbeCursor {
                pos: 2,
                snapshot: 0
            }
        ),
        None
    );
}

// CLI scratch ta-w2a-lex: these readings require distinct lex modes and
// different byte cursors. Kills union lexing, min/max token-end shortcuts, and
// treating one candidate's lexical failure as a failure of the entire decision.
#[test]
fn candidate_modes_keep_distinct_token_boundaries() {
    let mut json: tensor_json::Value = tensor_json::from_str(LOOK).unwrap();
    json["rules"]["source"]["members"][0]["members"][2] = tensor_json::json!({"type":"SEQ","members":[
        {"type":"STRING","value":"if"},{"type":"STRING","value":"u"}
    ]});
    json["rules"]["source"]["members"][1]["members"][2] = tensor_json::json!({"type":"SEQ","members":[
        {"type":"SYMBOL","name":"name"},{"type":"STRING","value":"?"}
    ]});
    json["rules"]["name"] = tensor_json::json!({"type":"PATTERN","value":"[a-z]+"});
    let json = json.to_string();
    analyzed(&json);
    assert_eq!(
        dump(&json, b"x!ifu"),
        concat!(
            "TSDUMP/2\n",
            "0\tsource\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t-\t4\n",
            "0.0\ta\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
            "0.0.0\tid\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
            "0.1\t!\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
            "0.2\tif\t2\t4\t0\t2\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
            "0.3\tu\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n",
        )
    );
    assert_eq!(
        dump(&json, b"x!ifu?"),
        concat!(
            "TSDUMP/2\n",
            "0\tsource\t0\t6\t0\t0\t0\t6\t-\tn\t-\t-\t-\t-\t4\n",
            "0.0\tb\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
            "0.0.0\tid\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
            "0.1\t!\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
            "0.2\tname\t2\t5\t0\t2\t0\t5\t-\tn\t-\t-\t-\t-\t0\n",
            "0.3\t?\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n",
        )
    );
}

// CLI scratch ta-w2a-extras: disjoint ordinary tokens ab/b can both recognize
// the same input when the latter mode skips extra a. Kills coherent-union and
// disjoint-token-tuple shortcuts that ignore token starts and separator paths.
#[test]
fn candidate_modes_preserve_contextual_extra_skipping() {
    let mut json: tensor_json::Value = tensor_json::from_str(LOOK).unwrap();
    json["rules"]["source"]["members"][0]["members"][2] =
        tensor_json::json!({"type":"STRING","value":"ab"});
    json["rules"]["source"]["members"][1]["members"][2] =
        tensor_json::json!({"type":"STRING","value":"b"});
    json["rules"]["b"] = tensor_json::json!({"type":"PREC_DYNAMIC","value":1,"content":{"type":"SYMBOL","name":"id"}});
    json["extras"] = tensor_json::json!([{"type":"STRING","value":"a"}]);
    assert_eq!(
        dump(&json.to_string(), b"x!ab"),
        concat!(
            "TSDUMP/2\n",
            "0\tsource\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t3\n",
            "0.0\tb\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
            "0.0.0\tid\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
            "0.1\t!\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
            "0.2\tb\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
        )
    );
}

// Reuses the oracle LOOK outcomes at two positions in one immutable byte stream.
// Kills per-call-only caching and omitting cursor positions from the memo key.
#[test]
fn decision_outcomes_are_memoized_by_exact_cursor_configuration() {
    let language = compile_grammar_json(LOOK, None).unwrap();
    let decision = first_deferred(&language, false);
    let source = b"x!u x!v";
    let calls = std::cell::Cell::new(0usize);
    let mut probe = probe_token(&language, source, &calls, false);
    let mut cache = DecisionCache::default();
    let first = deferred::choose(
        &language.deferred,
        decision,
        &mut cache,
        &mut probe,
        ProbeCursor {
            pos: 2,
            snapshot: 0,
        },
    );
    assert!(first.is_some());
    let before = calls.get();
    assert_eq!(
        deferred::choose(
            &language.deferred,
            decision,
            &mut cache,
            &mut probe,
            ProbeCursor {
                pos: 2,
                snapshot: 0
            }
        ),
        first
    );
    assert_eq!(
        calls.get(),
        before,
        "a memo hit must not lex or walk the suffix again"
    );
    let second = deferred::choose(
        &language.deferred,
        decision,
        &mut cache,
        &mut probe,
        ProbeCursor {
            pos: 6,
            snapshot: 0,
        },
    );
    assert!(second.is_some());
    assert_ne!(
        first, second,
        "different positions have different oracle readings"
    );
}

// Same oracle LOOK distinction under 160 ordinary caller prefixes. Kills the
// old 128-path guard masquerading as a language limitation; no state is dropped.
#[test]
fn finite_reverse_callers_survive_more_than_128_labelled_paths() {
    let mut json: tensor_json::Value = tensor_json::from_str(LOOK).unwrap();
    let choices = json["rules"]["source"]["members"]
        .as_array()
        .unwrap()
        .clone();
    let mut callers = Vec::new();
    for i in 0..160 {
        for branch in &choices {
            let mut steps = vec![tensor_json::json!({"type":"STRING","value":format!("p{i:03}")})];
            steps.extend(branch["members"].as_array().unwrap().iter().cloned());
            callers.push(tensor_json::json!({"type":"SEQ","members":steps}));
        }
    }
    json["rules"]["source"]["members"] = tensor_json::Value::Array(callers);
    let language = compile_grammar_json(&json.to_string(), None).unwrap();
    for (source, kind) in [(b"p079x!u".as_slice(), "a"), (b"p159x!v".as_slice(), "b")] {
        let tree = parse::parse(&language, source);
        assert!(!tree.root().has_error());
        assert_eq!(tree.root().child(1).unwrap().kind(), kind);
    }
}

fn nested_json(recursive_items: bool) -> String {
    let mut json: tensor_json::Value = tensor_json::from_str(COMBINED).unwrap();
    for branch in 0..2 {
        json["rules"]["source"]["members"][branch]["members"][1] =
            tensor_json::json!({"type":"SYMBOL","name":"_nested"});
    }
    let child = if recursive_items {
        json["rules"]["_item"] = json["rules"]["source"].clone();
        json["rules"]["source"] = tensor_json::json!({"type":"SYMBOL","name":"_item"});
        "_item"
    } else {
        "_nested"
    };
    json["rules"]["_nested"] = tensor_json::json!({"type":"SEQ","members":[
        {"type":"STRING","value":"("},
        {"type":"REPEAT","content":{"type":"CHOICE","members":[
            {"type":"STRING","value":"m"},{"type":"SYMBOL","name":child}
        ]}},
        {"type":"STRING","value":")"}
    ]});
    json.to_string()
}

// CLI 0.25.10 /private/tmp/ta-w3a-balanced. Kills finite-depth truncation,
// choosing before the matching closer, and treating opaque groups as tree nodes.
#[test]
fn recursive_wrapper_summary_matches_the_oracle_without_group_rebuilds() {
    let json = nested_json(false);
    assert!(
        analyzed(&json)
            .iter()
            .any(|s| s.mechanism == Mechanism::BalancedGroups)
    );
    let expected = concat!(
        "TSDUMP/2\n",
        "0\tsource\t0\t8\t0\t0\t0\t8\t-\tn\t-\t-\t-\t-\t8\n",
        "0.0\tb\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.0\tid\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
        "0.1\t(\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
        "0.2\t(\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n",
        "0.3\tm\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
        "0.4\t)\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n",
        "0.5\tm\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n",
        "0.6\t)\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n",
        "0.7\t?\t7\t8\t0\t7\t0\t8\t-\ta\t-\t-\t-\t-\t0\n",
    );
    assert_eq!(dump(&json, b"x((m)m)?"), expected);
    assert_eq!(
        dump(&json, b"x((m)m)!"),
        expected
            .replace("0.0\tb\t", "0.0\ta\t")
            .replace("0.7\t?\t", "0.7\t!\t")
    );
    let source = format!("x{}m{}?", "(".repeat(512), ")".repeat(512));
    let language = compile_grammar_json(&json, None).unwrap();
    let tree = parse::parse(&language, source.as_bytes());
    assert!(!tree.root().has_error());
    assert_eq!(tree.root().child(0).unwrap().kind(), "b");
    assert_eq!(tree.root().child_count(), 1027);
}

// CLI /private/tmp/ta-w3a-recursive: x(x(m)?)? selects b,b, whereas
// x(x(m)!)? selects b,a. Kills re-probing every nested suffix (quadratic),
// memo namespaces local to one invocation, and missing scanner snapshot keys.
#[test]
fn recursive_group_endpoints_are_shared_by_later_inner_decisions() {
    let json = nested_json(true);
    let language = compile_grammar_json(&json, None).unwrap();
    let expected = concat!(
        "TSDUMP/2\n",
        "0\tsource\t0\t9\t0\t0\t0\t9\t-\tn\t-\t-\t-\t-\t9\n",
        "0.0\tb\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.0\tid\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
        "0.1\t(\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
        "0.2\tb\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t1\n",
        "0.2.0\tid\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n",
        "0.3\t(\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
        "0.4\tm\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n",
        "0.5\t)\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n",
        "0.6\t?\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n",
        "0.7\t)\t7\t8\t0\t7\t0\t8\t-\ta\t-\t-\t-\t-\t0\n",
        "0.8\t?\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n",
    );
    assert_eq!(dump2(&parse::parse(&language, b"x(x(m)?)?")), expected);
    assert_eq!(
        dump2(&parse::parse(&language, b"x(x(m)!)?")),
        expected
            .replace("0.2\tb\t", "0.2\ta\t")
            .replace("0.6\t?\t", "0.6\t!\t")
    );
    let decision = first_deferred(&language, true);
    let depth = 384usize;
    let source = format!("{}m{}", "x(".repeat(depth), ")?".repeat(depth));
    let calls = std::cell::Cell::new(0usize);
    let mut probe = probe_token(&language, source.as_bytes(), &calls, true);
    let mut cache = DecisionCache::default();
    let mut first = None;
    for level in 0..depth {
        let outcome = deferred::choose(
            &language.deferred,
            decision,
            &mut cache,
            &mut probe,
            ProbeCursor {
                pos: u32::try_from(2 * (level + 1)).unwrap(),
                snapshot: 0,
            },
        );
        assert!(outcome.is_some());
        assert_eq!(*first.get_or_insert(outcome), outcome);
    }
    assert!(
        calls.get() <= 16 * source.len(),
        "nested summaries must be linear: {} probes",
        calls.get()
    );
    let before = calls.get();
    assert_eq!(
        deferred::choose(
            &language.deferred,
            decision,
            &mut cache,
            &mut probe,
            ProbeCursor {
                pos: 2,
                snapshot: 9
            }
        ),
        first.unwrap()
    );
    assert!(
        calls.get() - before >= depth,
        "a different scanner cursor must not hit old summaries"
    );
}

const CALLERS: &str = r#"{
 "name":"w3a_callers","rules":{
  "source":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"left"},{"type":"SYMBOL","name":"right"}]},
  "left":{"type":"CHOICE","members":[{"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"SYMBOL","name":"left"},{"type":"STRING","value":")"}]},{"type":"SYMBOL","name":"a"}]},
  "right":{"type":"CHOICE","members":[{"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"SYMBOL","name":"right"},{"type":"STRING","value":")"}]},{"type":"SYMBOL","name":"b"}]},
  "a":{"type":"SYMBOL","name":"id"},
  "b":{"type":"PREC_DYNAMIC","value":1,"content":{"type":"SYMBOL","name":"id"}},
  "id":{"type":"PATTERN","value":"x"}},
 "extras":[],"conflicts":[["a","b"],["left","right"]]
}"#;

// CLI /private/tmp/ta-w3a-callers and -caller-context. Kills bounded original
// caller histories and cross-domain dynamic pruning (b must NOT beat a on !).
#[test]
fn recursive_caller_domains_keep_both_contexts_and_dynamic_precedence() {
    let language = compile_grammar_json(CALLERS, None).unwrap();
    let source = format!("{}x{}", "(".repeat(320), ")".repeat(320));
    let tree = parse::parse(&language, source.as_bytes());
    assert!(!tree.root().has_error());
    let mut node = tree.root().child(0).unwrap();
    for _ in 0..320 {
        assert_eq!(node.kind(), "right");
        node = node.child(1).unwrap();
    }
    assert_eq!(node.kind(), "right");
    assert_eq!(node.child(0).unwrap().kind(), "b");
    let mut tagged: tensor_json::Value = tensor_json::from_str(CALLERS).unwrap();
    tagged["rules"]["source"] = tensor_json::json!({"type":"CHOICE","members":[
        {"type":"SEQ","members":[{"type":"SYMBOL","name":"left"},{"type":"STRING","value":"!"}]},
        {"type":"SEQ","members":[{"type":"SYMBOL","name":"right"},{"type":"STRING","value":"?"}]}
    ]});
    let expected = concat!(
        "TSDUMP/2\n",
        "0\tsource\t0\t6\t0\t0\t0\t6\t-\tn\t-\t-\t-\t-\t2\n",
        "0.0\tleft\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t-\t3\n",
        "0.0.0\t(\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
        "0.0.1\tleft\t1\t4\t0\t1\t0\t4\t-\tn\t-\t-\t-\t-\t3\n",
        "0.0.1.0\t(\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
        "0.0.1.1\tleft\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.1.1.0\ta\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.1.1.0.0\tid\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n",
        "0.0.1.2\t)\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
        "0.0.2\t)\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n",
        "0.1\t!\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n",
    );
    assert_eq!(dump(&tagged.to_string(), b"((x))!"), expected);
    assert_eq!(
        dump(&tagged.to_string(), b"((x))?"),
        expected
            .replace("\tleft\t", "\tright\t")
            .replace("0.0.1.1.0\ta\t", "0.0.1.1.0\tb\t")
            .replace("0.1\t!\t", "0.1\t?\t")
    );
}

// CLI /private/tmp/ta-w3a-distinct has two DIFFERENT wrapper variables with
// identical token languages. Kills shared-wrapper-only admission and finite
// candidate stacks; the real driver must supply the exact caller context.
#[test]
fn distinct_nested_covers_use_tree_free_recognizers() {
    let mut json: tensor_json::Value = tensor_json::from_str(&nested_json(false)).unwrap();
    let wrapper = json["rules"]
        .as_object_mut()
        .unwrap()
        .remove("_nested")
        .unwrap()
        .to_string();
    json["rules"]["_left"] = tensor_json::from_str(&wrapper.replace("_nested", "_left")).unwrap();
    json["rules"]["_right"] = tensor_json::from_str(&wrapper.replace("_nested", "_right")).unwrap();
    json["rules"]["source"]["members"][0]["members"][1]["name"] = "_left".into();
    json["rules"]["source"]["members"][1]["members"][1]["name"] = "_right".into();
    let json = json.to_string();
    assert!(
        analyzed(&json)
            .iter()
            .any(|s| s.mechanism == Mechanism::Recognizers)
    );
    let expected = concat!(
        "TSDUMP/2\n",
        "0\tsource\t0\t8\t0\t0\t0\t8\t-\tn\t-\t-\t-\t-\t8\n",
        "0.0\tb\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.0\tid\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
        "0.1\t(\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
        "0.2\t(\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n",
        "0.3\tm\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
        "0.4\t)\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n",
        "0.5\tm\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n",
        "0.6\t)\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n",
        "0.7\t?\t7\t8\t0\t7\t0\t8\t-\ta\t-\t-\t-\t-\t0\n",
    );
    let language = compile_grammar_json(&json, None).unwrap();
    assert_eq!(dump2(&parse::parse(&language, b"x((m)m)?")), expected);
    assert_eq!(
        dump2(&parse::parse(&language, b"x((m)m)!")),
        expected
            .replace("0.0\tb\t", "0.0\ta\t")
            .replace("0.7\t?\t", "0.7\t!\t")
    );
    let source = format!("x{}m{}?", "(".repeat(512), ")".repeat(512));
    let tree = parse::parse(&language, source.as_bytes());
    assert!(!tree.root().has_error());
    assert_eq!(tree.root().child(0).unwrap().kind(), "b");
}

// Fresh A-pin CLI/oracle observations, including the invalid-interior ERROR
// boundary. Kills expression-only/parameter-only covers and valid-only selection.
#[test]
fn javascript_cover_roles_and_invalid_interior_match_the_full_oracle_trees() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../grammars/javascript");
    let grammar = std::fs::read_to_string(root.join("grammar.json")).unwrap();
    let scanner = std::fs::read_to_string(root.join("scanner.json")).unwrap();
    let language = compile_grammar_json(&grammar, Some(&scanner)).unwrap();
    let cases: &[(&[u8], &str)] = &[
        (
            b"(a, b) => a",
            concat!(
                "TSDUMP/2\n",
                "0\tprogram\t0\t11\t0\t0\t0\t11\t-\tn\t-\t-\t-\t-\t1\n",
                "0.0\texpression_statement\t0\t11\t0\t0\t0\t11\t-\tn\t-\t-\t-\t-\t1\n",
                "0.0.0\tarrow_function\t0\t11\t0\t0\t0\t11\t-\tn\t-\t-\t-\t-\t3\n",
                "0.0.0.0\tformal_parameters\t0\t6\t0\t0\t0\t6\tparameters\tn\t-\t-\t-\t-\t5\n",
                "0.0.0.0.0\t(\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.0.1\tidentifier\t1\t2\t0\t1\t0\t2\t-\tn\t-\t-\t-\t-\t0\n",
                "0.0.0.0.2\t,\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.0.3\tidentifier\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n",
                "0.0.0.0.4\t)\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.1\t=>\t7\t9\t0\t7\t0\t9\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.2\tidentifier\t10\t11\t0\t10\t0\t11\tbody\tn\t-\t-\t-\t-\t0\n"
            ),
        ),
        (
            b"(a, b);",
            concat!(
                "TSDUMP/2\n",
                "0\tprogram\t0\t7\t0\t0\t0\t7\t-\tn\t-\t-\t-\t-\t1\n",
                "0.0\texpression_statement\t0\t7\t0\t0\t0\t7\t-\tn\t-\t-\t-\t-\t2\n",
                "0.0.0\tparenthesized_expression\t0\t6\t0\t0\t0\t6\t-\tn\t-\t-\t-\t-\t3\n",
                "0.0.0.0\t(\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.1\tsequence_expression\t1\t5\t0\t1\t0\t5\t-\tn\t-\t-\t-\t-\t3\n",
                "0.0.0.1.0\tidentifier\t1\t2\t0\t1\t0\t2\t-\tn\t-\t-\t-\t-\t0\n",
                "0.0.0.1.1\t,\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.1.2\tidentifier\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n",
                "0.0.0.2\t)\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.1\t;\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n"
            ),
        ),
        (
            b"[a, b] = c;",
            concat!(
                "TSDUMP/2\n",
                "0\tprogram\t0\t11\t0\t0\t0\t11\t-\tn\t-\t-\t-\t-\t1\n",
                "0.0\texpression_statement\t0\t11\t0\t0\t0\t11\t-\tn\t-\t-\t-\t-\t2\n",
                "0.0.0\tassignment_expression\t0\t10\t0\t0\t0\t10\t-\tn\t-\t-\t-\t-\t3\n",
                "0.0.0.0\tarray_pattern\t0\t6\t0\t0\t0\t6\tleft\tn\t-\t-\t-\t-\t5\n",
                "0.0.0.0.0\t[\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.0.1\tidentifier\t1\t2\t0\t1\t0\t2\t-\tn\t-\t-\t-\t-\t0\n",
                "0.0.0.0.2\t,\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.0.3\tidentifier\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n",
                "0.0.0.0.4\t]\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.1\t=\t7\t8\t0\t7\t0\t8\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.2\tidentifier\t9\t10\t0\t9\t0\t10\tright\tn\t-\t-\t-\t-\t0\n",
                "0.0.1\t;\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n"
            ),
        ),
        (
            b"[a, b];",
            concat!(
                "TSDUMP/2\n",
                "0\tprogram\t0\t7\t0\t0\t0\t7\t-\tn\t-\t-\t-\t-\t1\n",
                "0.0\texpression_statement\t0\t7\t0\t0\t0\t7\t-\tn\t-\t-\t-\t-\t2\n",
                "0.0.0\tarray\t0\t6\t0\t0\t0\t6\t-\tn\t-\t-\t-\t-\t5\n",
                "0.0.0.0\t[\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.1\tidentifier\t1\t2\t0\t1\t0\t2\t-\tn\t-\t-\t-\t-\t0\n",
                "0.0.0.2\t,\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.3\tidentifier\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n",
                "0.0.0.4\t]\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.1\t;\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n"
            ),
        ),
        (
            b"(a + b) => c",
            concat!(
                "TSDUMP/2\n",
                "0\tprogram\t0\t12\t0\t0\t0\t12\t-\tn\t-\t-\t-\t+\t2\n",
                "0.0\tERROR\t0\t10\t0\t0\t0\t10\t-\tn\t+\t-\t+\t+\t2\n",
                "0.0.0\tparenthesized_expression\t0\t7\t0\t0\t0\t7\t-\tn\t-\t-\t-\t-\t3\n",
                "0.0.0.0\t(\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.1\tbinary_expression\t1\t6\t0\t1\t0\t6\t-\tn\t-\t-\t-\t-\t3\n",
                "0.0.0.1.0\tidentifier\t1\t2\t0\t1\t0\t2\tleft\tn\t-\t-\t-\t-\t0\n",
                "0.0.0.1.1\t+\t3\t4\t0\t3\t0\t4\toperator\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.1.2\tidentifier\t5\t6\t0\t5\t0\t6\tright\tn\t-\t-\t-\t-\t0\n",
                "0.0.0.2\t)\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.1\t=>\t8\t10\t0\t8\t0\t10\t-\ta\t-\t-\t-\t-\t0\n",
                "0.1\texpression_statement\t11\t12\t0\t11\t0\t12\t-\tn\t-\t-\t-\t-\t1\n",
                "0.1.0\tidentifier\t11\t12\t0\t11\t0\t12\t-\tn\t-\t-\t-\t-\t0\n"
            ),
        ),
    ];
    for &(source, expected) in cases {
        assert_eq!(
            dump2(&parse::parse(&language, source)),
            expected,
            "{}",
            String::from_utf8_lossy(source)
        );
    }
}

#[test]
fn failed_readings_compare_trees_only_at_a_common_parse_state() {
    // Isolate the failed-prefix tie. The full stray-token corpus also tests
    // later global recovery-version pressure and remains a separate oracle gate.
    let language = compile_grammar_json(
        include_str!("../../../grammars/dart/grammar.json"),
        Some(include_str!("../../../grammars/dart/scanner.json")),
    )
    .unwrap();
    let source = b"void main() { final list = [a, b] # extra; }\n";
    assert_eq!(
        dump2(&parse::parse(&language, source)),
        "TSDUMP/2\n\
0\tsource_file\t0\t45\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t1\n\
0.0\tfunction_declaration\t0\t44\t0\t0\t0\t44\t-\tn\t-\t-\t-\t+\t2\n\
0.0.0\tfunction_signature\t0\t11\t0\t0\t0\t11\tsignature\tn\t-\t-\t-\t-\t3\n\
0.0.0.0\ttype\t0\t4\t0\t0\t0\t4\treturn_type\tn\t-\t-\t-\t-\t1\n\
0.0.0.0.0\tvoid_type\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.1\tidentifier\t5\t9\t0\t5\t0\t9\tname\tn\t-\t-\t-\t-\t0\n\
0.0.0.2\tformal_parameter_list\t9\t11\t0\t9\t0\t11\tparameters\tn\t-\t-\t-\t-\t2\n\
0.0.0.2.0\t(\t9\t10\t0\t9\t0\t10\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.2.1\t)\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1\tfunction_body\t12\t44\t0\t12\t0\t44\tbody\tn\t-\t-\t-\t+\t1\n\
0.0.1.0\tblock\t12\t44\t0\t12\t0\t44\t-\tn\t-\t-\t-\t+\t3\n\
0.0.1.0.0\t{\t12\t13\t0\t12\t0\t13\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1.0.1\tlocal_variable_declaration\t14\t42\t0\t14\t0\t42\t-\tn\t-\t-\t-\t+\t2\n\
0.0.1.0.1.0\tinitialized_variable_definition\t14\t41\t0\t14\t0\t41\t-\tn\t-\t-\t-\t+\t5\n\
0.0.1.0.1.0.0\tfinal\t14\t19\t0\t14\t0\t19\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1.0.1.0.1\tidentifier\t20\t24\t0\t20\t0\t24\tname\tn\t-\t-\t-\t-\t0\n\
0.0.1.0.1.0.2\t=\t25\t26\t0\t25\t0\t26\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1.0.1.0.3\tERROR\t27\t33\t0\t27\t0\t33\t-\tn\t+\t-\t+\t+\t1\n\
0.0.1.0.1.0.3.0\tlist_pattern\t27\t33\t0\t27\t0\t33\t-\tn\t-\t-\t-\t-\t5\n\
0.0.1.0.1.0.3.0.0\t[\t27\t28\t0\t27\t0\t28\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1.0.1.0.3.0.1\tconstant_pattern\t28\t29\t0\t28\t0\t29\t-\tn\t-\t-\t-\t-\t1\n\
0.0.1.0.1.0.3.0.1.0\tidentifier\t28\t29\t0\t28\t0\t29\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1.0.1.0.3.0.2\t,\t29\t30\t0\t29\t0\t30\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1.0.1.0.3.0.3\tconstant_pattern\t31\t32\t0\t31\t0\t32\t-\tn\t-\t-\t-\t-\t1\n\
0.0.1.0.1.0.3.0.3.0\tidentifier\t31\t32\t0\t31\t0\t32\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1.0.1.0.3.0.4\t]\t32\t33\t0\t32\t0\t33\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1.0.1.0.4\tsymbol_literal\t34\t41\t0\t34\t0\t41\tvalue\tn\t-\t-\t-\t-\t2\n\
0.0.1.0.1.0.4.0\t#\t34\t35\t0\t34\t0\t35\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1.0.1.0.4.1\tidentifier\t36\t41\t0\t36\t0\t41\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1.0.1.1\t;\t41\t42\t0\t41\t0\t42\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1.0.2\t}\t43\t44\t0\t43\t0\t44\t-\ta\t-\t-\t-\t-\t0\n"
    );
}
#[test]
fn repeated_reduction_keeps_the_bounded_return_set() {
    let language =
        compile_grammar_json(include_str!("../../../grammars/go/grammar.json"), None).unwrap();
    // A committed repeated parameter prefix may reuse covers from a nested
    // decision. Their return links count just as newly reduced links do.
    let prior = "func f(a bool, x int, _, _, _, _, _, _, _, _, _, _, _, _ [0]int) {}\n";
    let parsed = parse::parse(&language, prior.as_bytes());
    assert_eq!(
        dump2(&parsed)
            .lines()
            .filter(|row| row.split('\t').nth(1) == Some("parameter_declaration"))
            .count(),
        6
    );
    for (n, expected) in [(9, 1), (10, 2), (11, 3), (14, 6)] {
        let names = (0..n)
            .map(|i| format!("v{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let input = format!("package p\n// preceding extra\nfunc f({names} int) {{}}\n");
        let tree = parse::parse(&language, input.as_bytes());
        let dump = dump2(&tree);
        let fields: Vec<_> = dump
            .lines()
            .filter_map(|row| {
                let mut columns = row.split('\t');
                columns.next()?;
                (columns.next()? == "parameter_declaration").then(|| {
                    (
                        columns.next().unwrap().parse::<usize>().unwrap(),
                        columns.next().unwrap().parse::<usize>().unwrap(),
                    )
                })
            })
            .map(|(start, end)| &input[start..end])
            .collect();
        assert_eq!(fields.len(), expected, "{input}");
        for (i, field) in fields.iter().take(expected - 1).enumerate() {
            assert_eq!(field, &format!("v{i}"));
        }
        assert!(fields[expected - 1].starts_with(&format!("v{}, ", expected - 1)));
        assert!(fields[expected - 1].ends_with(" int"));
    }
}

// Admission gate, NOT a current coverage claim. It kills an omitted conflict
// cell, a dangling Deferred id, or an arbitrary compile refusal when completed.
#[test]
#[ignore = "covered by single-pass soak::roster_; run via --ignored"]
fn every_vendored_declared_conflict_cell_has_one_total_decision() {
    par::map(
        &[
            "javascript",
            "go",
            "python",
            "c",
            "rust",
            "php",
            "yaml",
            "zig",
            "cpp",
            "typescript",
            "tsx",
        ],
        |language| {
            let (json, _) = lang_cache::load_repo_grammar(language);
            analyzed(&json);
        },
    );
}
