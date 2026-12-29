//! Frozen Language-API observations; no parser implementation is a dependency.
#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use std::path::{Path, PathBuf};
use tensor_engine::compile::control::Budget;
use tensor_engine::compile::vocabulary_of;
use tensor_engine::grammar::{self, Sym};
use tensor_engine::language::{Language, SymbolRole, ERROR};
use tensor_engine::lexgen::LexBuild;
use tensor_engine::lr::{Automaton, LrAction, LrState, ProdRef};
use tensor_engine::parse::deferred::DeferredTables;
use tensor_engine::scan::ScannerConfig;
use tensor_engine::table::Action;
use tensor_engine::vocab::{self, Vocab};

use crate::support::{lang_cache, par};

#[derive(Debug)]
struct ExpectedVocab {
    symbols: Vec<(String, bool, bool, bool)>,
    fields: Vec<String>,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_text(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path.as_ref())
        .unwrap_or_else(|error| panic!("{}: {error}", path.as_ref().display()))
}

fn unescape(value: &str) -> String {
    let mut result = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        result.push(if c == '\\' {
            match chars.next().expect("complete TSV escape") {
                '\\' => '\\',
                't' => '\t',
                'n' => '\n',
                'r' => '\r',
                other => panic!("unknown TSV escape {other}"),
            }
        } else {
            c
        });
    }
    result
}

fn parse_expected_vocab(tsv: &str) -> ExpectedVocab {
    let mut lines = tsv.lines();
    assert_eq!(lines.next(), Some("TA-VOCAB/1"));
    let count: Vec<_> = lines.next().expect("counts").split('\t').collect();
    assert_eq!(count[0], "C");
    let mut result = ExpectedVocab {
        symbols: Vec::new(),
        fields: vec![String::new()],
    };
    let mut error_seen = false;
    for line in lines.filter(|line| !line.is_empty()) {
        let cells: Vec<_> = line.split('\t').collect();
        match cells[0] {
            "S" => {
                assert_eq!(cells.len(), 6);
                assert_eq!(cells[1].parse::<usize>().unwrap(), result.symbols.len());
                result.symbols.push((
                    unescape(cells[2]),
                    cells[3] == "1",
                    cells[4] == "1",
                    cells[5] == "1",
                ));
            }
            "F" => {
                assert_eq!(cells.len(), 3);
                assert_eq!(cells[1].parse::<usize>().unwrap(), result.fields.len());
                result.fields.push(unescape(cells[2]));
            }
            "E" => {
                assert_eq!(cells, ["E", "65535", "ERROR", "1", "1", "0"]);
                error_seen = true;
            }
            other => panic!("unknown oracle row {other}"),
        }
    }
    assert!(error_seen);
    assert_eq!(result.symbols.len(), count[1].parse::<usize>().unwrap());
    assert_eq!(result.fields.len() - 1, count[2].parse::<usize>().unwrap());
    result
}

fn assert_vocab_matches(vocab: &Vocab, expected: &ExpectedVocab, label: &str) {
    let observed: Vec<_> = vocab
        .symbols
        .iter()
        .map(|s| (s.name.to_string(), s.named, s.visible, s.supertype))
        .collect();
    assert_eq!(observed, expected.symbols, "{label}: all ids/names/flags");
    let fields: Vec<_> = vocab.fields.iter().map(ToString::to_string).collect();
    assert_eq!(fields, expected.fields, "{label}: all field ids/names");
}

