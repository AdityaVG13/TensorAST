use super::compile_pair;
use crate::support::lang_cache;
use tensor_engine::parse;

#[test]
fn completed_extra_observes_end_not_every_possible_host_follower() {
    let lua_pair = lang_cache::cached_repo_pair("lua");
    let (compiled, loaded) = (&lua_pair.0, &lua_pair.1);
    // lua.states: a host can enter a comment, but at the end of its content
    // the public lookahead belongs to the comment frame (state 280), not the host.
    for language in [compiled, loaded] {
        let states = &language.public_states;
        let comment = states.next_state(1, 65);
        let complete = states.next_state(comment, 66);
        assert_ne!(complete, 0);
        assert_eq!(states.symbols(complete).unwrap().collect::<Vec<_>>(), [0]);
        assert_eq!(states.next_state(complete, 0), 0);
    }
}

#[test]
fn transparent_repeat_units_share_their_callers_continuation() {
    let pair = lang_cache::cached_repo_pair("json");
    let (compiled, loaded) = (&pair.0, &pair.1);
    for language in [compiled, loaded] {
        let states = &language.public_states;
        let first_repeat = states.next_state(1, 22);
        let second_repeat = states.next_state(first_repeat, 22);
        assert_ne!(
            second_repeat, 0,
            "a repeat also accepts its complete repeated unit"
        );
        assert_eq!(states.next_state(second_repeat, 22), second_repeat);
        assert_eq!(states.next_state(first_repeat, 16), second_repeat);
        let quote = states.next_state(1, 7);
        let object = states.next_state(1, 1);
        let pair = states.next_state(object, 18);
        let array = states.next_state(1, 5);
        let value = states.next_state(array, 16);
        for (caller, helper, prefix, closer) in [
            (1, 22, 1, 0),
            (quote, 25, 9, 7),
            (pair, 23, 2, 3),
            (value, 24, 2, 6),
        ] {
            let first = states.next_state(caller, helper);
            let complete = states.next_state(first, helper);
            assert_ne!(complete, 0);
            assert_ne!(states.next_state(first, prefix), 0);
            assert_eq!(
                states.next_state(complete, prefix),
                states.next_state(first, prefix),
                "repetition prefix shifts remain observable after a complete fold"
            );
            assert_eq!(
                states.next_state(complete, closer),
                0,
                "parent closers are reductions, not repeat shifts"
            );
        }
        // Frozen 0.27.1 graph: document _value/repeat and string content/repeat share gotos.
        for (caller, child, helper) in [(1, 16, 22), (quote, 8, 25), (quote, 9, 25)] {
            let next = states.next_state(caller, child);
            assert_ne!(next, 0, "a real child shift/goto is required");
            assert_eq!(
                next,
                states.next_state(caller, helper),
                "transparent unit must use its caller's helper goto"
            );
        }
    }
}

