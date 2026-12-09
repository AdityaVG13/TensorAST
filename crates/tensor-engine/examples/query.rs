//! `cargo run -p tensor-engine --example query -- LANGFILE QUERY.scm SOURCE`: parse
//! SOURCE with a prebuilt `*.tlang` language file, run QUERY over it and print the
//! TA-QUERY/1 listing of the oracle's `ta-query-observer LANG --query QUERY.scm <
//! SOURCE` (no `--metadata`): `E` on a compile error, else one `M` row per match
//! capture (`-` for a capture-less match) in match order, one `C` row per capture
//! in capture order, then `L` with both match-limit flags. A byte diff against the
//! oracle's output is capture parity.

use std::{env, fmt::Write as _, fs, process::ExitCode};
use tensor_engine::{
    Language,
    parse::parse,
    query::{Query, QueryCursor, QueryMatch},
};

fn row(
    out: &mut String,
    prefix: char,
    ordinal: usize,
    matched: &QueryMatch<'_, '_>,
    at: usize,
    query: &Query,
) {
    let capture = &matched.captures[at];
    let node = capture.node;
    let _ = writeln!(
        out,
        "{prefix}\t{ordinal}\t{}\t{}\t{}\t{}\t{}\t{}",
        matched.pattern_index,
        capture.index,
        query.capture_names()[capture.index as usize],
        node.kind(),
        node.start_byte(),
        node.end_byte()
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let [lang, pack, file] = args.as_slice() else {
        eprintln!("usage: query LANGFILE QUERY.scm SOURCE");
        return ExitCode::from(2);
    };
    let language = match fs::read(lang).map(Language::from_owned_bytes) {
        Ok(Ok(language)) => language,
        Ok(Err(e)) => {
            eprintln!("{lang}: {e}");
            return ExitCode::from(1);
        }
        Err(e) => {
            eprintln!("{lang}: {e}");
            return ExitCode::from(2);
        }
    };
    let (Ok(text), Ok(source)) = (fs::read_to_string(pack), fs::read(file)) else {
        eprintln!("{pack} / {file}: unreadable");
        return ExitCode::from(2);
    };
    let mut out = String::from("TA-QUERY/1\n");
    let query = match Query::new(&language, &text) {
        Ok(query) => query,
        Err(error) => {
            let _ = writeln!(
                out,
                "E\t{:?}\t{}\t{}\t{}",
                error.kind, error.offset, error.row, error.column
            );
            print!("{out}");
            return ExitCode::SUCCESS;
        }
    };
    let tree = parse(&language, &source);
    let mut cursor = QueryCursor::new();
    let matches = cursor.matches(&query, tree.root(), &source);
    for (ordinal, matched) in matches.iter().enumerate() {
        if matched.captures.is_empty() {
            let _ = writeln!(out, "M\t{ordinal}\t{}\t-", matched.pattern_index);
        }
        for at in 0..matched.captures.len() {
            row(&mut out, 'M', ordinal, matched, at, &query);
        }
    }
    let exceeded = cursor.did_exceed_match_limit();
    let captures = cursor.captures(&query, tree.root(), &source);
    for (ordinal, (matched, at)) in captures.iter().enumerate() {
        row(&mut out, 'C', ordinal, matched, *at, &query);
    }
    let _ = writeln!(out, "L\t{exceeded}\t{}", cursor.did_exceed_match_limit());
    print!("{out}");
    ExitCode::SUCCESS
}