fn check_lookups(language: &Language, expected: &ExpectedVocab) {
    assert_eq!(language.symbol_count(), expected.symbols.len());
    assert_eq!(language.field_count(), expected.fields.len() - 1);
    for (i, (name, named, visible, supertype)) in expected.symbols.iter().enumerate() {
        let id = u16::try_from(i).unwrap();
        assert_eq!(language.symbol_name(id), name);
        assert_eq!(language.is_named(id), *named);
        assert_eq!(language.is_visible(id), *visible);
        assert_eq!(language.is_supertype(id), *supertype);
    }
    assert_eq!(language.symbol_name(ERROR), "ERROR");
    assert!(language.is_named(ERROR) && language.is_visible(ERROR));
    assert!(!language.is_supertype(ERROR));
    assert_eq!(language.id_for_kind("ERROR", true), Some(ERROR));
    assert_eq!(language.id_for_kind("ERROR", false), None);
    assert_eq!(language.field_name(0), None);
    for (i, field) in expected.fields.iter().enumerate().skip(1) {
        let id = u16::try_from(i).unwrap();
        assert_eq!(language.field_name(id), Some(field.as_str()));
        assert_eq!(language.field_id(field), Some(id));
    }
    assert_eq!(language.symbol_name(ERROR - 1), "");
    assert!(!language.is_named(ERROR - 1) && !language.is_visible(ERROR - 1));
    assert_eq!(language.field_id("\0not-a-field"), None);
}
fn check_public_kind_lookup(language: &Language, reference: &str) {
    for line in reference.lines().skip(1) {
        let fields = line.split('\t').collect::<Vec<_>>();
        let (name, anonymous, named) = match fields.as_slice() {
            [_, name, anonymous, named] => (
                tensor_json::from_str(name)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned(),
                *anonymous,
                *named,
            ),
            ["ERROR", anonymous, named] => ("ERROR".to_owned(), *anonymous, *named),
            _ => panic!("invalid frozen kind lookup row: {line}"),
        };
        for (named, expected) in [(false, anonymous), (true, named)] {
            assert_eq!(
                language.id_for_kind(&name, named).unwrap_or(0),
                expected.parse::<u16>().unwrap(),
                "public kind lookup {name:?}, named={named}"
            );
        }
    }
}

#[test]
fn recursive_repeat_identity_and_conflict_reachability_match_the_oracle() {
    for name in [
        "inlined-self-repeat",
        "unreachable-conflict",
        "nested-field-default",
        "unused-token-order",
        "word-token-order",
    ] {
        let base = root().join("corpora/engine-vocab-v1/probes");
        let source = read_text(base.join(format!("{name}.grammar.json")));
        let snapshot = parse_expected_vocab(&read_text(base.join(format!("{name}.tsv"))));
        let vocab = vocabulary_of(&source).unwrap();
        assert_vocab_matches(&vocab, &snapshot, name);
    }
}

#[test]
#[ignore = "full 38+ grammar vocabulary sweep; run via --ignored"]
fn full_pinned_vocabularies_remain_observable_before_later_stages() {
    // Vocabulary fixtures are their own frozen inventory: corpus rows can add
    // languages or malformed strata without inventing new symbol expectations.
    fn collect_tables(directory: &std::path::Path, paths: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(directory).expect("vocabulary fixtures") {
            let path = entry.expect("fixture entry").path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name != "probes") {
                    collect_tables(&path, paths);
                }
            } else if path.extension().is_some_and(|extension| extension == "tsv") {
                paths.push(path);
            }
        }
    }
    let root = root();
    let directory = root.join("corpora/engine-vocab-v1");
    let mut snapshots = Vec::new();
    collect_tables(&directory, &mut snapshots);
    snapshots.sort();
    assert!(
        snapshots.len() >= 38,
        "all shipped grammar symbol tables remain required"
    );
    let results = par::map(&snapshots, |path| {
        let mut relative = path
            .strip_prefix(&directory)
            .expect("fixture directory")
            .to_path_buf();
        relative.set_extension("");
        let name = relative.to_str().expect("grammar name");
        let result = std::panic::catch_unwind(|| {
            let grammar_dir = root.join("grammars").join(&relative);
            let source = read_text(grammar_dir.join("grammar.json"));
            let snapshot = parse_expected_vocab(&read_text(path));
            let vocab = vocabulary_of(&source).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_vocab_matches(&vocab, &snapshot, name);
            let scanner_path = grammar_dir.join("scanner.json");
            let scanner = scanner_path.exists().then(|| read_text(&scanner_path));
            match lang_cache::compile_grammar_json(&source, scanner.as_deref()) {
                Ok(language) => {
                    assert_eq!(
                        language.symbols, vocab.symbols,
                        "{name}: assembly changed vocabulary"
                    );
                    assert_eq!(language.fields, vocab.fields);
                    check_lookups(&language, &snapshot);
                    check_public_kind_lookup(
                        &language,
                        &read_text(path.with_extension("lookups")),
                    );
                    if name == "rust" {
                        // Reference `supertypes()` row (0.27.1, rust 0.24.2): name order.
                        assert_eq!(language.supertypes, [238, 308, 309, 294, 216]);
                    }
                }
                Err(error) => {
                    assert!(
                        !["load", "prepare", "vocab"].contains(&error.stage),
                        "{name}: {error}"
                    );
                    eprintln!("{name}: vocabulary compared fully; later stage refused: {error}");
                }
            }
        });
        (name.to_owned(), result.is_ok())
    });
    let mut failures = Vec::new();
    for (name, passed) in results {
        eprintln!(
            "VOCAB-RESULT {name} {}",
            if passed { "PASS" } else { "FAIL" }
        );
        if !passed {
            failures.push(name);
        }
    }
    assert!(
        failures.is_empty(),
        "public vocabulary mismatches: {}",
        failures.join(", ")
    );
}

