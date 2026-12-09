use super::compile_pair;
use super::resource_bounds::{EXPECTED, GRAMMAR};
use crate::support::{lang_cache, par};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
};
use tensor_engine::{CompileLimits, Language, compile_grammar_json_with_limits, dump::dump2, parse};

#[test]
fn public_node_states_are_not_execution_continuations() {
    let (language, _) =
        compile_grammar_json_with_limits(GRAMMAR, None, CompileLimits::default()).unwrap();
    let loaded = tensor_engine::Language::from_bytes(&language.to_bytes()).unwrap();
    for language in [&language, &loaded] {
        let tree = parse::parse(language, b"a;");
        assert_eq!(
            tree.root().parse_state(),
            0,
            "the document has no caller state"
        );
        assert_eq!(
            tree.root().next_parse_state(),
            0,
            "the document has no continuation"
        );
        let word = tree.root().child(0).unwrap();
        assert_eq!(
            word.parse_state(),
            1,
            "ordinary recognition starts after the reserved error state"
        );
        let control = tensor_engine::control::Invocation::new(u64::MAX);
        let reused =
            parse::parse_with_control(language, b"a;", &[], Some(&tree), &control).unwrap();
        assert_eq!(dump2(&reused), EXPECTED);
    }
}
#[test]
fn public_error_state_preserves_reference_recovery_admission() {
    let pair = lang_cache::cached_repo_pair("json");
    let (compiled, loaded) = (&pair.0, &pair.1);
    // Independent 0.27.1 observation: dropin-repair-20261116/json.reference.states, state 0.
    let expected = [0, 1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 13, 14];
    for language in [compiled, loaded] {
        let symbols: Vec<_> = language
            .public_states
            .symbols(0)
            .expect("reserved error state")
            .collect();
        assert_eq!(
            symbols, expected,
            "state 0 admits the recovery lexer set, not all grammar tokens"
        );
        for symbol in symbols {
            assert_eq!(language.public_states.next_state(0, symbol), 0);
        }
    }
}

#[test]
fn public_states_on_damaged_nodes_match_the_reference() {
    for (name, source, expected) in [
        (
            "json",
            "{\"a\": [1, 2,, {\"b\": }] \"c\": }\n",
            [
                ("object", 0..29, u16::MAX, u16::MAX),
                ("array", 6..22, u16::MAX, u16::MAX),
                (",", 12..13, 14, 0),
                ("document", 0..30, 0, 0),
                ("string", 1..4, 19, 32),
                ("string_content", 16..17, u16::MAX, u16::MAX),
                ("pair", 1..22, u16::MAX, u16::MAX),
            ],
        ),
        (
            "toml",
            "title = \"x\"\n[owner\nname = \nage = ?\n",
            [
                ("document", 0..35, u16::MAX, u16::MAX),
                ("bare_key", 27..30, 0, 0),
                ("=", 31..32, 0, 0),
                ("pair", 0..11, 1, 27),
                ("bare_key", 13..18, 36, 109),
                ("ERROR", 12..35, 0, 0),
                ("ERROR", 33..34, 0, 0),
            ],
        ),
        (
            "lua",
            "local x = = 1\nlocal function f(a, b return a + end\nreturn f(x, 2)\n",
            [
                ("assignment_statement", 6..13, u16::MAX, u16::MAX),
                ("=", 10..11, 68, 0),
                ("local", 14..19, 40, 0),
                ("block", 36..50, u16::MAX, u16::MAX),
                ("variable_declaration", 0..13, 1, 131),
                ("binary_expression", 43..50, 60, 40),
                ("parameters", 30..35, u16::MAX, u16::MAX),
            ],
        ),
    ] {
        let pair = lang_cache::cached_repo_pair(name);
        let (compiled, loaded) = (&pair.0, &pair.1);
        for language in [compiled, loaded] {
            let tree = parse::parse(language, source.as_bytes());
            assert!(tree.root().has_error(), "{name}");
            let mut pending = vec![tree.root()];
            let mut observed = Vec::new();
            while let Some(node) = pending.pop() {
                observed.push(node);
                pending.extend(node.children().rev());
            }
            for (kind, range, entry, exit) in &expected {
                let node = observed
                    .iter()
                    .find(|node| node.kind() == *kind && node.byte_range() == *range)
                    .unwrap_or_else(|| panic!("{name} {kind} {range:?} is absent"));
                assert_eq!(
                    (node.parse_state(), node.next_parse_state()),
                    (u32::from(*entry), u32::from(*exit)),
                    "{name} {kind} {range:?}"
                );
            }
        }
    }
}

