//! A language loaded from its own language file parses exactly like the live
//! compile. Loaded parse tables keep their rows packed (`ParseState::actions` and
//! `gotos` stay empty), so every runtime consumer must use the table accessors.
//! Covers deterministic writes, every pinned corpus file, nested scanner DFAs
//! and the all-external (empty internal DFA) encoding.
#![cfg(feature = "compiler")]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::assert_is_empty
)]

use std::path::Path;
use tensor_engine::{Language, compile_grammar_json, dump::dump2, parse::parse};

use crate::support::{lang_cache, par, wire};
use wire::{accepts_lexer_poison, array, numbers, rejects_poison, section};

const GRAMMAR: &str = r#"{"name":"live_langfile","extras":[{"type":"PATTERN","value":"\\s"}],
 "word":"identifier","rules":{
 "source_file":{"type":"REPEAT","content":{"type":"SEQ","members":[
   {"type":"SYMBOL","name":"_expression"},{"type":"STRING","value":";"}]}},
 "_expression":{"type":"CHOICE","members":[
   {"type":"SYMBOL","name":"identifier"},{"type":"SYMBOL","name":"integer"},
   {"type":"SYMBOL","name":"unary_expression"},{"type":"SYMBOL","name":"binary_expression"},
   {"type":"SYMBOL","name":"assignment"},{"type":"SYMBOL","name":"parenthesized"},
   {"type":"SYMBOL","name":"block"}]},
 "assignment":{"type":"PREC_RIGHT","value":1,"content":{"type":"SEQ","members":[
   {"type":"FIELD","name":"left","content":{"type":"SYMBOL","name":"_expression"}},
   {"type":"STRING","value":"="},
   {"type":"FIELD","name":"right","content":{"type":"SYMBOL","name":"_expression"}}]}},
 "unary_expression":{"type":"PREC","value":3,"content":{"type":"SEQ","members":[
   {"type":"SYMBOL","name":"operator"},{"type":"SYMBOL","name":"_expression"}]}},
 "binary_expression":{"type":"PREC_LEFT","value":2,"content":{"type":"SEQ","members":[
   {"type":"SYMBOL","name":"_expression"},{"type":"SYMBOL","name":"operator"},
   {"type":"SYMBOL","name":"_expression"}]}},
 "operator":{"type":"CHOICE","members":[{"type":"STRING","value":"+"},{"type":"STRING","value":"*"}]},
 "parenthesized":{"type":"SEQ","members":[{"type":"STRING","value":"("},
   {"type":"SYMBOL","name":"_expression"},{"type":"STRING","value":")"}]},
 "block":{"type":"SEQ","members":[{"type":"STRING","value":"{"},
   {"type":"REPEAT","content":{"type":"SEQ","members":[
     {"type":"SYMBOL","name":"_expression"},{"type":"STRING","value":";"}]}},
   {"type":"STRING","value":"}"}]},
 "identifier":{"type":"PATTERN","value":"[a-z]+"},
 "integer":{"type":"PATTERN","value":"[0-9]+"}}}"#;

#[test]
fn loaded_language_file_recovers_exactly_like_the_live_compile() {
    let live = compile_grammar_json(GRAMMAR, None).expect("scratch grammar compiles");
    let bytes = live.to_bytes();
    let loaded = Language::from_owned_bytes(bytes.clone()).expect("own language file loads");
    assert_eq!(
        loaded.to_bytes(),
        bytes,
        "language file round trip is byte-identical"
    );
    assert_eq!(loaded.table.state_count(), live.table.state_count());
    let states = u32::try_from(live.table.state_count()).expect("state count fits u32");
    let symbols = u16::try_from(live.symbols.len()).expect("symbol count fits u16");
    for state in 0..states {
        assert_eq!(
            loaded.table.modes(state),
            live.table.modes(state),
            "state {state} modes mismatch"
        );
        for symbol in 0..symbols {
            assert_eq!(
                loaded.table.actions(state, symbol),
                live.table.actions(state, symbol),
                "state {state} symbol {symbol} actions mismatch"
            );
            assert_eq!(
                loaded.table.goto(state, symbol),
                live.table.goto(state, symbol),
                "state {state} symbol {symbol} goto mismatch"
            );
        }
    }
    let clean = b"z = 1; w = (z + 1) * 2;";
    assert!(!parse(&live, clean).root().has_error());
    assert_eq!(dump2(&parse(&loaded, clean)), dump2(&parse(&live, clean)));
    let damaged = b"z = + ;w = 1;";
    assert!(parse(&live, damaged).root().has_error());
    assert_eq!(
        dump2(&parse(&loaded, damaged)),
        dump2(&parse(&live, damaged))
    );
}

