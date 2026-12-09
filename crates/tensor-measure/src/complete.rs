//! Complete public-call diagnostics; no parser implementation lives here.
use std::collections::BTreeSet;
use std::fmt::Write;
use std::hint::black_box;
use std::path::Path;
use std::time::Instant;
use tensor_syntax::{InputEdit, Language, Parser, Point, Tree};

type Result<T> = std::result::Result<T, MeasureError>;

#[derive(Debug)]
enum MeasureError {
    Input(&'static str),
    Io(std::io::Error),
    Number(std::num::ParseIntError),
    Language(tensor_syntax::LanguageError),
    Query(tensor_syntax::QueryError),
    Artifact(tensor_engine::LangFileError),
    Refused(tensor_engine::control::Refusal),
}

impl std::fmt::Display for MeasureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Input(reason) => f.write_str(reason),
            Self::Io(error) => error.fmt(f),
            Self::Number(error) => error.fmt(f),
            Self::Language(error) => error.fmt(f),
            Self::Query(error) => error.fmt(f),
            Self::Artifact(error) => error.fmt(f),
            Self::Refused(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for MeasureError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Input(_) => None,
            Self::Io(error) => Some(error),
            Self::Number(error) => Some(error),
            Self::Language(error) => Some(error),
            Self::Query(error) => Some(error),
            Self::Artifact(error) => Some(error),
            Self::Refused(error) => Some(error),
        }
    }
}

impl From<&'static str> for MeasureError {
    fn from(reason: &'static str) -> Self {
        Self::Input(reason)
    }
}
impl From<std::io::Error> for MeasureError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<std::num::ParseIntError> for MeasureError {
    fn from(error: std::num::ParseIntError) -> Self {
        Self::Number(error)
    }
}
impl From<tensor_syntax::LanguageError> for MeasureError {
    fn from(error: tensor_syntax::LanguageError) -> Self {
        Self::Language(error)
    }
}
impl From<tensor_syntax::QueryError> for MeasureError {
    fn from(error: tensor_syntax::QueryError) -> Self {
        Self::Query(error)
    }
}
impl From<tensor_engine::LangFileError> for MeasureError {
    fn from(error: tensor_engine::LangFileError) -> Self {
        Self::Artifact(error)
    }
}
impl From<tensor_engine::control::Refusal> for MeasureError {
    fn from(error: tensor_engine::control::Refusal) -> Self {
        Self::Refused(error)
    }
}
const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const PRIME: u64 = 0x0100_0000_01b3;

struct Case {
    language: String,
    path: String,
    source: String,
    expected: Option<u64>,
}

#[derive(Default)]
struct Observation {
    nodes: u64,
    named: u64,
    errors: u64,
    missing: u64,
    hash: u64,
}

fn number(hash: &mut u64, value: u64) {
    *hash = (*hash ^ value).wrapping_mul(PRIME);
}

fn text(hash: &mut u64, value: &str) {
    number(hash, value.len() as u64);
    for byte in value.bytes() {
        number(hash, u64::from(byte));
    }
}

fn observe(tree: &Tree) -> Observation {
    let mut out = Observation {
        hash: OFFSET,
        ..Observation::default()
    };
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        let start = node.start_position();
        let end = node.end_position();
        text(&mut out.hash, node.kind());
        for value in [
            node.start_byte(),
            node.end_byte(),
            start.row,
            start.column,
            end.row,
            end.column,
        ] {
            number(&mut out.hash, value as u64);
        }
        text(&mut out.hash, cursor.field_name().unwrap_or("-"));
        for value in [
            node.is_named(),
            node.is_extra(),
            node.is_missing(),
            node.is_error(),
            node.has_error(),
        ] {
            number(&mut out.hash, u64::from(value));
        }
        number(&mut out.hash, u64::from(node.child_count()));
        out.nodes += 1;
        out.named += u64::from(node.is_named());
        out.errors += u64::from(node.is_error());
        out.missing += u64::from(node.is_missing());
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

fn point(source: &str) -> Point {
    let row = source.bytes().filter(|&byte| byte == b'\n').count();
    let column = source
        .rfind('\n')
        .map_or(source.len(), |at| source.len() - at - 1);
    Point { row, column }
}

fn dump(tree: &Tree) -> String {
    let mut out = String::from("TSDUMP/2\n");
    let mut cursor = tree.walk();
    let mut indexes = vec![0_u32];
    loop {
        let node = cursor.node();
        let start = node.start_position();
        let end = node.end_position();
        let path = indexes
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(".");
        let pm = |value| if value { "+" } else { "-" };
        let _ = writeln!(
            out,
            "{path}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            node.kind(),
            node.start_byte(),
            node.end_byte(),
            start.row,
            start.column,
            end.row,
            end.column,
            cursor.field_name().unwrap_or("-"),
            if node.is_named() { "n" } else { "a" },
            pm(node.is_extra()),
            pm(node.is_missing()),
            pm(node.is_error()),
            pm(node.has_error()),
            node.child_count()
        );
        if cursor.goto_first_child() {
            indexes.push(0);
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                if let Some(last) = indexes.last_mut() {
                    *last += 1;
                }
                break;
            }
            if !cursor.goto_parent() {
                return out;
            }
            indexes.pop();
        }
    }
}

