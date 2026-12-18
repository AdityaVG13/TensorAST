use super::replace_section;
use super::fixture::{Block, assemble, literal_langfile, literal_langfile_token, literal_langfile_version, literal_langfile_with};
use super::wire::{array, section, u64_at};
use tensor_engine::Language;
use tensor_engine::dump::dump2;
use tensor_engine::parse::parse;

fn literal_langfile_with_public_order(order: Option<[u8; 2]>) -> Vec<u8> {
    let base = literal_langfile();
    let mut head = base[..72].to_vec();
    head[24] = u8::from(order.is_some());
    let mut sections: Vec<_> = (0..7)
        .map(|i| {
            let begin = section(&base, i);
            let length = u64_at(&base, 80 + i * 16);
            base[begin..begin + length].to_vec()
        })
        .collect();
    let vocab = &mut sections[0];
    vocab.truncate(vocab.len() - 16);
    let mut trailer = Block::default();
    trailer.count(3); // grammar states 0, 1 and 2
    trailer.count(0);
    trailer.count(2);
    for (symbol, successor) in [(1, 2), (2, 1)] {
        trailer.u16(symbol);
        trailer.u16(successor);
    }
    trailer.count(0);
    trailer.count(4); // execution origins
    for origin in [1, 2, 2, u16::MAX] {
        trailer.u16(origin);
    }
    if let Some(order) = order {
        trailer.count(1);
        trailer.u16(1); // state whose lookahead permutes its two sorted cells
        trailer.0.extend(order);
    }
    vocab.extend(trailer.finish());
    assemble(&head, sections)
}

#[test]
fn packed_lookahead_order_is_independent_of_successor_lookup() {
    let natural = Language::from_owned_bytes(literal_langfile_with_public_order(None)).unwrap();
    let bytes = literal_langfile_with_public_order(Some([1, 0]));
    let ordered = Language::from_bytes(&bytes).unwrap();
    let symbols = |language: &Language| {
        language.public_states.symbols(1).unwrap().collect::<Vec<_>>()
    };
    assert_eq!(symbols(&natural), [1, 2]);
    assert_eq!(symbols(&ordered), [2, 1]);
    for symbol in 0..=2 {
        assert_eq!(
            ordered.public_states.next_state(1, symbol),
            natural.public_states.next_state(1, symbol)
        );
    }
    assert_ne!(ordered.prepared_identity(), natural.prepared_identity());
    #[cfg(feature = "compiler")]
    {
        let rewritten = Language::from_owned_bytes(ordered.to_bytes()).unwrap();
        assert_eq!(symbols(&rewritten), [2, 1]);
        assert_eq!(rewritten.prepared_identity(), ordered.prepared_identity());
    }
    for order in [[0, 0], [1, 2], [0, 1]] {
        assert!(Language::from_owned_bytes(literal_langfile_with_public_order(Some(order))).is_err());
    }
}