#[test]
fn scratch_aliases_supertypes_and_shared_lexical_rules() {
    // Kills treating every alias as a new id, conflating anonymous/named names,
    // promoting every duplicate lexical rule, retaining unreachable rules,
    // failing to share repeat helpers, hiding supertypes from named lookup,
    // letting unused duplicate owners block token promotion, inner-alias/field
    // wins, or allocating fields from BLANK/unreachable productions.
    let directory = root().join("corpora/engine-vocab-v1/probes");
    for name in [
        "aliases",
        "supertype",
        "aliased-supertype",
        "shared-lexical",
        "repeats",
        "unused-duplicate",
        "nested-fields",
    ] {
        let vocab =
            vocabulary_of(&read_text(directory.join(format!("{name}.grammar.json")))).unwrap();
        let snapshot = parse_expected_vocab(&read_text(directory.join(format!("{name}.tsv"))));
        assert_vocab_matches(&vocab, &snapshot, name);
        if name == "shared-lexical" {
            let roles: Vec<_> = vocab.symbols.iter().map(|s| s.role).collect();
            assert_eq!(
                roles,
                [
                    SymbolRole::End,
                    SymbolRole::Terminal,
                    SymbolRole::External,
                    SymbolRole::NonTerminal,
                    SymbolRole::NonTerminal,
                    SymbolRole::NonTerminal,
                    SymbolRole::NonTerminal
                ]
            );
        }
        let language = Language {
            symbols: vocab.symbols,
            fields: vocab.fields,
            ..Language::default()
        };
        check_lookups(&language, &snapshot);
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn assembly_maps_productions_modes_sorted_keys_and_external_sets() {
    // Kills reducing by public child count instead of raw production-step count,
    // losing dynamic precedence/aliases/fields, forgetting public-id remapping,
    // replacing state lex modes with one mode, and failing external-set dedup.
    let source = r#"{"name":"assembly_probe","extras":[],
      "externals":[{"type":"SYMBOL","name":"_ext"},{"type":"SYMBOL","name":"_unused"}],
      "rules":{
        "root":{"type":"PREC_DYNAMIC","value":7,"content":{"type":"SEQ","members":[
          {"type":"FIELD","name":"zeta","content":{"type":"ALIAS","value":"renamed","named":true,"content":{"type":"SYMBOL","name":"_item"}}},
          {"type":"FIELD","name":"alpha","content":{"type":"STRING","value":";"}},
          {"type":"SYMBOL","name":"_ext"}]}},
        "_item":{"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"STRING","value":"b"}]}
      }}"#;
    let input = grammar::load::from_json(source, &Budget::default()).unwrap();
    let prepared = grammar::prepare::prepare(&input, &Budget::default()).unwrap();
    let vocab = vocab::number(&prepared, &Budget::default()).unwrap();
    let semi = Sym::terminal(
        u16::try_from(
            prepared
                .tokens
                .iter()
                .position(|t| &*t.name == ";")
                .unwrap(),
        )
        .unwrap(),
    );
    let semi_id = vocab.id(semi).unwrap();
    let ext_id = vocab.id(Sym::external(0)).unwrap();
    let root_id = vocab.id(Sym::non_terminal(0)).unwrap();
    let alias_id = vocab.alias_ids[&("renamed".into(), true)];
    let item_id = vocab
        .id(prepared.variables[0].productions[0].steps[0].symbol)
        .unwrap();
    let automaton = Automaton {
        productions: vec![ProdRef {
            variable: 0,
            index: 0,
        }],
        states: vec![
            LrState {
                actions: vec![
                    (
                        Sym::external(0),
                        vec![LrAction::Shift {
                            state: 1,
                            extra: false,
                        }],
                    ),
                    (
                        semi,
                        vec![LrAction::Shift {
                            state: 1,
                            extra: true,
                        }],
                    ),
                ],
                gotos: vec![(Sym::non_terminal(0), 2)],
                reserved: vec![],
                repetition_shifts: Vec::new(),
                suppressed_reductions: Vec::new(),
                suppressed_shifts: Vec::new(),
            },
            LrState {
                actions: vec![(Sym::END, vec![LrAction::Reduce { production: 0 }])],
                gotos: vec![],
                reserved: vec![],
                repetition_shifts: Vec::new(),
                suppressed_reductions: Vec::new(),
                suppressed_shifts: Vec::new(),
            },
            LrState {
                actions: vec![
                    (Sym::external(0), vec![LrAction::Accept]),
                    (Sym::END, vec![LrAction::Accept]),
                ],
                gotos: vec![],
                reserved: vec![],
                repetition_shifts: Vec::new(),
                suppressed_reductions: Vec::new(),
                suppressed_shifts: Vec::new(),
            },
        ],
        ..Automaton::default()
    };
    let lex = LexBuild {
        state_modes: vec![9, 4, 7],
        ..LexBuild::default()
    };
    let language = tensor_engine::compile::assemble(
        &prepared,
        vocab,
        &automaton,
        lex,
        ScannerConfig::default(),
        DeferredTables::default(),
        [0; 32],
        &Budget::default(),
    )
    .unwrap();
    let production = &language.productions[0];
    assert_eq!(
        (
            production.lhs,
            production.dynamic_precedence,
            production.children.len()
        ),
        (root_id, 7, 3)
    );
    assert_eq!(production.children[0].alias, Some(alias_id));
    assert_eq!(&*production.rhs, &[item_id, semi_id, ext_id]);
    assert_eq!(
        production
            .children
            .iter()
            .map(|c| c.field)
            .collect::<Vec<_>>(),
        [2, 1, 0]
    );
    assert_eq!(
        language.table.actions(1, 0),
        [Action::Reduce {
            production: 0,
            child_count: 3
        }]
    );
    assert_eq!(
        language.table.actions(0, semi_id),
        [Action::Shift {
            state: 1,
            extra: true
        }]
    );
    assert_eq!(
        language.table.actions(0, ext_id),
        [Action::Shift {
            state: 1,
            extra: false
        }]
    );
    assert_eq!(language.table.goto(0, root_id), Some(2));
    let symbols: Vec<_> = language.table.action_cells(0).map(|cell| cell.0).collect();
    assert!(symbols.windows(2).all(|w| w[0] < w[1]));
    let state_modes: Vec<_> = (0..u32::try_from(language.table.state_count()).unwrap())
        .map(|state| language.table.modes(state).unwrap())
        .collect();
    assert_eq!(
        state_modes.iter().map(|m| m.0).collect::<Vec<_>>(),
        [9, 4, 7]
    );
    let modes: Vec<_> = state_modes.iter().map(|m| m.1).collect();
    assert_eq!(modes[0], modes[2]);
    assert_ne!(modes[0], modes[1]);
    assert_eq!(
        language.table.valid_externals(modes[0]).unwrap(),
        [true, false]
    );
    assert_eq!(
        language.table.valid_externals(modes[1]).unwrap(),
        [false, false]
    );
    assert!(language.table.valid_externals(2).is_none());
    assert_eq!(language.table.state_count(), 3);
}

#[test]
fn canonical_kind_ids_prefer_external_slots_and_retain_original_visibility() {
    // CLI w3d-public symbols + tree-api: anon pattern id1, externals5/6,
    // hiddenNT8, namedNT9, hiddenNT10 all have kind_id5 but keep grammar ids.
    // Mutants: first public-id match =>1; last external =>6; post-alias
    // visibility => falsely treats hidden/anonymous helper symbols as visible.
    let alias = |content| {
        tensor_json::json!({
            "type":"ALIAS", "content":content, "value":"box", "named":true
        })
    };
    let sym = |name| tensor_json::json!({"type":"SYMBOL", "name":name});
    let lit = |value| tensor_json::json!({"type":"STRING", "value":value});
    let twice = |value| tensor_json::json!({"type":"SEQ", "members":[lit(value),lit(value)]});
    let source = tensor_json::json!({
        "name":"public_probe", "extras":[], "externals":[sym("_external"),sym("_external2")],
        "rules":{
            "root":{"type":"SEQ", "members":[alias(tensor_json::json!({"type":"PATTERN", "value":"a"})),
                alias(sym("_external")),alias(sym("_external2")),alias(sym("_hidden")),
                alias(sym("named")),alias(sym("_other"))]},
            "_hidden":twice("b"), "named":twice("c"), "_other":twice("d")
        }
    });
    let loaded = grammar::load::from_json(&source.to_string(), &Budget::default())
        .expect("load oracle alias grammar");
    let prepared = grammar::prepare::prepare(&loaded, &Budget::default())
        .expect("prepare oracle alias grammar");
    let vocab = vocab::number(&prepared, &Budget::default()).expect("number oracle symbols");
    let automaton = tensor_engine::lr::build(
        &prepared,
        &Budget::default(),
        tensor_engine::lr::MergeLaw::Lookahead,
    )
    .expect("sequence automaton");
    let lex = tensor_engine::lexgen::build_with_budget(
        &prepared,
        &automaton,
        &vocab,
        &Budget::default(),
    )
    .expect("internal DFA");
    let language = tensor_engine::compile::assemble(
        &prepared,
        vocab,
        &automaton,
        lex,
        ScannerConfig::default(),
        DeferredTables::default(),
        [0; 32],
        &Budget::default(),
    )
    .expect("assemble static metadata");
    for id in [1, 5, 6, 8, 9, 10] {
        assert_eq!(language.public_symbol(id), 5, "grammar symbol {id}");
        let tree = tensor_engine::tree::Tree::from_parts(
            &language,
            vec![tensor_engine::tree::Node {
                symbol: id,
                ..Default::default()
            }],
            vec![],
            0,
            b"",
        );
        assert_eq!(tree.root().kind_id(), 5, "aliased node {id}");
    }
    for id in [1, 5, 6, 8, 10] {
        assert!(
            !language.grammar_is_visible(id),
            "pre-alias grammar symbol {id}"
        );
    }
    assert!(language.grammar_is_visible(9));
    assert!(language.grammar_is_visible(2)); // anonymous literal b, unlike inline PATTERN a
}

#[test]
fn lua_canonical_alias_ids_match_the_oracle_not_grammar_ids() {
    // Pinned Lua --tree-api: comment grammar66=>kind68, assignment103=>78,
    // variable-list104=>79. Mutant: identity map or ordinary-id-first =>66.
    let (source, scanner) = lang_cache::load_repo_grammar("lua");
    let language =
        lang_cache::compile_grammar_json(&source, scanner.as_deref()).expect("Lua metadata");
    for (grammar, public) in [(66, 68), (103, 78), (104, 79), (92, 79)] {
        assert_eq!(language.public_symbol(grammar), public);
        assert!(!language.grammar_is_visible(grammar));
    }
    assert!(language.grammar_is_visible(78));
    // The independently frozen navigation transcript keeps this visible rule's
    // own identity, unlike the hidden rule aliased to the same public spelling.
    assert_eq!(language.public_symbol(122), 122);
}
