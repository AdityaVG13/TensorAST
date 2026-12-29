use super::compile_pair;
use crate::support::lang_cache;
use tensor_engine::{Language, dump::dump2, parse};

#[test]
fn public_reductions_preserve_precedence_but_not_redundant_literal_aliases() {
    for (name, check) in [
        ("lua", assert_lua_reductions as fn(&Language)),
        ("rust", assert_rust_reductions),
    ] {
        let pair = lang_cache::cached_repo_pair(name);
        for language in [&pair.0, &pair.1] {
            check(language);
        }
    }
}

fn follow_public_path(language: &Language, name: &str, path: &[u16]) -> u16 {
    path.iter().fold(1, |state, &symbol| {
        let next = language.public_states.next_state(state, symbol);
        assert_ne!(next, 0, "{name}: missing transition {state}/{symbol}");
        next
    })
}

fn assert_lua_reductions(language: &Language) {
    let graph = &language.public_states;
    let follow = |path: &[u16]| follow_public_path(language, "lua", path);
    // lua.states: return then two empty quoted strings. The self aliases
    // for the two quote tokens carry the same start/end fields.
    assert_eq!(follow(&[3, 33, 33]), follow(&[3, 34, 34]));
    assert_eq!(
        follow(&[2, 76]),
        follow(&[135, 76]),
        "equal public child fields"
    );
    assert_eq!(
        follow(&[75]),
        follow(&[135, 75]),
        "completed repeated statement"
    );
    let chunk = graph.symbols(follow(&[3])).unwrap().collect::<Vec<_>>();
    let block = graph.symbols(follow(&[10, 3])).unwrap().collect::<Vec<_>>();
    assert!(chunk.contains(&0) && !chunk.contains(&11));
    assert!(!block.contains(&0) && block.contains(&11));
    let chunk_repeat = graph.symbols(20).unwrap().take(2).collect::<Vec<_>>();
    assert_eq!(chunk_repeat, [65, 67]);
    // The pinned observer distinguishes the completed quote reductions
    // and the nested comment entry from the ordinary chunk entry above.
    for (state, expected) in [
        (208, &[67, 65, 34, 133, 36, 37][..]),
        (210, &[67, 65, 33, 133, 35, 37][..]),
        (264, &[67, 65, 66, 133][..]),
    ] {
        let actual = graph.symbols(state).unwrap().collect::<Vec<_>>();
        assert_eq!(actual, expected, "Lua lookahead state {state}");
    }
}

fn assert_rust_reductions(language: &Language) {
    let graph = &language.public_states;
    let follow = |path: &[u16]| follow_public_path(language, "rust", path);
    // The two pointer callers keep different identifier followers.
    let (bracket, implementation) = (follow(&[74, 15]), follow(&[100, 15]));
    assert_ne!(bracket, implementation);
    let admits = |state, symbol| graph.symbols(state).unwrap().any(|s| s == symbol);
    let (bracket, implementation) =
        (follow(&[74, 15, 92, 1]), follow(&[100, 15, 92, 1]));
    assert!(admits(bracket, 88) && !admits(implementation, 88));
    assert_ne!(follow(&[282, 293]), follow(&[225]));
    // rust.states: generic_function and macro_invocation both complete
    // _expression_except_range, but only the latter has static prec 1.
    assert_ne!(follow(&[4, 225]), follow(&[4, 239]));
    assert_eq!(follow(&[4, 225]), follow(&[4, 247]));
    assert_eq!(
        follow(&[239]),
        follow(&[8, 239]),
        "the same ranked reduction pair after the opening brace"
    );
    // The pinned caller's state before acquiring the parameter colon.
    // Its terminal order distinguishes the `!` shift in this lexical
    // context from the same transition in contexts that admit `!=`.
    let function = follow(&[96]);
    let parameter = follow(&[96, 1, 4, 1]);
    let empty_foreign_item = follow(&[214, 8, 2]);
    let repeated_block_items = follow(&[8, 320, 320]);
    let bounded_lifetime = follow(&[95, 1, 114, 87, 1]);
    let impl_lifetime = follow(&[100, 74, 87, 1]);
    let terminals = graph
        .symbols(parameter)
        .unwrap()
        .filter(|&id| id < 157)
        .collect::<Vec<_>>();
    assert_eq!(
        (
            function,
            parameter,
            empty_foreign_item,
            repeated_block_items,
            terminals
        ),
        (
            3287,
            2050,
            1384,
            12,
            vec![
                133, 139, 55, 8, 11, 53, 77, 80, 120, 4, 84, 81, 82, 5, 14, 83
            ],
        ),
    );
    assert_eq!((bounded_lifetime, impl_lifetime), (1433, 2512));
    // Same-action reductions enumerate scanner tokens before
    // grammar lexical tokens, including after two extra gotos.
    let attribute = graph.symbols(1064).unwrap().take(8).collect::<Vec<_>>();
    assert_eq!(attribute, [133, 139, 314, 318, 148, 151, 4, 6]);
    // The high-precedence `<` can take input that would otherwise
    // reach `<<=` or `<=`, even though those tokens are longer.
    let bracket_rivals = graph
        .symbols(1070)
        .unwrap()
        .skip(20)
        .take(7)
        .collect::<Vec<_>>();
    assert_eq!(bracket_rivals, [68, 70, 73, 74, 76, 79, 80]);
    // Resolution leaves one action. Discarded alternatives do
    // not split its lookahead group ahead of the comment gotos.
    let binary = graph
        .symbols(1741)
        .unwrap()
        .skip(6)
        .take(5)
        .collect::<Vec<_>>();
    assert_eq!(binary, [314, 318, 15, 50, 51]);
    for state in [2399, 2679, 2689, 2782, 2871] {
        let openers = graph.symbols(state).unwrap().take(2).collect::<Vec<_>>();
        assert_eq!(openers, [133, 139], "extra entry order in state {state}");
    }
}