#[test]
fn independent_compilation_is_deterministic_and_preserves_provenance() {
    let grammar = r#"{"name":"langfile_test","rules":{"source":{"type":"FIELD","name":"value","content":{"type":"STRING","value":"x"}}}}"#;
    let first_compile = compile_grammar_json(grammar, None).expect("compile");
    let second_compile = compile_grammar_json(grammar, None).expect("compile independently");
    let bytes = first_compile.to_bytes();
    assert_eq!(bytes, second_compile.to_bytes());
    assert_ne!(first_compile.grammar_digest, [0; 32]);
    assert_eq!(&bytes[32..64], &first_compile.grammar_digest);
    let loaded = Language::from_bytes(&bytes).expect("load");
    assert_eq!(loaded.grammar_digest, first_compile.grammar_digest);
    assert_eq!(bytes, loaded.to_bytes());
    assert_eq!(
        dump2(&parse(&first_compile, b"x")),
        dump2(&parse(&loaded, b"x"))
    );
    assert_eq!(first_compile.metadata(), None);
    assert_eq!(loaded.metadata(), None);

    let versioned = grammar.replacen(
        "\"name\"",
        "\"metadata\":{\"version\":\"1.2.3\"},\"name\"",
        1,
    );
    let direct = compile_grammar_json(&versioned, None).expect("metadata compiles");
    assert_eq!(direct.metadata(), Some([1, 2, 3]));
    let loaded = Language::from_bytes(&direct.to_bytes()).expect("metadata loads");
    assert_eq!(loaded.metadata(), Some([1, 2, 3]));
    assert_eq!(loaded.to_bytes(), direct.to_bytes());
}