#[test]
fn caller_local_public_completions_match_equivalent_callers_without_cross_contamination() {
    type Kind = (&'static str, bool);
    type CallerPrefix = (&'static str, &'static [Kind]);

    // Witness: `scoped` has two productions (`:: id` and `:: super`) with the
    // exact same public reduction. Bare/match callers also accept `typed` on
    // `id` (giving `:: id` a two-item core there while `:: super` stays a
    // one-item completion core). Clean callers (`use`, `pub(in)`) must join
    // the expression completion on BOTH `id` and `super` without absorbing `:`
    // or `in` from `for`/`range`, while `for`/`range` join the pattern
    // completion on both `id` and `super`.
    let witness = r#"{"name":"caller_local","word":"id","extras":[{"type":"PATTERN","value":"\\s"}],"rules":{
        "root":{"type":"CHOICE","members":[
            {"type":"SEQ","members":[{"type":"CHOICE","members":[{"type":"SYMBOL","name":"scoped"},{"type":"SEQ","members":[{"type":"SYMBOL","name":"typed"},{"type":"STRING","value":"<"}]}]},{"type":"CHOICE","members":[{"type":"STRING","value":"||"},{"type":"STRING","value":"|"},{"type":"STRING","value":"as"},{"type":"STRING","value":";"}]}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"match"},{"type":"CHOICE","members":[{"type":"SYMBOL","name":"scoped"},{"type":"SEQ","members":[{"type":"SYMBOL","name":"typed"},{"type":"STRING","value":"<"}]}]},{"type":"CHOICE","members":[{"type":"STRING","value":"|"},{"type":"STRING","value":":"},{"type":"STRING","value":"in"}]}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"use"},{"type":"SYMBOL","name":"scoped"},{"type":"CHOICE","members":[{"type":"STRING","value":";"},{"type":"STRING","value":"as"}]}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"pub"},{"type":"STRING","value":"("},{"type":"STRING","value":"in"},{"type":"SYMBOL","name":"scoped"},{"type":"STRING","value":")"}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"for"},{"type":"SYMBOL","name":"scoped"},{"type":"CHOICE","members":[{"type":"STRING","value":"in"},{"type":"SEQ","members":[{"type":"STRING","value":"|"},{"type":"STRING","value":"|"}]}]}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"range"},{"type":"SYMBOL","name":"scoped"},{"type":"CHOICE","members":[{"type":"STRING","value":":"},{"type":"SEQ","members":[{"type":"STRING","value":"|"},{"type":"STRING","value":"|"}]}]}]}
        ]},
        "scoped":{"type":"SEQ","members":[{"type":"STRING","value":"::"},{"type":"FIELD","name":"name","content":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"id"},{"type":"STRING","value":"super"}]}}]},
        "typed":{"type":"SEQ","members":[{"type":"STRING","value":"::"},{"type":"FIELD","name":"name","content":{"type":"SYMBOL","name":"id"}}]},
        "id":{"type":"PATTERN","value":"[a-z]+"}
    }}"#;
    for language in &compile_pair(witness) {
        let graph = &language.public_states;
        let sym = |kind: &str, named: bool| language.id_for_kind(kind, named).unwrap();
        let follow = |caller: &[Kind], leaf: Kind| {
            caller.iter().copied().chain([("::", false), leaf]).fold(1, |state, (kind, named)| {
                let next = graph.next_state(state, sym(kind, named));
                assert_ne!(next, 0, "missing public edge ({state}, {kind})");
                next
            })
        };
        let admits = |state, kind, named| {
            let target = sym(kind, named);
            graph.symbols(state).unwrap().any(|s| s == target)
        };
        let bare_super = follow(&[], ("super", false));
        let match_super = follow(&[("match", false)], ("super", false));
        let check_callers = |callers: &[CallerPrefix], target, receiver| {
            for &(caller, prefix) in callers {
                for leaf @ (kind, _) in [("id", true), ("super", false)] {
                    assert_eq!(
                        follow(prefix, leaf),
                        target,
                        "{caller} :: {kind} must share {receiver} :: super"
                    );
                }
            }
        };
        assert_ne!(bare_super, match_super);
        check_callers(
            &[("use", &[("use", false)]), ("pub(in", &[("pub", false), ("(", false), ("in", false)])],
            bare_super,
            "bare",
        );
        assert!(!admits(bare_super, ":", false) && !admits(bare_super, "in", false));
        assert!(admits(bare_super, "||", false));
        check_callers(
            &[("for", &[("for", false)]), ("range", &[("range", false)])],
            match_super,
            "match",
        );
        assert!(admits(match_super, ":", false) && admits(match_super, "in", false));
        assert!(!admits(match_super, "||", false));

        for (src, expected) in [
            (&b"use::foo;"[..], "(root (scoped name: (id)))"),
            (&b"pub(in::foo)"[..], "(root (scoped name: (id)))"),
            (&b"for::foo in"[..], "(root (scoped name: (id)))"),
            (&b"range::foo:"[..], "(root (scoped name: (id)))"),
        ] {
            let tree = parse::parse(language, src);
            assert!(!tree.root().has_error(), "{:?}", std::str::from_utf8(src));
            assert_eq!(tree.root().to_sexp(), expected);
        }
    }

    assert_alias_completion_stays_distinct();
    assert_mixed_end_completion_stays_distinct();
    assert_overlapping_literal_completion_stays_distinct();
}

fn assert_alias_completion_stays_distinct() {
    // Opposite control 1: a distinct child alias produces a distinct public
    // reduction, so equivalent-looking branches must stay apart.
    let aliased = r#"{"name":"alias_split","extras":[],"rules":{
        "root":{"type":"CHOICE","members":[
            {"type":"SEQ","members":[{"type":"SYMBOL","name":"scoped"},{"type":"STRING","value":";"}]},
            {"type":"STRING","value":"super"}
        ]},
        "scoped":{"type":"SEQ","members":[{"type":"STRING","value":"::"},{"type":"CHOICE","members":[{"type":"SYMBOL","name":"id"},{"type":"ALIAS","content":{"type":"STRING","value":"super"},"named":true,"value":"renamed"}]}]},
        "id":{"type":"PATTERN","value":"[a-z]+"}
    }}"#;
    let aliased = lang_cache::compile_grammar_json(aliased, None).unwrap();
    let colon = aliased
        .public_states
        .next_state(1, aliased.id_for_kind("::", false).unwrap());
    assert_ne!(
        aliased
            .public_states
            .next_state(colon, aliased.id_for_kind("id", true).unwrap()),
        aliased
            .public_states
            .next_state(colon, aliased.id_for_kind("super", false).unwrap()),
        "aliased child must keep a distinct public completion state"
    );
}