#[test]
fn public_states_distinguish_competing_completions_without_executing_them() {
    // CLI 0.25.10: w{}; takes expr, just as x does. Only the first also
    // completes the lower-ranked direct wrap rule, observable in next_state.
    let grammar = r#"{"name":"completion","rules":{
        "root":{"type":"SEQ","members":[{"type":"CHOICE","members":[{"type":"SYMBOL","name":"wrap"},{"type":"SYMBOL","name":"expr"}]},{"type":"STRING","value":";"}]},
        "wrap":{"type":"PREC","value":-1,"content":{"type":"SEQ","members":[{"type":"STRING","value":"w"},{"type":"CHOICE","members":[{"type":"SYMBOL","name":"node"},{"type":"SYMBOL","name":"expr"}]}]}},
        "expr":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"node"},{"type":"SYMBOL","name":"alt"}]},
        "node":{"type":"SEQ","members":[{"type":"STRING","value":"{"},{"type":"STRING","value":"}"}]},
        "alt":{"type":"STRING","value":"x"}},"extras":[]}"#;
    for language in &compile_pair(grammar) {
        let graph = &language.public_states;
        let next = |state, kind, named| {
            let target = graph.next_state(state, language.id_for_kind(kind, named).unwrap());
            assert_ne!(target, 0);
            target
        };
        let caller = next(1, "w", false);
        assert_eq!(next(1, "node", true), next(caller, "alt", true));
        assert_ne!(next(1, "node", true), next(caller, "node", true));
        assert_eq!(
            parse::parse(language, b"w{};").root().to_sexp(),
            "(root (wrap (expr (node))))"
        );
    }
}

#[test]
fn default_alias_reductions_retain_hidden_field_carriers_only() {
    let grammar = r#"{"name":"alias_fields","rules":{
        "root":{"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"SYMBOL","name":"value"}]},
        "value":{"type":"CHOICE","members":[{"type":"ALIAS","content":{"type":"SYMBOL","name":"ITEM"},"named":true,"value":"renamed"},{"type":"SYMBOL","name":"other"}]},
        "other":{"type":"SEQ","members":[{"type":"STRING","value":"/"},{"type":"SYMBOL","name":"atom"}]},
        "ITEM":{"type":"SEQ","members":[{"type":"STRING","value":":"},CHILD]},
        "atom":{"type":"PATTERN","value":"[0-9]+"}},"extras":[]}"#;
    let plain = r#"{"type":"SYMBOL","name":"atom"}"#;
    let field = format!(r#"{{"type":"FIELD","name":"slot","content":{plain}}}"#);
    for (name, child, shared) in [
        ("item", plain, true),
        ("item", field.as_str(), true),
        ("_item", plain, true),
        ("_item", field.as_str(), false),
    ] {
        let grammar = grammar.replace("ITEM", name).replace("CHILD", child);
        for language in &compile_pair(&grammar) {
            let graph = &language.public_states;
            let caller = graph.next_state(1, language.id_for_kind("a", false).unwrap());
            let next = |kind| graph.next_state(caller, language.id_for_kind(kind, true).unwrap());
            let (renamed, other) = (next("renamed"), next("other"));
            assert!(renamed != 0 && other != 0);
            assert_eq!(renamed == other, shared, "{name} / {child}");
        }
    }
}