#[test]
fn doubled_punctuation_is_borrowed_only_when_both_spellings_are_foreign() {
    use tensor_engine::{lexer::next_token, table::Action};
    // CLI 0.25.10, foreign_compound: after @ the ordinary lookahead is ::.
    // After # the reference keeps : and :: as two valid adjacent tokens.
    const FOREIGN: &str = r##"{
      "$schema":"https://tree-sitter.github.io/tree-sitter/assets/schemas/grammar.schema.json",
      "name":"foreign_compound","word":"word","extras":[{"type":"PATTERN","value":"\\s"}],
      "rules":{
        "document":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"receiver"},
          {"type":"SYMBOL","name":"split"},{"type":"SYMBOL","name":"donor"}]},
        "receiver":{"type":"SEQ","members":[{"type":"STRING","value":"@"},{"type":"SYMBOL","name":"word"}]},
        "split":{"type":"SEQ","members":[{"type":"STRING","value":"#"},{"type":"STRING","value":":"},
          {"type":"STRING","value":"::"},{"type":"SYMBOL","name":"word"}]},
        "donor":{"type":"SEQ","members":[{"type":"STRING","value":"!"},
          {"type":"CHOICE","members":[{"type":"STRING","value":":"},{"type":"STRING","value":"::"}]},
          {"type":"SYMBOL","name":"word"}]},
        "word":{"type":"PATTERN","value":"[a-z]+"}
      }
    }"##;
    for language in &compile_pair(FOREIGN) {
        for (source, kind, end, error) in [
            (b"@::x".as_slice(), "::", 3, true),
            (b"#:::x".as_slice(), ":", 2, false),
            (b"!::x".as_slice(), "::", 3, false),
        ] {
            let start = language.table.start();
            let mode = language.table.modes(start).unwrap().0;
            let opener = next_token(&language.lexer, mode, source, 0).unwrap();
            let [Action::Shift { state, .. }] = language.table.actions(start, opener.symbol) else {
                panic!("the opener must shift");
            };
            let mode = language.table.modes(*state).unwrap().0;
            let punctuation = next_token(&language.lexer, mode, source, 1).unwrap();
            assert_eq!(
                (
                    language.symbol_name(punctuation.symbol),
                    punctuation.start,
                    punctuation.end
                ),
                (kind, 1, end)
            );
            assert_eq!(parse::parse(language, source).root().has_error(), error);
        }
    }

    let rust_pair = lang_cache::cached_repo_pair("rust");
    let (rust, rust_loaded) = (&rust_pair.0, &rust_pair.1);
    for language in [rust, rust_loaded] {
        let tree = parse::parse(language, b"fn f() { let x: a:::::b; }\n");
        let region = tree.root().descendant_for_byte_range(19, 22).unwrap();
        assert_eq!((region.kind(), region.byte_range()), ("ERROR", 19..22));
        let punctuation: Vec<_> = region
            .children()
            .map(|node| (node.kind(), node.byte_range()))
            .collect();
        assert_eq!(punctuation, [("::", 19..21), (":", 21..22)]);
        let clean = parse::parse(language, b"fn f() { let x: a::b; }\n");
        assert!(!clean.root().has_error());
    }
}

#[test]
fn sparse_public_lookahead_orders_terminal_actions_and_nonterminal_gotos() {
    let pair = lang_cache::cached_repo_pair("json");
    let (compiled, loaded) = (&pair.0, &pair.1);
    for language in [compiled, loaded] {
        let graph = &language.public_states;
        let open = graph.next_state(1, 5);
        let closed = graph.next_state(open, 6);
        let symbols = |state| graph.symbols(state).unwrap().collect::<Vec<_>>();
        assert_eq!(
            (open, closed, symbols(open), symbols(closed)),
            (
                5,
                12,
                vec![14, 1, 5, 7, 6, 16, 17, 19, 20, 10, 11, 12, 13],
                vec![14, 0, 1, 2, 3, 5, 6, 7, 10, 11, 12, 13],
            ),
        );
        assert_eq!(graph.next_state(closed, 14), closed);
        assert_eq!(graph.next_state(closed, 0), 0);

        // The string-content helper and its shifts share targets, but the
        // helper is a goto. Its singleton group precedes the two shifts.
        let string = graph.next_state(1, 7);
        let first_content = graph.next_state(string, 8);
        let repeated_content = graph.next_state(first_content, 9);
        assert_eq!((string, first_content, repeated_content), (16, 18, 17));
        assert_eq!(symbols(string), [7, 14, 25, 21, 8, 9]);
        for state in [first_content, repeated_content] {
            assert_eq!(symbols(state), [14, 7, 25, 8, 9]);
        }
    }
}