#[test]
#[allow(clippy::too_many_lines)]
fn scanner_regex_langfiles_share_packed_validation_and_preserve_guards_and_context() {
    // Mode-less nested DFAs must use the same safe codec, not a second unvalidated
    // dense format. Mutants: reading accepts[] on a packed regex, omitting follow
    // guards/context, allowing DEAD as the external pattern's initial state.
    let grammar = r#"{"name":"langfile_scanner","extras":[],"externals":[{"type":"SYMBOL","name":"word"},{"type":"SYMBOL","name":"continued"}],"rules":{"source":{"type":"CHOICE","members":[{"type":"SEQ","members":[{"type":"SYMBOL","name":"word"},{"type":"STRING","value":"!"}]},{"type":"SYMBOL","name":"continued"}]}}}"#;
    let scanner = r#"{"version":1,"tokens":[{"external":"word","primitive":"pattern","pattern":"[a-z]+","guard":{"followed_by":["!"]},"context":{"position":"line","stack":"push"}},{"external":"continued","primitive":"indented","pattern":"[a-z]+"}]}"#;
    let direct = compile_grammar_json(grammar, Some(scanner)).expect("external regex compile");
    let bytes = direct.to_bytes();
    let loaded = Language::from_bytes(&bytes).expect("mode-less regex DFA language file");
    let embedded = Language::from_static_bytes(Box::leak(bytes.clone().into_boxed_slice()))
        .expect("embedded scanner");
    assert_eq!(bytes, loaded.to_bytes(), "all scanner fields roundtrip");
    for source in [b"abc!".as_slice(), b"abc\n  def".as_slice()] {
        let expected = dump2(&parse(&direct, source));
        assert!(
            !parse(&direct, source).root_node().has_error(),
            "direct scanner fixture"
        );
        for language in [&loaded, &embedded] {
            assert_eq!(expected, dump2(&parse(language, source)));
        }
    }
    let mut valid = [true, false];
    for language in [&direct, &loaded, &embedded] {
        let token = tensor_engine::scan::scan(
            &language.scanner,
            &mut tensor_engine::scan::ScanState::default(),
            &valid,
            b"abc!",
            0,
            tensor_engine::scan::PositionOrigin::default(),
            None,
        )
        .expect("pattern accept");
        assert_eq!((token.start, token.end), (0, 3));
        assert!(
            tensor_engine::scan::scan(
                &language.scanner,
                &mut tensor_engine::scan::ScanState::default(),
                &valid,
                b"abc?",
                0,
                tensor_engine::scan::PositionOrigin::default(),
                None
            )
            .is_none(),
            "follow guard"
        );
        let mut state = tensor_engine::scan::ScanState::default();
        assert!(
            tensor_engine::scan::scan(
                &language.scanner,
                &mut state,
                &valid,
                b"abc!",
                0,
                tensor_engine::scan::PositionOrigin {
                    byte: 0,
                    row: 0,
                    column: 5
                },
                None
            )
            .is_none(),
            "physical line context"
        );
    }
    valid = [false, true];
    for language in [&direct, &loaded, &embedded] {
        let token = tensor_engine::scan::scan(
            &language.scanner,
            &mut tensor_engine::scan::ScanState::default(),
            &valid,
            b"abc\n  def",
            0,
            tensor_engine::scan::PositionOrigin::default(),
            None,
        )
        .expect("indented accept");
        assert_eq!((token.start, token.end), (0, 9));
    }
    // Empty family/quote/tag lists (plus the four empty tag-spelling strings)
    // place this first nested lexer at byte 192 of the scanner section; its
    // root is immediately before its byte-array count.
    let scanner_section = section(&bytes, 5);
    let nested = scanner_section + 192;
    rejects_poison(&bytes, scanner_section + 180, u64::from(u32::MAX), 4);
    rejects_poison(&bytes, nested, 0, 4);
    let mut pos = nested + 272;
    let _ = array(&bytes, &mut pos, 24);
    let (rows, count, width) = numbers(&bytes, &mut pos);
    let _ = numbers(&bytes, &mut pos);
    let _ = numbers(&bytes, &mut pos);
    let _ = numbers(&bytes, &mut pos);
    let (accepts, _, aw) = numbers(&bytes, &mut pos);
    let (pool, pool_count) = array(&bytes, &mut pos, 12);
    // Row ids and accept ids are bounded at the lookup, not at load (a load
    // pass cost scala ~0.25 ms): such a poison loads and reads as DEAD / no
    // accept, so the nested pattern simply stops matching.
    for (offset, value, width) in [
        (rows, count as u64 + 1, width),
        (accepts, pool_count as u64 + 1, aw),
    ] {
        accepts_lexer_poison(&bytes, offset, value, width, &[b"abc!", b"abc\n  def"]);
    }
    rejects_poison(&bytes, pool, direct.symbol_count() as u64, 2);
}