fn cases(path: &Path) -> Result<Vec<Case>> {
    let mut out = Vec::new();
    for line in std::fs::read_to_string(path)?.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cells: Vec<_> = line.split('\t').collect();
        if cells.len() != 3 {
            return Err(
                "case rows require language, source path and hex observer checksum (or -)".into(),
            );
        }
        out.push(Case {
            language: cells[0].into(),
            path: cells[1].into(),
            source: std::fs::read_to_string(cells[1])?,
            expected: if cells[2] == "-" {
                None
            } else {
                Some(u64::from_str_radix(cells[2], 16)?)
            },
        });
    }
    if out.is_empty() {
        return Err("empty case list".into());
    }
    Ok(out)
}

fn order(length: usize, cycle: usize) -> Vec<usize> {
    let mut out: Vec<_> = (0..length).collect();
    match cycle % 4 {
        1 => out.reverse(),
        2 => out.rotate_left(cycle % length),
        3 => {
            let mut state = 0x7465_6e73_6f72_6173_u64 ^ cycle as u64;
            for i in (1..length).rev() {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let pick = usize::try_from(state % ((i as u64) + 1)).unwrap_or(0);
                out.swap(i, pick);
            }
        }
        _ => {}
    }
    out
}

#[derive(Clone, Copy)]
struct RunSlot<'a> {
    cycle: usize,
    position: usize,
    mode: &'a str,
    first: bool,
}

fn allocation_counts() -> (u64, u64, u64) {
    (
        super::ALLOCS.load(std::sync::atomic::Ordering::Relaxed),
        super::BYTES.load(std::sync::atomic::Ordering::Relaxed),
        super::FREES.load(std::sync::atomic::Ordering::Relaxed),
    )
}

fn measure_edit(
    parser: &mut Parser,
    tree: &mut Tree,
    original: &str,
    edited: &str,
    end: Point,
) -> Result<(u128, u128, usize)> {
    let start = Instant::now();
    let mut old = tree.clone();
    old.edit(&InputEdit {
        start_byte: original.len(),
        old_end_byte: original.len(),
        new_end_byte: edited.len(),
        start_position: end,
        old_end_position: end,
        new_end_position: Point {
            row: end.row,
            column: end.column + 1,
        },
    });
    let reparsing = Instant::now();
    let next = parser
        .parse(black_box(edited.as_bytes()), Some(&old))
        .ok_or("reparse refused")?;
    let reparse_ns = reparsing.elapsed().as_nanos();
    let mut ranges = 0;
    for range in old.changed_ranges(&next) {
        black_box(range);
        ranges += 1;
    }
    drop(old);
    *tree = next;
    Ok((start.elapsed().as_nanos(), reparse_ns, ranges))
}

fn measure_query(tree: &Tree) -> Result<(u128, usize)> {
    let start = Instant::now();
    let matches = tree.query("(_) @node")?;
    let mut captures = 0;
    for matched in &matches {
        for capture in &matched.captures {
            black_box((
                capture.index,
                capture.node.start_byte(),
                capture.node.end_byte(),
            ));
            captures += 1;
        }
    }
    drop(matches);
    Ok((start.elapsed().as_nanos(), captures))
}

fn run_dump(inputs: &[Case], repeats: usize) -> Result<()> {
    let mut parser = Parser::new();
    for cycle in 0..repeats {
        for index in order(inputs.len(), cycle) {
            let case = &inputs[index];
            if repeats > 1 || inputs.len() > 1 {
                println!("OBSERVATION\t{cycle}\t{}", case.path);
            }
            parser.set_language(&Language::named(&case.language).ok_or("unknown language")?)?;
            let tree = parser
                .parse(case.source.as_bytes(), None)
                .ok_or("parse refused")?;
            print!("{}", dump(&tree));
        }
    }
    Ok(())
}