fn assert_mixed_end_completion_stays_distinct() {
    // Opposite control 2: mixed shift/reduce END vs closer stays apart.
    let mixed_end = r#"{"name":"mixed_end","extras":[],"rules":{
        "root":{"type":"CHOICE","members":[
            {"type":"SEQ","members":[{"type":"STRING","value":"ret"},{"type":"CHOICE","members":[{"type":"SYMBOL","name":"id"},{"type":"BLANK"}]}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"{"},{"type":"STRING","value":"ret"},{"type":"CHOICE","members":[{"type":"SYMBOL","name":"id"},{"type":"BLANK"}]},{"type":"STRING","value":"}"}]}
        ]},
        "id":{"type":"PATTERN","value":"[a-z]+"}
    }}"#;
    let mixed_end = lang_cache::compile_grammar_json(mixed_end, None).unwrap();
    let ret = mixed_end.id_for_kind("ret", false).unwrap();
    let lbrace = mixed_end.id_for_kind("{", false).unwrap();
    let rbrace = mixed_end.id_for_kind("}", false).unwrap();
    let top_ret = mixed_end.public_states.next_state(1, ret);
    let block_ret = mixed_end
        .public_states
        .next_state(mixed_end.public_states.next_state(1, lbrace), ret);
    assert_ne!(top_ret, block_ret);
    assert!(
        mixed_end
            .public_states
            .symbols(top_ret)
            .unwrap()
            .any(|s| s == 0)
    );
    assert!(
        !mixed_end
            .public_states
            .symbols(top_ret)
            .unwrap()
            .any(|s| s == rbrace)
    );
    assert!(
        !mixed_end
            .public_states
            .symbols(block_ret)
            .unwrap()
            .any(|s| s == 0)
    );
    assert!(
        mixed_end
            .public_states
            .symbols(block_ret)
            .unwrap()
            .any(|s| s == rbrace)
    );
}

fn assert_overlapping_literal_completion_stays_distinct() {
    // Opposite control 3: a literal overlapping a pattern token (no keyword
    // extraction) stays apart even with a shared punctuation caller.
    let word_kw = r#"{"name":"word_kw","extras":[],"rules":{
        "root":{"type":"CHOICE","members":[
            {"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"SYMBOL","name":"item"},{"type":"STRING","value":";"}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"b"},{"type":"SYMBOL","name":"item"},{"type":"STRING","value":"kw"}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"c"},{"type":"SYMBOL","name":"item"},{"type":"SYMBOL","name":"id"}]}
        ]},
        "item":{"type":"SEQ","members":[{"type":"STRING","value":"::"},{"type":"STRING","value":"x"}]},
        "id":{"type":"PATTERN","value":"[a-z]+"}
    }}"#;
    let word_kw = lang_cache::compile_grammar_json(word_kw, None).unwrap();
    let follow_wk = |k1| {
        let s1 = word_kw
            .public_states
            .next_state(1, word_kw.id_for_kind(k1, false).unwrap());
        let s2 = word_kw
            .public_states
            .next_state(s1, word_kw.id_for_kind("::", false).unwrap());
        word_kw
            .public_states
            .next_state(s2, word_kw.id_for_kind("x", false).unwrap())
    };
    let kw_state = follow_wk("b");
    let id_state = follow_wk("c");
    let kw_sym = word_kw.id_for_kind("kw", false).unwrap();
    let id_sym = word_kw.id_for_kind("id", true).unwrap();
    assert_ne!(kw_state, id_state);
    assert!(
        word_kw
            .public_states
            .symbols(kw_state)
            .unwrap()
            .any(|s| s == kw_sym)
    );
    assert!(
        !word_kw
            .public_states
            .symbols(kw_state)
            .unwrap()
            .any(|s| s == id_sym)
    );
    assert!(
        word_kw
            .public_states
            .symbols(id_state)
            .unwrap()
            .any(|s| s == id_sym)
    );
    assert!(
        !word_kw
            .public_states
            .symbols(id_state)
            .unwrap()
            .any(|s| s == kw_sym)
    );
}