#[test]
fn all_external_dfa_langfile_loads_and_parses_like_direct() {
    // ta-rc81.5: no internal tokens means no DFA states (every start DEAD).
    // The encoder keeps the nonempty-state wire invariant with one dummy
    // rejecting row; supplied empty files still refuse
    // (langfile.rs: empty_packed_dfa_state_count_refuses).
    let grammar = r#"{"name":"external_only","externals":[{"type":"SYMBOL","name":"word"}],"rules":{"source":{"type":"SYMBOL","name":"word"}}}"#;
    let scanner = r#"{"version":1,"tokens":[{"external":"word","primitive":"never"}]}"#;
    let direct = compile_grammar_json(grammar, Some(scanner)).expect("all-external compile");
    let bytes = direct.to_bytes();
    // The wire carries exactly the dummy row, not a materialized DFA.
    let lexer = section(&bytes, 3);
    let mut pos = lexer + 272;
    let _ = array(&bytes, &mut pos, 24);
    let (_, states, _) = numbers(&bytes, &mut pos);
    assert_eq!(states, 1, "one dummy rejecting row");
    let loaded = Language::from_bytes(&bytes).expect("empty-DFA language file loads");
    let owned = Language::from_owned_bytes(bytes.clone()).expect("owned empty-DFA loads");
    assert_eq!(bytes, loaded.to_bytes(), "packed re-encode is lossless");
    let expected = dump2(&parse(&direct, b""));
    assert_eq!(expected, dump2(&parse(&loaded, b"")));
    assert_eq!(expected, dump2(&parse(&owned, b"")));
}

const CONFLICT_GRAMMAR: &str = r#"{"name":"identity_conflict","extras":[],"conflicts":[["a","b"]],"rules":{
 "s":{"type":"CHOICE","members":[
   {"type":"SEQ","members":[{"type":"SYMBOL","name":"a"},{"type":"STRING","value":"x"},{"type":"STRING","value":"1"}]},
   {"type":"SEQ","members":[{"type":"SYMBOL","name":"b"},{"type":"STRING","value":"x"},{"type":"STRING","value":"2"}]}]},
 "a":{"type":"STRING","value":"("},"b":{"type":"STRING","value":"("}}}"#;

const ASSOCIATIVE_GRAMMAR: &str = r#"{"name":"identity_assoc","extras":[],"rules":{
 "e":{"type":"CHOICE","members":[
   {"type":"PREC_LEFT","value":1,"content":{"type":"SEQ","members":[
     {"type":"SYMBOL","name":"e"},{"type":"STRING","value":"-"},{"type":"SYMBOL","name":"e"}]}},
   {"type":"STRING","value":"n"}]}}}"#;

fn wire_owners(compiled: &Language) -> [Language; 3] {
    let bytes = compiled.to_bytes();
    [
        Language::from_bytes(&bytes).expect("borrowed load"),
        Language::from_owned_bytes(bytes.clone()).expect("owned load"),
        Language::from_static_bytes(Box::leak(bytes.into_boxed_slice())).expect("static load"),
    ]
}

