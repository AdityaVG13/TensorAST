//! Frozen TSDUMP/2 fixtures only: no oracle dependency, subprocess, or regeneration.
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// A data-selected, pin-matched corpus row; several rows may share a grammar.
pub struct Corpus {
    /// Stable scorecard and floor key, independent of the grammar name.
    pub row: String,
    /// Grammar directory name; compilation is cached across this language's rows.
    pub language: String,
    /// Expected oracle class: clean, malformed, or a preserved mixed legacy set.
    pub class: String,
    /// Corpus directory relative to the repository root.
    pub directory: String,
    /// All source suffixes, including secondary suffixes such as JSX or stubs.
    pub extensions: Vec<String>,
    /// Frozen input count: deleting fixtures must not make a zero floor vacuous.
    pub inputs: usize,
}

/// An input and the exact frozen oracle bytes beside it.
pub struct Fixture {
    /// Source path.
    pub source: PathBuf,
    /// Exact TSDUMP/2, empty only when a large dump's external copy is absent.
    pub expected: Vec<u8>,
    /// SHA-256 and byte count for a dump too large to check into the repository.
    pub expected_digest: Option<(String, usize)>,
    /// Frozen oracle root's hasError flag, never inferred from the source text.
    pub malformed: bool,
}

fn table(path: &Path, header: &str, columns: usize) -> Vec<Vec<String>> {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(header), "{}: TSV header", path.display());
    lines
        .enumerate()
        .filter_map(|(line, row)| {
            if row.is_empty() {
                return None;
            }
            let cells: Vec<_> = row.split('\t').map(str::to_owned).collect();
            assert_eq!(
                cells.len(),
                columns,
                "{}:{}: columns",
                path.display(),
                line + 2
            );
            assert!(
                cells.iter().all(|c| !c.is_empty()),
                "{}:{}: empty cell",
                path.display(),
                line + 2
            );
            Some(cells)
        })
        .collect()
}

/// Read the data-only corpus index; no language facts live in the Rust harness.
pub fn corpora(root: &Path) -> Vec<Corpus> {
    let mut seen = BTreeSet::new();
    let rows = table(
        &root.join("grammars/parity-corpora.tsv"),
        "row\tlang\tcorpus\textensions\tinputs\tclass",
        6,
    );
    assert!(!rows.is_empty(), "empty parity corpus index");
    rows.into_iter()
        .map(|row| {
            assert!(
                seen.insert(row[0].clone()),
                "duplicate corpus row: {}",
                row[0]
            );
            let inputs = row[4]
                .parse()
                .expect("input count is a nonnegative integer");
            assert!(inputs > 0, "{}: empty corpus", row[0]);
            assert!(
                matches!(row[5].as_str(), "clean" | "malformed" | "mixed"),
                "{}: unknown oracle class {}",
                row[0],
                row[5]
            );
            Corpus {
                row: row[0].clone(),
                language: row[1].clone(),
                directory: row[2].clone(),
                extensions: row[3].split(',').map(str::to_owned).collect(),
                inputs,
                class: row[5].clone(),
            }
        })
        .collect()
}

/// Read the unchanged two-column score ratchet, rejecting duplicate or absent rows.
/// Legacy mixed rows keep their aggregate floors; new rows have independent floors.
pub fn floors(root: &Path, corpora: &[Corpus]) -> BTreeMap<String, usize> {
    let rows = table(
        &root.join("corpora/engine-parity-floor.tsv"),
        "lang\tmin_matching",
        2,
    );
    let mut out = BTreeMap::new();
    for row in rows {
        let floor = row[1].parse().expect("floor is a nonnegative integer");
        assert!(
            out.insert(row[0].clone(), floor).is_none(),
            "duplicate floor: {}",
            row[0]
        );
    }
    let expected: BTreeSet<_> = corpora.iter().map(|c| c.row.as_str()).collect();
    let actual: BTreeSet<_> = out.keys().map(String::as_str).collect();
    assert_eq!(
        actual, expected,
        "floor keys must match the complete corpus index"
    );
    for corpus in corpora {
        assert!(
            out[&corpus.row] <= corpus.inputs,
            "{}: floor exceeds corpus size",
            corpus.row
        );
    }
    out
}

