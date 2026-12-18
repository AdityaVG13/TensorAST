use super::languages;
use tensor_engine::parse::parse;
use tensor_engine::query::{Query, QueryCapture, QueryCursor, Regex, RegexHorizon};
use tensor_engine::{parse::Parser, Language, NodeRef};

#[test]
#[cfg_attr(not(feature = "compiler"), ignore = "requires TA_ENGINE_QUERY_FILES")]
fn predicates_read_canonical_text_but_publish_original_utf16_spans() {
    let language = &languages()["json"];
    assert_class_intersection(language);
    assert_source_regex_search(language);
    assert_predicates_on_original_coordinates(language);
    assert_capture_pair_any_predicates(language);
    assert_match_skips_invalid_utf8(language);
}

/// `any-eq?` and `any-not-eq?` with two captures filter matches the way the
/// pinned reference does: they pass on the first zipped pair that satisfies
/// the comparison, and otherwise only when both capture lists end together.
/// Expected rows are `(pattern, start, end)` of each match's outer capture,
/// observed with the reference CLI on the same source and query.
type Row = (usize, u32, u32);
type Case<'a> = (&'a [u8], &'a str, &'a [&'a str], &'a [Row]);

fn assert_capture_pair_any_predicates(language: &Language) {
    let cases: [Case<'_>; 2] = [
        (
            br#"[[],[1],["1"],[1,"1"],[2,"1"]]"#,
            r#"(array (number)* @a (string (string_content) @b)* ) @control
(array (number)* @a (string (string_content) @b)* (#eq? @a @b)) @eq
(array (number)* @a (string (string_content) @b)* (#not-eq? @a @b)) @neq
(array (number)* @a (string (string_content) @b)* (#any-eq? @a @b)) @ae
(array (number)* @a (string (string_content) @b)* (#any-not-eq? @a @b)) @an
(array (number)* @a (#any-eq? @a "9")) @s
(array (number)* @a (#any-not-eq? @a "1")) @ns"#,
            &["control", "eq", "neq", "ae", "an", "s", "ns"],
            &[(0, 0, 30), (0, 1, 3), (0, 4, 7), (0, 8, 13), (0, 14, 21), (0, 22, 29), (1, 0, 30), (1, 1, 3), (1, 14, 21), (2, 0, 30), (2, 1, 3), (2, 22, 29), (3, 0, 30), (3, 1, 3), (3, 14, 21), (3, 22, 29), (4, 0, 30), (4, 1, 3), (4, 14, 21), (4, 22, 29), (5, 0, 30), (5, 1, 3), (5, 4, 7), (5, 8, 13), (5, 14, 21), (5, 22, 29), (6, 0, 30), (6, 1, 3), (6, 4, 7), (6, 8, 13), (6, 14, 21), (6, 22, 29)],
        ),
        (
            br#"[[1,2,"1"],[2,1,"1"],[1,2,3,"2","1"],[1,2,3,"1","2"],[1,2,3,"2","2"],[1,2,3,"1","3"]]"#,
            r"(array (number) @a (number) @a (string (string_content) @b)) @c
(array (number) @a (number) @a (string (string_content) @b) (#any-eq? @a @b)) @l
(array (number) @a (number) @a (string (string_content) @b) (#any-not-eq? @a @b)) @ln
(array (number) @a (number) @a (string (string_content) @b) (#any-eq? @b @a)) @r
(array (number) @a (number) @a (string (string_content) @b) (#any-not-eq? @b @a)) @rn
(array (number) @a (number) @a (number) @a (string (string_content) @b) (string (string_content) @b) (#any-eq? @a @b)) @e3
(array (number) @a (number) @a (number) @a (string (string_content) @b) (string (string_content) @b) (#any-not-eq? @a @b)) @n3",
            &["c", "l", "ln", "r", "rn", "e3", "n3"],
            &[(0, 1, 10), (0, 11, 20), (0, 21, 36), (0, 21, 36), (0, 21, 36), (0, 21, 36), (0, 21, 36), (0, 21, 36), (0, 37, 52), (0, 37, 52), (0, 37, 52), (0, 37, 52), (0, 37, 52), (0, 37, 52), (0, 53, 68), (0, 53, 68), (0, 53, 68), (0, 53, 68), (0, 53, 68), (0, 53, 68), (0, 69, 84), (0, 69, 84), (0, 69, 84), (0, 69, 84), (0, 69, 84), (0, 69, 84), (1, 1, 10), (1, 21, 36), (1, 21, 36), (1, 21, 36), (1, 37, 52), (1, 37, 52), (1, 37, 52), (1, 53, 68), (1, 53, 68), (1, 69, 84), (1, 69, 84), (2, 11, 20), (2, 21, 36), (2, 21, 36), (2, 21, 36), (2, 37, 52), (2, 37, 52), (2, 37, 52), (2, 53, 68), (2, 53, 68), (2, 53, 68), (2, 53, 68), (2, 69, 84), (2, 69, 84), (2, 69, 84), (2, 69, 84), (3, 1, 10), (3, 21, 36), (3, 21, 36), (3, 21, 36), (3, 37, 52), (3, 37, 52), (3, 37, 52), (3, 53, 68), (3, 53, 68), (3, 69, 84), (3, 69, 84), (4, 11, 20), (4, 21, 36), (4, 21, 36), (4, 21, 36), (4, 37, 52), (4, 37, 52), (4, 37, 52), (4, 53, 68), (4, 53, 68), (4, 53, 68), (4, 53, 68), (4, 69, 84), (4, 69, 84), (4, 69, 84), (4, 69, 84), (5, 37, 52), (5, 53, 68), (5, 69, 84), (6, 21, 36), (6, 53, 68), (6, 69, 84)],
        ),
    ];
    for (source, text, outer, expected) in cases {
        let tree = parse(language, source);
        let query = Query::new(language, text).unwrap();
        let outer: Vec<u32> = outer
            .iter()
            .map(|name| query.capture_index_for_name(name).unwrap())
            .collect();
        let mut actual: Vec<Row> = QueryCursor::new()
            .matches(&query, tree.root(), source)
            .iter()
            .flat_map(|m| {
                m.captures
                    .iter()
                    .filter(|c| outer.contains(&c.index))
                    .map(|c| (m.pattern_index, c.node.start_byte(), c.node.end_byte()))
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected, "{text}");
    }
}

/// `#match?` reads raw node bytes the way the pinned reference does: an invalid
/// UTF-8 byte is never a scalar, so it matches no `.` or negated class, and it
/// splits the text into runs that each match on their own (`\d$` still finds
/// the digit after `\xff`). Expected rows are `(pattern, start, end)` observed
/// with the reference CLI on the same source and query.
fn assert_match_skips_invalid_utf8(language: &Language) {
    let source = b"[\"\xff\",\"a\",\"\xef\xbf\xbd\",\"\xffa\",\"\x80\",\"\xe2\x82\",\"\xff\xd9\xa1\"]";
    let text = r#"(string_content) @ctrl
((string_content) @dot (#match? @dot "^.$"))
((string_content) @neg (#match? @neg "^[^a]$"))
((string_content) @ndot (#not-match? @ndot "^.$"))
((string_content) @nneg (#not-match? @nneg "^[^a]$"))
((string_content) @rep (#match? @rep "�"))
((string_content) @suf (#match? @suf "a$"))
((string_content) @any (#any-match? @any "^.$"))
((string_content) @anyn (#any-not-match? @anyn "^.$"))
((string_content) @eq (#eq? @eq "�"))
((string_content) @of (#any-of? @of "�"))
((string_content) @nonascii (#match? @nonascii "^[^\\w]$"))
((string_content) @dots (#match? @dots "^.*$"))
((string_content) @digit (#match? @digit "\\d$"))"#;
    let expected = [(0, 2, 3), (0, 6, 7), (0, 10, 13), (0, 16, 18), (0, 21, 22), (0, 25, 27), (0, 30, 33), (1, 6, 7), (1, 10, 13), (2, 10, 13), (3, 2, 3), (3, 16, 18), (3, 21, 22), (3, 25, 27), (3, 30, 33), (4, 2, 3), (4, 6, 7), (4, 16, 18), (4, 21, 22), (4, 25, 27), (4, 30, 33), (5, 10, 13), (6, 6, 7), (6, 16, 18), (7, 2, 3), (7, 6, 7), (7, 10, 13), (7, 16, 18), (7, 21, 22), (7, 25, 27), (7, 30, 33), (8, 2, 3), (8, 6, 7), (8, 10, 13), (8, 16, 18), (8, 21, 22), (8, 25, 27), (8, 30, 33), (9, 10, 13), (10, 10, 13), (11, 10, 13), (12, 6, 7), (12, 10, 13), (13, 30, 33)];
    let tree = parse(language, source);
    let query = Query::new(language, text).unwrap();
    let mut actual: Vec<Row> = QueryCursor::new()
        .matches(&query, tree.root(), source)
        .iter()
        .flat_map(|m| {
            m.captures
                .iter()
                .map(|c| (m.pattern_index, c.node.start_byte(), c.node.end_byte()))
        })
        .collect();
    actual.sort_unstable();
    assert_eq!(actual, expected);
}

fn assert_class_intersection(language: &Language) {
    // Unsupported class algebra may refuse without the compiler; accepting it
    // must not approximate intersection as a union. The native result is empty.
    let class_source = br#"["a","b","&"]"#;
    let class_tree = parse(language, class_source);
    match Query::new(
        language,
        "((string_content) @text (#match? @text \"[a&&b]\"))",
    ) {
        Ok(query) => assert!(
            QueryCursor::new()
                .matches(&query, class_tree.root(), class_source)
                .is_empty(),
            "class intersection must not become a union"
        ),
        Err(error) => {
            assert_eq!(error.kind, tensor_engine::query::QueryErrorKind::Predicate);
            #[cfg(feature = "compiler")]
            panic!("a compiling build must accept the class intersection");
        }
    }
}

fn assert_source_regex_search(language: &Language) {
    // Direct source queries, not prepared substitutions: overlapping search,
    // scalar (not byte) wildcards, both boundaries, and escaped metacharacters.
    for (source, pattern, expected) in [
        (r#"["aaba","aaa","ababa"]"#, "aba", &["aaba", "ababa"][..]),
        (r#"["é𝄞","é","éab","xé𝄞","é𝄞x"]"#, "^é.$", &["é𝄞"][..]),
        (r#"["a.b","axb"]"#, r"a\.b", &["a.b"][..]),
        (
            r#"["aba","xaba","abax","aaba"]"#,
            "aba$",
            &["aba", "xaba", "aaba"][..],
        ),
        (r#"["é𝄞","éab","xé𝄞"]"#, "^é.", &["é𝄞", "éab"][..]),
        (r#"["","a","é"]"#, "", &["a", "é"][..]),
        (
            r#"["A","ABC_9","A_0","Ab","_A","9A","é","Aé"]"#,
            "^[A-Z][A-Z_0-9]*$",
            &["A", "ABC_9", "A_0"][..],
        ),
        (
            r#"["ab","aab","abb","aaabb","b","aba","abab"]"#,
            "^a*[ab]b$",
            &["ab", "aab", "abb", "aaabb"][..],
        ),
        (
            r#"["ab","abb","abbb","a","aab","b","é"]"#,
            "^ab?b+$",
            &["ab", "abb", "abbb"][..],
        ),
        (
            r#"["aaAB","AB9","aA9","abc","9A","A99","Aé"]"#,
            "[A-Z]+[0-9]?$",
            &["aaAB", "AB9", "aA9", "9A"][..],
        ),
        (
            r#"["q_one!","q_two!","q_one_more!","q_!","q_two_more!","xq_one!"]"#,
            "^q_(one(_more)?|two)!$",
            &["q_one!", "q_two!", "q_one_more!"][..],
        ),
        (
            r#"["aZ","aéZ","a𝄞Z","aééZ","a.Z","a𝄞z"]"#,
            "^a.[A-Z]$",
            &["aéZ", "a𝄞Z", "a.Z"][..],
        ),
        (
            r#"["+a+","+é𝄞+","++","+a","aa+","+ab++"]"#,
            "^[+][^+].*[+]$",
            &["+a+", "+é𝄞+", "+ab++"][..],
        ),
        (
            r#"["ta","tb","tab","ta(ta)","tb(ta)","ta(ta", "tx"]"#,
            r"^t(a|b)(\(ta\))?$",
            &["ta", "tb", "ta(ta)", "tb(ta)"][..],
        ),
        // A mid-pattern `$` with a required tail cannot consume input, so the
        // lowered table is one dead state and nothing matches. The `ab` row is
        // the positive control that the subject is reachable at all.
        (r#"["ab","a$b","b"]"#, "a$b", &[][..]),
        (r#"["ab","a$b","b"]"#, "ab", &["ab"][..]),
    ] {
        let tree = parse(language, source.as_bytes());
        let query = Query::new(
            language,
            &format!("((string_content) @text (#match? @text {pattern:?}))"),
        )
        .expect("supported source regex in the compiler-free runtime");
        let actual: Vec<_> = QueryCursor::new()
            .matches(&query, tree.root(), source.as_bytes())
            .iter()
            .map(|m| {
                let node = m.captures[0].node;
                &source[node.start_byte() as usize..node.end_byte() as usize]
            })
            .collect();
        assert_eq!(actual, expected, "source regex {pattern:?}");
    }
    // The dead start state's only accept bit sits at offset 0 and the branch's
    // end assertion is `Text`, so only an empty subject reaches it. JSON `""`
    // carries no `string_content`, so supply empty text through the provider
    // seam on a real node: a table that accepted its start state matches here.
    let never = Query::new(language, "((string_content) @text (#match? @text \"a$b\"))")
        .expect("a never-match lowers compiler-free");
    let plain = Query::new(language, "(string_content) @text").unwrap();
    let source = br#"["ab"]"#;
    let tree = parse(language, source);
    let node = QueryCursor::new().matches(&plain, tree.root(), source)[0].captures[0].node;
    let mut empty = |_: NodeRef<'_, '_>| Some(Vec::new());
    assert!(
        !never.satisfies_text_predicates(0, &[QueryCapture { node, index: 0 }], &mut empty),
        "a never-match must not accept its dead start state"
    );
}

fn assert_predicates_on_original_coordinates(language: &Language) {
    use tensor_engine::control::Invocation;
    use tensor_engine::parse::parse_with_control;
    let text = "[\"é𝄞\",1]";
    let query = Query::new(language,
        "((string_content) @text (#eq? @text \"é𝄞\") (#any-of? @text \"wrong\" \"é𝄞\") (#match? @text \"^é.$\")) (number) @number"
    ).unwrap();
    let parser = Parser::new(language);
    for big_endian in [false, true] {
        assert_utf16_query(&parser, &query, text, big_endian);
    }
    let shared = Invocation::unlimited();
    let utf8 = parse_with_control(language, text.as_bytes(), &[], None, &shared).unwrap();
    let parsed_work = shared.work();
    assert!(parsed_work > 0);
    assert_eq!(
        QueryCursor::new()
            .matches_with_control(&query, utf8.root(), text.as_bytes(), &shared)
            .unwrap()
            .len(),
        2
    );
    assert!(
        shared.work() > parsed_work,
        "query must not replace the parser's permission"
    );
}

fn assert_utf16_query(parser: &Parser<'_>, query: &Query, text: &str, big_endian: bool) {
    use tensor_engine::control::Invocation;
    let units: Vec<_> = text
        .encode_utf16()
        .map(|unit| {
            if big_endian {
                unit.to_be()
            } else {
                unit.to_le()
            }
        })
        .collect();
    let original: Vec<_> = units.iter().flat_map(|unit| unit.to_ne_bytes()).collect();
    let tree = if big_endian {
        parser.parse_utf16_be(&units, None).unwrap()
    } else {
        parser.parse_utf16_le(&units, None).unwrap()
    };
    let mut cursor = QueryCursor::new();
    let control = Invocation::unlimited();
    let matches = cursor
        .matches_with_control(query, tree.root(), &original, &control)
        .unwrap();
    let spans: Vec<_> = matches
        .iter()
        .map(|m| {
            let node = m.captures[0].node;
            (m.pattern_index, node.start_byte(), node.end_byte())
        })
        .collect();
    assert_eq!(
        spans,
        [(0, 4, 10), (1, 14, 16)],
        "predicates must not slice UTF16 as UTF8"
    );
    let captures = cursor
        .captures_with_control(query, tree.root(), &original, &control)
        .unwrap();
    assert_eq!(captures.len(), 2);
    assert_eq!(captures[0].0.captures[captures[0].1].node.start_byte(), 4);
    assert_eq!(cursor.matches(query, tree.root(), &original).len(), 2);
    assert_eq!(cursor.captures(query, tree.root(), &original).len(), 2);
}

#[test]
#[cfg_attr(not(feature = "compiler"), ignore = "requires TA_ENGINE_QUERY_FILES")]
fn disabling_preserves_capture_ids_and_text_predicates_remain_data() {
    // The oracle's text predicates aren't general predicates, but the original
    // structured calls are retained for callers that own predicate evaluation.
    let language = &languages()["json"];
    let mut query = Query::new(language, "((number) @n (#eq? @n \"1\"))\n(number) @other").unwrap();
    assert_eq!(&*query.predicates_for_pattern(0)[0].operator, "eq?");
    assert!(query.general_predicates(0).is_empty());
    query.disable_pattern(0);
    query.disable_capture("other");
    assert_eq!(query.capture_index_for_name("other"), Some(1));
    let tree = parse(language, b"[1,2]");
    let matched = QueryCursor::new().matches(&query, tree.root(), b"[1,2]");
    assert_eq!(matched.len(), 2);
    assert!(matched
        .iter()
        .all(|m| m.pattern_index == 1 && m.captures.is_empty()));
}

#[test]
fn undecidability_horizon_matches_the_compiler_free_boundary() {
    let cases = [
        ("1", RegexHorizon::Exact),
        ("[a-z]+", RegexHorizon::AsciiExact),
        ("\\d+", RegexHorizon::AsciiOnly),
        (
            "\\p{L}",
            if cfg!(feature = "compiler") {
                RegexHorizon::CompilerOnly
            } else {
                RegexHorizon::Undecidable
            },
        ),
        ("\\q", RegexHorizon::Undecidable),
    ];
    for (text, expected) in cases {
        let class = RegexHorizon::classify(text);
        assert_eq!(class, expected, "{text}");
        assert!(!class.residue().is_empty());
        let compiled = Regex::new(text);
        match class {
            RegexHorizon::Exact | RegexHorizon::AsciiExact | RegexHorizon::AsciiOnly => {
                assert!(
                    compiled.is_ok(),
                    "{text} must compile compiler-free: {compiled:?}"
                );
            }
            RegexHorizon::CompilerOnly => {
                assert!(compiled.is_ok(), "{text} must compile with the compiler");
            }
            RegexHorizon::Undecidable => {
                assert!(compiled.is_err(), "{text} must be refused");
            }
        }
    }
}