#[test]
fn compiled_and_loaded_owners_bind_one_prepared_identity() {
    // Parse rows with a deferred plan, keyword lexing, a nested scanner DFA and
    // the all-external dummy lexer row: every loader binds the compiled identity.
    let cases = [
        (GRAMMAR, None),
        (CONFLICT_GRAMMAR, None),
        (
            r#"{"name":"identity_scanner","extras":[],"externals":[{"type":"SYMBOL","name":"word"}],"rules":{"source":{"type":"SEQ","members":[{"type":"SYMBOL","name":"word"},{"type":"STRING","value":"!"}]}}}"#,
            Some(
                r#"{"version":1,"tokens":[{"external":"word","primitive":"pattern","pattern":"[a-z]+"}]}"#,
            ),
        ),
        (
            r#"{"name":"identity_external_only","externals":[{"type":"SYMBOL","name":"word"}],"rules":{"source":{"type":"SYMBOL","name":"word"}}}"#,
            Some(r#"{"version":1,"tokens":[{"external":"word","primitive":"never"}]}"#),
        ),
    ];
    for (grammar, scanner) in cases {
        let compiled = compile_grammar_json(grammar, scanner).expect("identity case compiles");
        let identity = compiled.prepared_identity();
        for loaded in wire_owners(&compiled) {
            assert_eq!(loaded.prepared_identity(), identity, "{}", compiled.name);
        }
    }
    let conflict = compile_grammar_json(CONFLICT_GRAMMAR, None).expect("conflict compiles");
    assert!(
        !conflict.deferred.is_empty(),
        "the conflict case carries a deferred plan"
    );
}

#[test]
fn a_parse_table_change_moves_the_prepared_identity_on_every_owner() {
    // Same vocabulary, productions and provenance; only the associativity in
    // the parse rows differs, and both owners of each table see it.
    let right = ASSOCIATIVE_GRAMMAR.replace("PREC_LEFT", "PREC_RIGHT");
    let mut owners = [ASSOCIATIVE_GRAMMAR, right.as_str()].map(|grammar| {
        let compiled = compile_grammar_json(grammar, None).expect("associative compiles");
        let [loaded, ..] = wire_owners(&compiled);
        (compiled, loaded)
    });
    for (compiled, loaded) in &mut owners {
        compiled.grammar_digest = [0; 32];
        loaded.grammar_digest = [0; 32];
        assert_eq!(loaded.prepared_identity(), compiled.prepared_identity());
    }
    let [(left, left_loaded), (right, right_loaded)] = &owners;
    assert_eq!(left.symbols, right.symbols);
    assert_eq!(left.productions, right.productions);
    assert_ne!(
        dump2(&parse(left, b"n-n-n")),
        dump2(&parse(right, b"n-n-n")),
        "associativity changes the parse"
    );
    assert_ne!(left.prepared_identity(), right.prepared_identity());
    assert_ne!(
        left_loaded.prepared_identity(),
        right_loaded.prepared_identity()
    );
}

#[test]
fn prepared_identity_distinguishes_explicit_error_alias() {
    let mut compiled = compile_grammar_json(ASSOCIATIVE_GRAMMAR, None).unwrap();
    let [loaded, ..] = wire_owners(&compiled);
    let rule = compiled
        .productions
        .iter_mut()
        .find(|p| p.children.len() == 3)
        .unwrap();
    let mut children = rule.children.to_vec();
    children[1].alias = Some(tensor_engine::language::ERROR);
    rule.children = children.into();
    assert_ne!(dump2(&parse(&compiled, b"n-n")), dump2(&parse(&loaded, b"n-n")));
    assert_ne!(compiled.prepared_identity(), loaded.prepared_identity());
}

fn grammar_dirs(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .expect("grammar directory")
        .map(|entry| entry.expect("grammar entry").path())
        .filter(|path| path.is_dir())
        .collect();
    entries.sort();
    for path in entries {
        if path.join("grammar.json").is_file() {
            let rel = path.strip_prefix(root).expect("under grammars");
            out.push(rel.to_string_lossy().into_owned());
        }
        grammar_dirs(root, &path, out);
    }
}

#[test]
#[ignore = "compiles every repo grammar; run via -- --ignored every_repo_grammar"]
fn every_repo_grammar_binds_one_prepared_identity() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../grammars");
    let mut dirs = Vec::new();
    grammar_dirs(&root, &root, &mut dirs);
    assert!(dirs.len() > 40, "every roster grammar and the mini grammar");
    let mismatched: Vec<String> = par::map(&dirs, |dir| {
        let (grammar, scanner) = lang_cache::load_repo_grammar(dir);
        let compiled = compile_grammar_json(&grammar, scanner.as_deref()).expect(dir);
        let identity = compiled.prepared_identity();
        let loaded = Language::from_owned_bytes(compiled.to_bytes()).expect(dir);
        (loaded.prepared_identity() != identity).then(|| dir.clone())
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(
        mismatched.is_empty(),
        "identity differs after load: {mismatched:?}"
    );
}

#[test]
fn incremental_reuse_crosses_compiled_and_loaded_owners() {
    // An old tree from one owner reuses under the other exactly as under its
    // own owner: both bind one prepared identity.
    use tensor_engine::{parse::parse_with_old_tree_and_trace, tree::InputEdit};
    let grammar = r#"{"name":"identity_reuse","extras":[{"type":"PATTERN","value":"\\s"}],"rules":{
     "document":{"type":"SEQ","members":[{"type":"SYMBOL","name":"item"},
       {"type":"REPEAT","content":{"type":"SEQ","members":[{"type":"STRING","value":","},{"type":"SYMBOL","name":"item"}]}}]},
     "item":{"type":"SYMBOL","name":"word"},
     "word":{"type":"TOKEN","content":{"type":"PATTERN","value":"[a-z]+"}}}}"#;
    let compiled = compile_grammar_json(grammar, None).expect("reuse grammar compiles");
    let [loaded, ..] = wire_owners(&compiled);
    let edit = InputEdit {
        start_byte: 4,
        old_end_byte: 6,
        new_end_byte: 6,
        start_position: (0, 4),
        old_end_position: (0, 6),
        new_end_position: (0, 6),
    };
    let changed = b"aa, cc";
    for (from, to) in [(&compiled, &loaded), (&loaded, &compiled)] {
        let mut old = parse(from, b"aa, bb");
        assert!(!old.root().has_error());
        old.edit(&edit);
        let (own, own_trace) = parse_with_old_tree_and_trace(from, changed, Some(&old));
        let (cross, cross_trace) = parse_with_old_tree_and_trace(to, changed, Some(&old));
        assert!(!own_trace.reused.is_empty(), "same-owner reuse");
        assert_eq!(cross_trace.reused, own_trace.reused, "cross-owner reuse");
        assert_eq!(dump2(&cross), dump2(&own));
        assert_eq!(dump2(&cross), dump2(&parse(to, changed)));
    }
}