#[test]
fn runtime_only_fixture_loads_and_owns_its_tables() {
    // Pins current and previous wire forms and all ownership paths, with no compiler.
    // Mutants: borrowed storage, missing gotos/RHS, unmasked default reductions,
    // implicit and explicit action-set forms disagreeing.
    {
        let bytes = literal_langfile();
        let embedded = Box::leak(bytes.clone().into_boxed_slice());
        let languages = vec![
            Language::from_bytes(&bytes).expect("borrowed load"),
            Language::from_owned_bytes(bytes.clone()).expect("owned load"),
            Language::from_static_bytes(embedded).expect("static load"),
            Language::from_owned_bytes(literal_langfile_version(b'x', false, 7))
                .expect("v7 wire format remains readable"),
            Language::from_owned_bytes(literal_langfile_version(b'x', false, 10))
                .expect("v10 wire format remains readable"),
            Language::from_owned_bytes(literal_langfile_with(b'x', true))
                .expect("explicit action-set offsets"),
        ];
        drop(bytes);
        for language in languages {
            assert_eq!(
                dump2(&parse(&language, b"x")),
                concat!(
                    "TSDUMP/2\n",
                    "0\tsource\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
                    "0.0\tx\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n"
                )
            );
            assert!(
                language.table.actions(0, 0).is_empty(),
                "default cannot accept an absent key"
            );
            assert!(
                language.table.actions(1, 1).is_empty(),
                "default cannot reduce an absent key"
            );
            assert_eq!(language.table.goto(0, 2), Some(2));
        }
    }
    // DEAD is a valid start, not a row index. In particular error reporting
    // must reject from it without a panic.
    let mut dead = literal_langfile();
    let mut pos = section(&dead, 3) + 272;
    let (modes, _) = array(&dead, &mut pos, 24);
    for root in 0..4 {
        dead[modes + root * 4..modes + root * 4 + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    }
    let language = Language::from_owned_bytes(dead).expect("valid DEAD roots");
    let tree = parse(&language, b"x");
    assert!(tree.root_node().has_error());
    assert!(tree.root_node().to_sexp().contains("UNEXPECTED 'x'"));
    // Older wire forms (v1 dense tables, v2 shared-lane combs, v3 per-lane
    // combs, older scanner records) are refused by version before any section
    // is read.
    for version in [1_u32, 2, 3] {
        let mut old = literal_langfile();
        old[8..12].copy_from_slice(&version.to_le_bytes());
        for result in [
            Language::from_bytes(&old),
            Language::from_owned_bytes(old.clone()),
        ] {
            assert_eq!(
                result.expect_err("stale wire version").reason,
                "unsupported version",
                "v{version}"
            );
        }
    }
}

#[test]
fn prepared_query_activation_keeps_offsets_captures_and_wire_bytes() {
    use tensor_engine::query::{Query, QueryCursor};

    let source = "(source \"x\" @first)\n(source \"x\" @second)";
    let mut pack = Block(b"TAQUERY\0".to_vec());
    pack.u32(1);
    pack.u32(0);
    pack.0.extend([0; 32]);
    pack.bytes(source.as_bytes());
    for _ in 0..2 {
        pack.count(2);
        pack.0.extend([0, 0]);
        pack.align();
    }
    pack.count(0);
    let pack = pack.finish();
    let mut packs = Block::default();
    packs.count(1);
    packs.bytes(b"sample");
    packs.bytes(&pack);
    let image = replace_section(&literal_langfile(), 6, packs.finish());
    let language = Language::from_bytes(&image).expect("synthetic language with a query pack");
    let identity = language.prepared_identity();
    #[cfg(feature = "compiler")]
    let cold = language.to_bytes();

    let direct = Query::new(&language, source).expect("direct query");
    let activate = |language: &Language| {
        language
            .query_pack("sample")
            .expect("present pack")
            .expect("valid pack")
    };
    let cloned = language.clone();
    let tree = parse(&language, b"x");
    for query in [
        direct,
        activate(&language),
        activate(&language),
        activate(&cloned),
    ] {
        assert_eq!(query.pattern_count(), 2);
        assert_eq!(
            query.start_byte_for_pattern(1),
            source.find('\n').unwrap_or_default() + 1
        );
        assert_eq!(query.end_byte_for_pattern(1), source.len());
        let names: Vec<_> = query
            .capture_names()
            .iter()
            .map(AsRef::as_ref)
            .collect::<Vec<&str>>();
        assert_eq!(names, ["first", "second"]);
        let rows: Vec<_> = QueryCursor::new()
            .matches(&query, tree.root_node(), b"x")
            .into_iter()
            .map(|matched| (matched.pattern_index, matched.captures[0].index))
            .collect();
        assert_eq!(rows, [(0, 0), (1, 1)]);
        #[cfg(feature = "compiler")]
        assert_eq!(query.to_bytes(), pack);
    }
    assert_eq!(cloned, language);
    assert_eq!(language.prepared_identity(), identity);
    #[cfg(feature = "compiler")]
    assert_eq!(language.to_bytes(), cold);
}

#[test]
fn prepared_identity_binds_behavior_not_labels_alone() {
    // Pins the ta-rc81.5 prepared identity: same bytes on any ownership path
    // share one identity, while behavior-affecting data under identical labels
    // does not. Runs with --no-default-features: no compiler, oracle or
    // network is involved, only loaded-table content.
    let bytes = literal_langfile();
    let owned = Language::from_owned_bytes(bytes.clone()).expect("owned load");
    let borrowed = Language::from_bytes(&bytes).expect("borrowed load");
    let first = owned.prepared_identity();
    assert_eq!(
        first,
        borrowed.prepared_identity(),
        "ownership is not behavior"
    );
    assert_eq!(
        first,
        owned.prepared_identity(),
        "identity is deterministic"
    );
    // Identical labels, altered behavior: dynamic precedence feeds conflict
    // resolution, so it must feed the identity too.
    let mut altered = owned.clone();
    altered.productions[0].dynamic_precedence += 1;
    assert_ne!(
        first,
        altered.prepared_identity(),
        "behavior change under identical labels"
    );
    // Labels are bound as well, so a rename never aliases another owner.
    let mut renamed = owned.clone();
    renamed.name = "other".into();
    assert_ne!(first, renamed.prepared_identity(), "rename");
    // Provenance is bound as well: same tables, different source digest.
    let mut redigested = owned.clone();
    redigested.grammar_digest = [7; 32];
    assert_ne!(first, redigested.prepared_identity(), "digest");
}

#[test]
fn switching_languages_keeps_retained_handles_bound() {
    use std::sync::Arc;
    use tensor_engine::parse::Parser;
    // Two prepared grammars differing only in their token byte share every
    // label except the token name. Switching between them on one thread also
    // exercises the recycled thread-local parse scratch: per-call entries are
    // cleared on drop, so recycled capacity cannot answer for another language.
    let owner_x =
        Arc::new(Language::from_owned_bytes(literal_langfile_token(b'x')).expect("first owner"));
    let owner_y =
        Arc::new(Language::from_owned_bytes(literal_langfile_token(b'y')).expect("second owner"));
    assert_eq!(owner_x.symbol_name(1), "x");
    assert_eq!(owner_y.symbol_name(1), "y");
    assert_ne!(
        owner_x.prepared_identity(),
        owner_y.prepared_identity(),
        "switch changes behavior under shared labels"
    );
    let mut parser = Parser::new(&owner_x);
    assert!(std::ptr::eq(parser.language(), Arc::as_ptr(&owner_x)));
    parser
        .set_included_ranges(&[])
        .expect("empty window selects all");
    let tree_x = parser.parse(b"x", None).expect("parse under first grammar");
    assert!(!tree_x.root_node().has_error());
    let expected = dump2(&tree_x);
    // Switch the retained handle; caller configuration survives the switch.
    parser.set_language(&owner_y);
    assert!(std::ptr::eq(parser.language(), Arc::as_ptr(&owner_y)));
    assert!(parser.included_ranges().is_empty());
    let tree_y = parser.parse(b"y", None).expect("parse after switch");
    assert!(!tree_y.root_node().has_error());
    // The retained tree still borrows its original owner, byte-for-byte.
    assert!(std::ptr::eq(tree_x.language(), Arc::as_ptr(&owner_x)));
    assert_eq!(dump2(&tree_x), expected);
    // Each grammar rejects the other's token: neither the switched handle
    // nor recycled scratch answers for the other language.
    assert!(parser
        .parse(b"x", None)
        .expect("reparse")
        .root_node()
        .has_error());
    assert!(Parser::new(&owner_x)
        .parse(b"y", None)
        .expect("cross parse")
        .root_node()
        .has_error());
    // Shared ownership: dropping every caller Arc keeps the parser and its
    // trees usable; dropping the final handle releases the grammar.
    let shared_owner =
        Arc::new(Language::from_owned_bytes(literal_langfile_token(b'x')).expect("shared owner"));
    let weak = Arc::downgrade(&shared_owner);
    let shared = Parser::new_shared(shared_owner);
    assert_eq!(
        dump2(&shared.parse_shared(b"x", None).expect("shared parse")),
        expected
    );
    drop(shared);
    assert!(weak.upgrade().is_none(), "final handle releases");
}

#[test]
fn grouped_predicates_keep_their_boundaries_and_budget() {
    use tensor_engine::query::{Query, QueryCapture, Regex, RegexHorizon};
    use tensor_engine::NodeRef;

    let image = literal_langfile();
    let language = Language::from_bytes(&image).unwrap();
    let tree = parse(&language, b"x");
    let capture = QueryCapture {
        node: tree.root(),
        index: 0,
    };
    for (pattern, cases) in [
        ("(ab)?$", [("a", true), ("éa", true)]),
        ("^(ab)?$", [("", true), ("a", false)]),
        ("(ab)$", [("aab", true), ("a", false)]),
        ("^q_(one(_more)?|two)!$", [("q_one_more!", true), ("q_two_more!", false)]),
        ("^a.[A-Z]$", [("a𝄞Z", true), ("aééZ", false)]),
        ("^[+][^+].*[+]$", [("+aé𝄞+", true), ("+a\n+", false)]),
        (r"^t(a|b)(\(ta\))?$", [("tb(ta)", true), ("ta(ta", false)]),
    ] {
        let source = format!("((source) @s (#match? @s {pattern:?}))");
        let query = Query::new(&language, &source).unwrap();
        for (value, expected) in cases {
            let mut bytes = |_: NodeRef<'_, '_>| Some(value.as_bytes().to_vec());
            let actual =
                query.satisfies_text_predicates(0, std::slice::from_ref(&capture), &mut bytes);
            assert_eq!(actual, expected, "{value:?} against {pattern:?}");
        }
        assert_eq!(RegexHorizon::classify(pattern), RegexHorizon::AsciiExact);
    }
    // Without the compiler each copy of this predicate keeps a 512-state table
    // (`.*` then a 9-byte window), so 129 copies pass the per-program limit
    // but not the shared allowance of 16,777,216 transition cells for one query.
    #[cfg(not(feature = "compiler"))]
    {
        let blowup = r#" (#match? @s ".*a........")"#;
        assert!(Query::new(&language, &format!("((source) @s{})", blowup.repeat(8))).is_ok());
        assert!(Query::new(&language, &format!("((source) @s{})", blowup.repeat(129))).is_err());
    }
    for pattern in ["p(q|r", "p)q(r", "p(?=x)", "p((q)?", "p(q|[z-a])"] {
        assert!(Regex::new(pattern).is_err(), "{pattern}");
    }
    let expanded = format!("^{}$", "(a|b)".repeat(32));
    let deep = format!("{}a{}", "(".repeat(100), ")".repeat(100));
    for pattern in [expanded, deep] {
        assert!(!matches!(
            RegexHorizon::classify(&pattern),
            RegexHorizon::AsciiExact
        ));
        #[cfg(not(feature = "compiler"))]
        assert!(Regex::new(&pattern).is_err());
    }
}

#[test]
fn escapes_the_reference_parses_as_syntax_are_refused() {
    use tensor_engine::query::{Query, QueryCapture, Regex};
    use tensor_engine::NodeRef;

    for pattern in [r"\<p", r"p\>", r"[\<p]", r"[\d-z]", r"[p-\d]", r"[\n-\s]"] {
        assert!(Regex::new(pattern).is_err(), "{pattern}");
    }
    let image = literal_langfile();
    let language = Language::from_bytes(&image).unwrap();
    let tree = parse(&language, b"x");
    let capture = QueryCapture {
        node: tree.root(),
        index: 0,
    };
    for (pattern, cases) in [
        (r"^[\d-]$", [("-", true), ("a", false)]),
        (r"^[a-c-e]$", [("-", true), ("d", false)]),
        (r"^[\--a]$", [("0", true), ("b", false)]),
    ] {
        let source = format!("((source) @s (#match? @s {pattern:?}))");
        let query = Query::new(&language, &source).unwrap();
        for (value, expected) in cases {
            let mut bytes = |_: NodeRef<'_, '_>| Some(value.as_bytes().to_vec());
            let actual =
                query.satisfies_text_predicates(0, std::slice::from_ref(&capture), &mut bytes);
            assert_eq!(actual, expected, "{value:?} against {pattern:?}");
        }
    }
}