/// Load every indexed input and expectation, even when the language cannot compile.
pub fn fixtures(root: &Path, corpus: &Corpus) -> Vec<Fixture> {
    let directory = root.join(&corpus.directory);
    let mut inputs: Vec<_> = fs::read_dir(&directory)
        .unwrap_or_else(|e| panic!("{}: {e}", directory.display()))
        .map(|e| e.expect("corpus directory entry").path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| corpus.extensions.iter().any(|s| s == ext))
        })
        .collect();
    inputs.sort();
    assert_eq!(
        inputs.len(),
        corpus.inputs,
        "{}: frozen input count changed",
        corpus.row
    );
    inputs
        .into_iter()
        .map(|source| {
            let (expected, expected_digest, malformed) = expectation(root, corpus, &source);
            if corpus.class != "mixed" {
                assert_eq!(
                    malformed,
                    corpus.class == "malformed",
                    "{}: frozen root hasError disagrees with {} row {}",
                    source.display(),
                    corpus.class,
                    corpus.row
                );
            }
            Fixture {
                source,
                expected,
                expected_digest,
                malformed,
            }
        })
        .collect()
}

/// Large dumps use a checked-in fingerprint and optional external exact bytes.
/// The fingerprint is produced by the pinned oracle, never by the engine.
fn expectation(
    root: &Path,
    corpus: &Corpus,
    source: &Path,
) -> (Vec<u8>, Option<(String, usize)>, bool) {
    let dump = source.with_extension("ts2");
    match fs::read(&dump) {
        Ok(bytes) => {
            assert!(
                bytes.starts_with(b"TSDUMP/2\n"),
                "{}: not TSDUMP/2",
                dump.display()
            );
            let malformed = oracle_has_error(&bytes);
            return (bytes, None, malformed);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => panic!("{}: {e}", dump.display()),
    }
    let reference = source.with_extension("ts2.sha256");
    let text =
        fs::read_to_string(&reference).unwrap_or_else(|e| panic!("{}: {e}", reference.display()));
    let cells: Vec<_> = text.trim_end_matches('\n').split('\t').collect();
    assert_eq!(
        cells.len(),
        4,
        "{}: fingerprint columns",
        reference.display()
    );
    assert_eq!(cells[0], "TSDUMP/2-SHA256");
    assert!(
        cells[1].len() == 64
            && cells[1]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    let length = cells[2].parse::<usize>().expect("dump byte count");
    assert!(length > 0 && matches!(cells[3], "clean" | "malformed"));
    let malformed = cells[3] == "malformed";
    let base = std::env::var_os("TA_ENGINE_ORACLE_DIR").map_or_else(
        || PathBuf::from("/private/tmp/ta-engine-oracle"),
        PathBuf::from,
    );
    let relative = source
        .strip_prefix(root.join("corpora"))
        .expect("corpus source under root");
    let external = base.join(relative).with_extension("ts2");
    let bytes = match fs::read(&external) {
        Ok(bytes) => {
            assert_eq!(
                bytes.len(),
                length,
                "{}: oracle dump length",
                external.display()
            );
            assert_eq!(
                oracle_has_error(&bytes),
                malformed,
                "{}: oracle class",
                corpus.row
            );
            #[cfg(feature = "compiler")]
            assert_eq!(
                sha256_hex(&bytes),
                cells[1],
                "{}: oracle digest",
                external.display()
            );
            bytes
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => panic!("{}: {e}", external.display()),
    };
    (bytes, Some((cells[1].to_owned(), length)), malformed)
}

#[cfg(feature = "compiler")]
fn sha256_hex(bytes: &[u8]) -> String {
    tensor_engine::sha256::hex(&tensor_engine::sha256::sha256(bytes))
}

#[cfg(feature = "compiler")]
impl Fixture {
    /// Full byte comparison for inline expectations, SHA-256 for large ones.
    pub fn matches(&self, actual: &[u8]) -> bool {
        match &self.expected_digest {
            Some((digest, length)) => actual.len() == *length && sha256_hex(actual) == *digest,
            None => actual == self.expected,
        }
    }

    /// Exact first-byte diagnostic when full oracle bytes are available.
    pub fn difference(&self, actual: &[u8]) -> String {
        if self.expected.is_empty() {
            let (digest, length) = self
                .expected_digest
                .as_ref()
                .expect("digest-backed fixture");
            format!(
                "oracle {length} bytes sha256={digest}; engine {} bytes sha256={}; full oracle absent (set TA_ENGINE_ORACLE_DIR)",
                actual.len(),
                sha256_hex(actual)
            )
        } else {
            first_diff(&self.expected, actual)
        }
    }
}

/// Every differing row, unabridged, for optional diagnostic files.
pub fn full_diff(want: &[u8], got: &[u8]) -> String {
    let a: Vec<_> = want.split_inclusive(|&b| b == b'\n').collect();
    let b: Vec<_> = got.split_inclusive(|&b| b == b'\n').collect();
    let mut out = String::new();
    for index in 0..a.len().max(b.len()) {
        if a.get(index) == b.get(index) {
            continue;
        }
        let _ = writeln!(out, "@@ row {} @@", index + 1);
        for (prefix, row) in [("-", a.get(index)), ("+", b.get(index))] {
            if let Some(row) = row {
                out.push_str(prefix);
                out.push_str(&String::from_utf8_lossy(row));
                if !row.ends_with(b"\n") {
                    out.push_str("\n\\ No newline at end of dump\n");
                }
            }
        }
    }
    out
}

/// Read only the oracle root's public hasError bit; ERROR spelling is not a proxy.
fn oracle_has_error(dump: &[u8]) -> bool {
    let text = std::str::from_utf8(dump).expect("TSDUMP/2 is UTF-8");
    let root = text.lines().nth(1).expect("TSDUMP/2 has a root row");
    let cells: Vec<_> = root.split('\t').collect();
    assert_eq!(
        cells.len(),
        tensor_engine::dump::TS2_COLUMNS,
        "TSDUMP/2 root column count"
    );
    assert_eq!(cells[0], "0", "TSDUMP/2 root path");
    let has_error = cells[tensor_engine::dump::TS2_HAS_ERROR];
    assert!(matches!(has_error, "+" | "-"), "TSDUMP/2 hasError flag");
    has_error == "+"
}

/// Select diagnostics with `all`, `1`, a row/language, a stem, or `language/stem`.
pub fn show_diff(language: &str, path: &Path) -> bool {
    let Ok(request) = std::env::var("TA_ENGINE_PARITY_DIFF") else {
        return false;
    };
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    request == "all"
        || request == "1"
        || request == language
        || request == stem
        || request == format!("{language}/{stem}")
}

/// First differing byte and row, without normalizing whitespace or final newlines.
fn first_diff(want: &[u8], got: &[u8]) -> String {
    let byte = want
        .iter()
        .zip(got)
        .position(|(a, b)| a != b)
        .unwrap_or(want.len().min(got.len()));
    let row = want[..byte].split(|&b| b == b'\n').count() - 1;
    let display_row = |dump: &[u8]| {
        dump.split(|&b| b == b'\n').nth(row).map_or_else(
            || "<EOF>".to_owned(),
            |r| format!("{:?}", String::from_utf8_lossy(r)),
        )
    };
    format!(
        "byte {byte}, row {} (oracle {} bytes, engine {} bytes)\n  oracle: {}\n  engine: {}",
        row + 1,
        want.len(),
        got.len(),
        display_row(want),
        display_row(got)
    )
}