#[test]
fn sparse_public_lookahead_keeps_token_declaration_order_inside_an_action_group() {
    const PROBE: &str = r##"{
        "$schema": "https://tree-sitter.github.io/tree-sitter/assets/schemas/grammar.schema.json",
        "name": "order_probe", "word": "identifier", "extras": [{"type":"SYMBOL","name":"comment"}],
        "rules": {
            "source_file": {"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"@"},{"type":"CHOICE","members":[
                    {"type":"SEQ","members":[{"type":"CHOICE","members":[
                        {"type":"SYMBOL","name":"identifier"},{"type":"STRING","value":"self"},
                        {"type":"STRING","value":"super"},{"type":"STRING","value":"crate"},
                        {"type":"SYMBOL","name":"metavariable"}]},{"type":"STRING","value":"!"}]},
                    {"type":"SEQ","members":[{"type":"STRING","value":"+"},{"type":"STRING","value":"?"}]}]},
                    {"type":"STRING","value":";"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"~"},{"type":"CHOICE","members":[
                    {"type":"STRING","value":"[0]"},{"type":"STRING","value":"[1]"},
                    {"type":"STRING","value":"[2]"},{"type":"STRING","value":"[3]"},
                    {"type":"STRING","value":"[4]"},{"type":"STRING","value":"[5]"},
                    {"type":"STRING","value":"[6]"},{"type":"STRING","value":"[7]"},
                    {"type":"STRING","value":"[8]"},{"type":"STRING","value":"[9]"},
                    {"type":"STRING","value":"[10]"},{"type":"STRING","value":"[11]"},
                    {"type":"STRING","value":"[12]"},{"type":"STRING","value":"[13]"},
                    {"type":"STRING","value":"[14]"},{"type":"STRING","value":"[15]"},
                    {"type":"STRING","value":"[16]"},{"type":"STRING","value":"[17]"},
                    {"type":"STRING","value":"[18]"},{"type":"STRING","value":"[19]"},
                    {"type":"STRING","value":"[20]"},{"type":"STRING","value":"[21]"},
                    {"type":"STRING","value":"[22]"},{"type":"STRING","value":"[23]"}]}]}]},
            DECLARATIONS,
            "comment": {"type":"TOKEN","content":{"type":"PATTERN","value":"#[^\\n]*"}}
        }
    }"##;
    let identifier = r#""identifier":{"type":"PATTERN","value":"z[a-z_]*"}"#;
    let metavariable = r#""metavariable":{"type":"PATTERN","value":"\\$[a-z_][a-z_0-9]*"}"#;
    for (swap, pattern, expected) in [
        (false, "z[a-z_]*", [36, 7, 3, 4, 5, 1, 35]),
        (true, "z[a-z_]*", [36, 7, 3, 4, 5, 35, 1]),
        (false, "self|z[a-z_]*", [36, 1, 7, 3, 4, 5, 35]),
        (false, "[a-z_][a-z_0-9]*", [36, 7, 35, 3, 4, 5, 1]),
    ] {
        let identifier = identifier.replace("z[a-z_]*", pattern);
        let declarations = if swap {
            format!("{metavariable},{identifier}")
        } else {
            format!("{identifier},{metavariable}")
        };
        let grammar = PROBE.replace("DECLARATIONS", &declarations);
        for language in &compile_pair(&grammar) {
            let graph = &language.public_states;
            let state = graph.next_state(1, 2);
            let target = graph.next_state(state, 3);
            assert_eq!((state, target), (3, 5));
            for symbol in [1, 3, 4, 5, 35] {
                assert_eq!(graph.next_state(state, symbol), target);
            }
            assert_eq!(graph.symbols(state).unwrap().collect::<Vec<_>>(), expected);
        }
    }
}