fn measure_case(parser: &mut Parser, case: &Case, slot: RunSlot<'_>) -> Result<()> {
    let edited = (slot.mode == "edit").then(|| format!("{} ", case.source));
    let end = point(&case.source);
    let before = allocation_counts();
    let begin = Instant::now();
    let language = Language::named(&case.language).ok_or("unknown language")?;
    parser.set_language(black_box(&language))?;
    let activated = Instant::now();
    let mut tree = parser
        .parse(black_box(case.source.as_bytes()), None)
        .ok_or("parse refused")?;
    let parsed = Instant::now();

    let (edit_ns, reparse_ns, ranges) = match &edited {
        Some(source) => measure_edit(parser, &mut tree, &case.source, source, end)?,
        None => (0, 0, 0),
    };
    let (query_ns, captures) = if slot.mode == "query" {
        measure_query(&tree)?
    } else {
        (0, 0)
    };

    let consume_start = Instant::now();
    let observed = if slot.mode == "parse" {
        black_box((
            tree.root_node().start_byte(),
            tree.root_node().end_byte(),
            tree.root_node().child_count(),
        ));
        Observation::default()
    } else {
        observe(&tree)
    };
    black_box(&observed);
    let consumed = Instant::now();
    drop(tree);
    drop(language);
    let finished = Instant::now();
    let after = allocation_counts();

    let parity = if slot.mode == "edit" || slot.mode == "parse" || case.expected.is_none() {
        "not-checked"
    } else if case.expected == Some(observed.hash) {
        "match"
    } else {
        "mismatch"
    };
    println!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{edit_ns}\t{reparse_ns}\t{query_ns}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{captures}\t{ranges}\t{:016x}\t{parity}\t{}\t{}\t{}",
        slot.cycle,
        slot.position,
        case.language,
        case.path,
        slot.mode,
        u8::from(slot.first),
        case.source.len(),
        activated.duration_since(begin).as_nanos(),
        parsed.duration_since(activated).as_nanos(),
        consumed.duration_since(consume_start).as_nanos(),
        finished.duration_since(consumed).as_nanos(),
        finished.duration_since(begin).as_nanos(),
        observed.nodes,
        observed.named,
        observed.errors,
        observed.missing,
        observed.hash,
        after.0 - before.0,
        after.1 - before.1,
        after.2 - before.2
    );
    Ok(())
}

fn run_timed(inputs: &[Case], mode: &str, repeats: usize) -> Result<()> {
    let mut parser = Parser::new();
    let mut seen = BTreeSet::new();
    println!(
        "cycle\tposition\tlanguage\tpath\tmode\tfirst_language\tbytes\tactivate_ns\tparse_ns\tedit_ns\treparse_ns\tquery_ns\tconsume_ns\tcleanup_ns\ttotal_ns\tnodes\tnamed\terrors\tmissing\tcaptures\tranges\tchecksum\tparity\tallocs\talloc_bytes\tfrees"
    );
    for cycle in 0..repeats {
        for (position, index) in order(inputs.len(), cycle).into_iter().enumerate() {
            let case = &inputs[index];
            let first = seen.insert(case.language.as_str());
            measure_case(
                &mut parser,
                case,
                RunSlot {
                    cycle,
                    position,
                    mode,
                    first,
                },
            )?;
        }
    }
    let end = Instant::now();
    drop(parser);
    // Documented in CONTRACT.md: reported separately on stderr outside every TSV row.
    eprintln!("retained_parser_drop_ns={}", end.elapsed().as_nanos());
    Ok(())
}

pub(super) fn run() -> std::result::Result<(), String> {
    run_inner().map_err(|error| error.to_string())
}

fn run_inner() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(2).collect();
    let mode = args.first().ok_or("--complete MODE CASES.tsv REPEATS")?;
    let inputs = cases(Path::new(args.get(1).ok_or("missing case list")?))?;
    let repeats: usize = args.get(2).ok_or("missing repeat count")?.parse()?;
    if repeats == 0 || repeats > 10_000 {
        return Err("repeat count must be 1..=10000".into());
    }
    match mode.as_str() {
        "work" => {
            let directory = args
                .get(3)
                .ok_or("work mode requires language-file directory")?;
            work(&inputs, Path::new(directory))
        }
        "dump" => run_dump(&inputs, repeats),
        "parse" | "walk" | "query" | "edit" => run_timed(&inputs, mode, repeats),
        _ => Err("mode must be parse, walk, query, edit, dump or work".into()),
    }
}

fn work(inputs: &[Case], directory: &Path) -> Result<()> {
    use std::sync::{Arc, Mutex};
    use tensor_engine::control::Progress;
    println!(
        "language\tpath\tbytes\tdriver_steps\tlex_probes\tcharged_work\tnodes\tphase_checkpoint_units"
    );
    for case in inputs {
        let language = tensor_engine::Language::from_owned_bytes(std::fs::read(
            directory.join(format!("{}.tlang", case.language)),
        )?)?;
        let totals = Arc::new(Mutex::new((
            0_u64,
            std::collections::BTreeMap::<String, u64>::new(),
        )));
        let observed = Arc::clone(&totals);
        let mut parser = tensor_engine::parse::Parser::new(&language);
        parser.set_logger(Some(Arc::new(move |progress: &Progress| {
            let Ok(mut totals) = observed.lock() else {
                return;
            };
            let delta = progress.work.saturating_sub(totals.0);
            totals.0 = progress.work;
            *totals.1.entry(format!("{:?}", progress.phase)).or_default() += delta;
        })));
        let (tree, trace) = parser.parse_with_trace(case.source.as_bytes(), None)?;
        let totals = totals.lock().map_err(|_| "poisoned diagnostic logger")?;
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:?}",
            case.language,
            case.path,
            case.source.len(),
            trace.recognized_steps,
            trace.lex_probes,
            totals.0,
            tree.nodes().len(),
            totals.1
        );
    }
    Ok(())
}