#[test]
fn visible_aliases_keep_their_helper_reductions() {
    let grammar = r#"{"name":"unit_alias","rules":{"source":{"type":"ALIAS","content":{"type":"REPEAT1","content":{"type":"SYMBOL","name":"item"}},"named":true,"value":"items"},"item":{"type":"STRING","value":"a"}},"extras":[]}"#;
    for language in &compile_pair(grammar) {
        let item = language.id_for_kind("item", true).unwrap();
        let helper = language
            .productions
            .iter()
            .find(|p| p.rhs.len() == 1 && p.rhs[0] == item)
            .unwrap()
            .lhs;
        let shift = language.public_states.next_state(1, item);
        let reduced = language.public_states.next_state(1, helper);
        assert_ne!(shift, 0);
        assert_ne!(reduced, 0);
        assert_ne!(
            shift, reduced,
            "the reference keeps the helper reduction that builds the visible items wrapper"
        );
        assert_eq!(
            dump2(&parse::parse(language, b"a")),
            concat!(
                "TSDUMP/2\n",
                "0\tsource\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
                "0.0\titems\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
                "0.0.0\titem\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n"
            )
        );
    }
}

#[test]
fn failed_shiftless_reductions_follow_rule_order_not_delimiter_order() {
    // CLI 0.25.10: exchanging the two completed rule definitions exchanges
    // the MISSING delimiter, without changing the source or terminal order.
    let rules = r#""left":{"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"STRING","value":"b"}]}"#;
    let right = rules.replace("left", "right");
    for (first, second, expected) in [
        (rules, right.as_str(), "left_form"),
        (right.as_str(), rules, "right_form"),
    ] {
        let prefix = r#"{"name":"orders","extras":[],"rules":{
            "source":{"type":"SEQ","members":[{"type":"CHOICE","members":[{"type":"SYMBOL","name":"left_form"},{"type":"SYMBOL","name":"right_form"}]},{"type":"STRING","value":"t"}]},
            "left_form":{"type":"SEQ","members":[{"type":"SYMBOL","name":"left"},{"type":"CHOICE","members":[{"type":"STRING","value":"+"},{"type":"STRING","value":"-"},{"type":"STRING","value":"!"},{"type":"STRING","value":"/"}]}]},
            "right_form":{"type":"SEQ","members":[{"type":"SYMBOL","name":"right"},{"type":"STRING","value":":"}]},"#;
        let language =
            lang_cache::compile_grammar_json(&[prefix, first, ",", second, "}}"].concat(), None)
                .unwrap();
        let tree = parse::parse(&language, b"abt");
        let form = tree.root_node().child(0).unwrap();
        assert_eq!(form.kind(), expected);
        let delimiter = form.child(1).unwrap();
        assert!(delimiter.is_missing());
        assert_eq!(
            delimiter.kind(),
            if expected == "left_form" { "+" } else { ":" }
        );
        assert_eq!(delimiter.start_byte(), 2);
    }
}

#[test]
fn insertion_prefix_allowance_excludes_the_observed_head() {
    let selection: tensor_json::Value = tensor_json::from_str(include_str!(
        "../../../../../corpora/engine-recovery-v1/selection.json"
    ))
    .unwrap();
    let frozen: tensor_json::Value = tensor_json::from_str(include_str!(
        "../../../../../corpora/engine-recovery-v1/insertion-head-boundary.json"
    ))
    .unwrap();
    let template = selection["families"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["grammar"]["name"] == "insertion_head_probe")
        .unwrap();
    for case in frozen["cases"].as_array().unwrap() {
        let count = case["layers"].as_u64().unwrap();
        let mut grammar = template["grammar"].clone();
        grammar["name"] = format!("insertion_head_{count}").into();
        grammar["rules"]["group"]["members"][1]["name"] = format!("layer{}", count - 1).into();
        for i in count..10 {
            grammar["rules"]
                .as_object_mut()
                .unwrap()
                .remove(&format!("layer{i}"));
        }
        let expected = case["dump"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        for language in &compile_pair(&grammar.to_string()) {
            assert_eq!(
                dump2(&parse::parse(
                    language,
                    frozen["input"].as_str().unwrap().as_bytes()
                )),
                expected,
                "{count} prefix reductions"
            );
        }
    }
}