/// Frozen reference graphs (`corpora/engine-public-states-v1`) must be the
/// product's public graph up to state renumbering: same rows, same targets.
/// The same comparison runs on the compiled graph and on
/// `Language::from_bytes`. Every pin is compared before failing, each
/// reporting its count and first structural divergence.
#[test]
fn public_state_graphs_are_isomorphic_to_the_reference() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let failures: Vec<_> = par::map(&["json", "lua", "toml", "rust"], |&name| {
        compare_public_graph(&root, name)
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

type Edges = Vec<(u16, u16)>;

fn read_public_graph(root: &Path, name: &str) -> Vec<Edges> {
    let read = |leaf: String| fs::read_to_string(root.join("corpora/engine-public-states-v1").join(leaf));
    let mut frozen = read(format!("{name}.states")).unwrap();
    for part in 2.. {
        let Ok(more) = read(format!("{name}.{part}.states")) else { break };
        frozen.push_str(&more);
    }
    let mut lines = frozen.lines();
    let count: usize = lines.next().unwrap().strip_prefix("G\t").unwrap().parse().unwrap();
    let reference: Vec<Edges> = lines.map(|line| {
        line.split('\t').skip(1).map(|edge| {
            let (symbol, next) = edge.split_once(':').unwrap();
            (symbol.parse().unwrap(), next.parse().unwrap())
        }).collect()
    }).collect();
    assert_eq!(reference.len(), count, "{name}: frozen graph is complete");
    reference
}

fn product_edges(language: &Language, state: u16) -> Edges {
    let states = &language.public_states;
    let mut row: Vec<_> = states.symbols(state).unwrap()
        .map(|symbol| (symbol, states.next_state(state, symbol)))
        .collect();
    row.sort_unstable();
    row
}

fn symbol_name(language: &Language, id: u16) -> String {
    language.symbols.get(usize::from(id))
        .map_or_else(|| format!("<{id}>"), |info| info.name.to_string())
}

fn compare_symbols(
    language: &Language,
    state: u16,
    product_state: u16,
    ours: &[(u16, u16)],
    theirs: &[(u16, u16)],
) -> Result<(), String> {
    let symbols = |row: &[(u16, u16)]| row.iter().map(|edge| edge.0).collect::<Vec<_>>();
    let ours_set = symbols(ours);
    let theirs_set = symbols(theirs);
    if ours_set == theirs_set {
        return Ok(());
    }
    let missing = |ours: &[u16], theirs: &[u16]| -> Vec<String> {
        ours.iter().filter(|id| !theirs.contains(id))
            .map(|&id| format!("{id}={}", symbol_name(language, id)))
            .collect()
    };
    let only_ours = missing(&ours_set, &theirs_set);
    let only_theirs = missing(&theirs_set, &ours_set);
    Err(format!(
        "reference state {state} (ours {product_state}) admits {theirs_set:?}, ours {ours_set:?}; \
         ours-only {only_ours:?} theirs-only {only_theirs:?}; ref row {theirs:?} our row {ours:?}"
    ))
}

fn compare_state_mapping(language: &Language, reference: &[Edges]) -> Result<(), String> {
    let mut to = HashMap::from([(0, 0), (1, 1)]);
    let mut from = to.clone();
    let mut pending = VecDeque::from([0u16, 1]);
    while let Some(state) = pending.pop_front() {
        let product_state = to[&state];
        let ours = product_edges(language, product_state);
        let theirs = &reference[usize::from(state)];
        compare_symbols(language, state, product_state, &ours, theirs)?;
        for (&(symbol, mine), &(_, next)) in ours.iter().zip(theirs) {
            let image = *to.entry(next).or_insert_with(|| {
                pending.push_back(next);
                mine
            });
            let preimage = *from.entry(mine).or_insert(next);
            if (image, preimage) != (mine, next) {
                return Err(format!(
                    "reference {state} --{symbol}({})--> {next} (ours {image}), ours {product_state} --> {mine} (reference {preimage})",
                    symbol_name(language, symbol)
                ));
            }
        }
    }
    let count = reference.len();
    if to.len() == count {
        Ok(())
    } else {
        Err(format!("{} of {count} reference states reached", to.len()))
    }
}

fn first_numbered_mismatch(language: &Language, reference: &[Edges]) -> Option<String> {
    reference.iter().enumerate().find_map(|(state, expected)| {
        let state = u16::try_from(state).unwrap();
        let actual = product_edges(language, state);
        (actual != *expected).then(|| format!("state {state}: {actual:?}, expected {expected:?}"))
    })
}

fn compare_public_graph(root: &Path, name: &str) -> Vec<String> {
    let reference = read_public_graph(root, name);
    let pair = lang_cache::cached_repo_pair(name);
    let (compiled, decoded) = (&pair.0, &pair.1);
    if let Some(out) = std::env::var_os("TA_ENGINE_COMPILE_OUT") {
        let out = PathBuf::from(out);
        fs::create_dir_all(&out).expect("public graph artifact directory");
        fs::write(out.join(format!("{name}.tlang")), compiled.to_bytes())
            .expect("retain the packed public graph under test");
    }
    let compiled_graph = compare_state_mapping(compiled, &reference);
    let decoded_graph = compare_state_mapping(decoded, &reference);
    let mut failures = Vec::new();
    if matches!(name, "json" | "toml" | "rust") && compiled_graph.is_ok() && decoded_graph.is_ok() {
        for (phase, language) in [("compiled", compiled), ("decoded", decoded)] {
            if let Some(mismatch) = first_numbered_mismatch(language, &reference) {
                failures.push(format!("{name}: {phase} {mismatch}"));
            }
        }
    }
    let count = reference.len();
    if compiled.public_states.len() != count
        || decoded.public_states.len() != count
        || compiled_graph.is_err()
        || decoded_graph.is_err()
    {
        let surface = |graph: Result<(), String>| graph.err().unwrap_or_else(|| "graph isomorphic".into());
        failures.push(format!(
            "{name}: compiled {} states, decoded {} states, reference {count}; compiled: {}; decoded: {}",
            compiled.public_states.len(),
            decoded.public_states.len(),
            surface(compiled_graph),
            surface(decoded_graph)
        ));
    }
    failures
}