#[test]
fn prepared_identity_discriminates_prepared_kind_lookup() {
    use tensor_engine::query::{Query, QueryCursor};

    let compiled = compile_grammar_json(r#"{
        "name":"identity_lookup","extras":[],
        "rules":{
            "source":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"x"},{"type":"SYMBOL","name":"y"}]},
            "x":{"type":"STRING","value":"x"},
            "y":{"type":"STRING","value":"y"}
        }
    }"#, None).unwrap();
    let [canonical, ..] = wire_owners(&compiled);
    let mut variant = compiled.clone();
    let index = |kind: &str| {
        compiled.symbols.iter()
            .position(|symbol| symbol.named && &*symbol.name == kind)
            .unwrap()
    };
    variant.lookup_symbols.swap(index("x"), index("y"));
    let [loaded, ..] = wire_owners(&variant);
    let key = compiled.prepared_identity();
    assert_eq!(key, canonical.prepared_identity());
    let original = Query::new(&compiled, "(x) @picked").unwrap();
    let fresh = Query::new(&loaded, "(x) @picked").unwrap();
    let tree = parse(&loaded, b"x");
    let captures = |query: &Query| QueryCursor::new().captures(query, tree.root(), b"x").len();
    assert_eq!(captures(&original), 1);
    assert_eq!(captures(&fresh), 0);
    let resolved = if key == loaded.prepared_identity() { &original } else { &fresh };
    assert_eq!(
        captures(resolved),
        captures(&fresh),
        "cached query and freshly compiled query disagree on the same loaded tree"
    );
    assert_ne!(key, loaded.prepared_identity());
}

#[test]
fn omitted_public_maps_bind_the_identity_of_their_written_form() {
    let compiled = compile_grammar_json(r#"{"name":"identity_maps","extras":[],"rules":{
        "source":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"x"},{"type":"SYMBOL","name":"y"}]},
        "x":{"type":"STRING","value":"x"},"y":{"type":"STRING","value":"y"}}}"#, None).unwrap();
    let mut omitted = compiled.clone();
    omitted.public_symbols.clear();
    omitted.grammar_visible.clear();
    for id in 0..u16::try_from(compiled.symbols.len()).unwrap() {
        assert_eq!(omitted.public_symbol(id), compiled.public_symbol(id), "alias map is the identity");
        assert_eq!(omitted.grammar_is_visible(id), compiled.grammar_is_visible(id), "visibility is the default");
    }
    let [loaded, ..] = wire_owners(&omitted);
    assert_eq!(loaded.prepared_identity(), omitted.prepared_identity());
}
