//! A language loaded from its own language file parses exactly like the live
//! compile. Loaded parse tables keep their rows packed (`ParseState::actions` and
//! `gotos` stay empty), so every runtime consumer must use the table accessors.
//! Covers deterministic writes, every pinned corpus file, nested scanner DFAs
//! and the all-external (empty internal DFA) encoding.
#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use tensor_engine::{Language, compile_grammar_json, dump::dump2, parse::parse};

use crate::support::wire;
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
