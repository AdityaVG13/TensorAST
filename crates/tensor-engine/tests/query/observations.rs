use super::{languages, root};
use std::{fmt::Write, fs, path::PathBuf};
use tensor_engine::query::{Query, QueryCursor, QueryMatch};
use tensor_engine::Language;
use tensor_engine::parse::parse;

fn unescape_fixture(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            out.push(match chars.next().expect("fixture escape") {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                '\\' => '\\',
                ch => panic!("bad fixture escape {ch}"),
            });
        } else {
            out.push(ch);
        }
    }
    out
}

fn configure_cursor(cursor: &mut QueryCursor, settings: &str) {
    let columns: Vec<_> = settings.split(',').collect();
    let number = |index: usize| columns[index].parse::<u32>().expect("fixture setting");
    match columns[0] {
        "bytes" => cursor.set_byte_range(number(1)..number(2)),
        "points" => cursor.set_point_range((number(1), number(2))..(number(3), number(4))),
        "limit" => cursor.set_match_limit(number(1)),
        "all" => {}
        _ => panic!("unknown fixture settings"),
    }
}
fn append_capture_row(
    out: &mut String,
    prefix: &str,
    ordinal: usize,
    matched: &QueryMatch<'_, '_>,
    capture: usize,
    query: &Query,
) {
    let node = matched.captures[capture].node;
    let index = matched.captures[capture].index;
    writeln!(
        out,
        "{prefix}\t{ordinal}\t{}\t{index}\t{}\t{}\t{}\t{}",
        matched.pattern_index,
        query.capture_names()[index as usize],
        node.kind(),
        node.start_byte(),
        node.end_byte()
    )
    .unwrap();
}
fn observe_query(
    language: &Language,
    source: &[u8],
    text: &str,
    settings: &str,
    prepared: Option<&[u8]>,
    guarantee: bool,
) -> String {
    let mut out = String::from("TA-QUERY/1\n");
    let compiled = match prepared {
        Some(bytes) => Ok(Query::from_bytes(language, bytes).expect("activate prepared query")),
        None => Query::new(language, text),
    };
    let query = match compiled {
        Ok(query) => query,
        Err(error) => {
            writeln!(
                out,
                "E\t{:?}\t{}\t{}\t{}",
                error.kind, error.offset, error.row, error.column
            )
            .unwrap();
            return out;
        }
    };
    append_metadata(&mut out, &query, guarantee.then_some(text.len()));
    append_matches(&mut out, language, source, &query, settings);
    out
}

fn append_metadata(out: &mut String, query: &Query, guarantee_end: Option<usize>) {
    for (index, name) in query.capture_names().iter().enumerate() {
        writeln!(out, "N\t{index}\t{name}").unwrap();
    }
    for index in 0..query.pattern_count() {
        writeln!(
            out,
            "P\t{index}\t{}\t{}",
            query.start_byte_for_pattern(index),
            query.end_byte_for_pattern(index)
        )
        .unwrap();
        writeln!(out, "Q\t{index}\t{:?}", query.capture_quantifiers(index)).unwrap();
        if let Some(query_end) = guarantee_end {
            // The query-end offset can be definite; the following offset cannot.
            for byte in 0..=query_end + 1 {
                if query.is_pattern_guaranteed_at_step(byte) {
                    writeln!(out, "D\t{index}\t{byte}").unwrap();
                }
            }
        }
        append_predicates(out, query, index);
    }
}

fn append_predicates(out: &mut String, query: &Query, index: usize) {
    for property in query.property_settings(index) {
        writeln!(
            out,
            "S\t{index}\t{:?}\t{:?}\t{:?}",
            property.key, property.value, property.capture_id
        )
        .unwrap();
    }
    for (property, positive) in query.property_predicates(index) {
        writeln!(
            out,
            "I\t{index}\t{positive}\t{:?}\t{:?}\t{:?}",
            property.key, property.value, property.capture_id
        )
        .unwrap();
    }
    for predicate in query.general_predicates(index) {
        writeln!(
            out,
            "G\t{index}\t{}\t{:?}",
            predicate.operator, predicate.args
        )
        .unwrap();
    }
}

fn append_matches(
    out: &mut String,
    language: &Language,
    source: &[u8],
    query: &Query,
    settings: &str,
) {
    let tree = parse(language, source);
    let mut cursor = QueryCursor::new();
    configure_cursor(&mut cursor, settings);
    for (ordinal, matched) in cursor
        .matches(query, tree.root(), source)
        .iter()
        .enumerate()
    {
        if matched.captures.is_empty() {
            writeln!(out, "M\t{ordinal}\t{}\t-", matched.pattern_index).unwrap();
        }
        for capture in 0..matched.captures.len() {
            append_capture_row(out, "M", ordinal, matched, capture, query);
        }
    }
    let exceeded = cursor.did_exceed_match_limit();
    for (ordinal, (matched, capture)) in cursor
        .captures(query, tree.root(), source)
        .iter()
        .enumerate()
    {
        append_capture_row(out, "C", ordinal, matched, *capture, query);
    }
    writeln!(out, "L\t{exceeded}\t{}", cursor.did_exceed_match_limit()).unwrap();
}

fn run_manifest(
    directory: &std::path::Path,
    name: &str,
    unused: &mut std::collections::BTreeSet<String>,
    failures: &mut Vec<String>,
) {
    let manifest = fs::read_to_string(directory.join(name)).expect("oracle query fixtures");
    let guarantee = name == "guarantee.tsv";
    let mut count = 0;
    for line in manifest
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let columns: Vec<_> = line.split('\t').collect();
        assert_eq!(columns.len(), 6, "query fixture columns");
        assert!(
            unused.remove(columns[0]),
            "duplicate or missing oracle result: {}",
            columns[0]
        );
        observe_manifest_row(directory, &columns, guarantee, failures);
        count += 1;
    }
    assert!(count > 0, "empty query corpus: {name}");
}

fn fixture_text(value: &str) -> String {
    value.strip_prefix("@/").map_or_else(
        || unescape_fixture(value),
        |path| fs::read_to_string(root().join(path)).expect("unchanged source/query file"),
    )
}

#[cfg(feature = "compiler")]
fn prepared_artifact(id: &str, language: &Language, query: &str, _expected: &str) -> Option<Vec<u8>> {
    let prepared = Query::new(language, query).ok().map(|query| query.to_bytes());
    if let (Some(files), Some(bytes)) = (std::env::var_os("TA_ENGINE_QUERY_FILES"), &prepared) {
        fs::write(PathBuf::from(files).join(format!("{id}.taquery")), bytes)
            .expect("export actual prepared query");
    }
    prepared
}

#[cfg(not(feature = "compiler"))]
fn prepared_artifact(id: &str, _language: &Language, _query: &str, expected: &str) -> Option<Vec<u8>> {
    if expected.starts_with("TA-QUERY/1\nE\t") {
        return None;
    }
    let files = std::env::var_os("TA_ENGINE_QUERY_FILES").expect("prepared query artifact directory");
    Some(fs::read(PathBuf::from(files).join(format!("{id}.taquery"))).expect("actual prepared query file"))
}

fn observe_manifest_row(
    directory: &std::path::Path,
    columns: &[&str],
    guarantee: bool,
    failures: &mut Vec<String>,
) {
    let id = columns[0];
    let source = fixture_text(columns[4]);
    let query = fixture_text(columns[5]);
    let language = &languages()[columns[1]];
    let expected = fs::read_to_string(directory.join(format!("{id}.out")))
        .expect("frozen oracle output");
    let prepared = prepared_artifact(id, language, &query, &expected);
    let observe = |bytes| observe_query(language, source.as_bytes(), &query, columns[3], bytes, guarantee);
    if let Some(diff) = first_divergence(&expected, &observe(prepared.as_deref())) {
        failures.push(format!("{id} (prepared): {diff}"));
    }
    if prepared.is_some() && (cfg!(feature = "compiler") || id.starts_with("pack-"))
        && let Some(diff) = first_divergence(&expected, &observe(None))
    {
        failures.push(format!("{id} (direct): {diff}"));
    }
}

/// First differing observation line with its ordinal, for a compact failure.
fn first_divergence(expected: &str, actual: &str) -> Option<String> {
    let (mut want, mut got) = (expected.split('\n'), actual.split('\n'));
    for row in 0.. {
        let pair = (want.next(), got.next());
        if pair == (None, None) {
            break;
        }
        if pair.0 != pair.1 {
            return Some(format!("row {row}: want {:?}, got {:?}", pair.0, pair.1));
        }
    }
    None
}

#[test]
#[ignore = "frozen query corpus walk; run via --ignored"]
fn complete_frozen_query_observations() {
    let directory = root().join("corpora/engine-query-v1");
    let mut unused: std::collections::BTreeSet<_> = fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "out"))
        .map(|path| path.file_stem().unwrap().to_str().unwrap().to_owned())
        .collect();
    let mut failures = Vec::new();
    for name in [
        "cases.tsv",
        "frontier.tsv",
        "packs.tsv",
        "lane06.tsv",
        "guarantee.tsv",
    ] {
        run_manifest(&directory, name, &mut unused, &mut failures);
    }
    assert!(
        unused.is_empty(),
        "oracle results with no manifest row: {unused:?}"
    );
    assert!(
        failures.is_empty(),
        "{} query observations diverge:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
