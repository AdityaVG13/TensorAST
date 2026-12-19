//! Public trees rendered as TSDUMP/2 and compared with the frozen tree corpus.
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use tensor_syntax::{Language, LanguageSpec, Node, Tree, SPECS};

use super::{checkout_root, lanes, oracle_text::first_diff, parser::try_parser_for};

/// TSDUMP/2: one row per node in preorder with every observable field.
pub(super) fn dump2(tree: &Tree) -> String {
    let mut out = String::from("TSDUMP/2\n");
    let mut stack: Vec<(Node<'_>, String, Option<&str>)> =
        vec![(tree.root_node(), "0".to_owned(), None)];
    while let Some((node, path, field)) = stack.pop() {
        let (start, end) = (node.start_position(), node.end_position());
        let flag = |value: bool| if value { "+" } else { "-" };
        writeln!(
            out,
            "{path}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            node.kind(),
            node.start_byte(),
            node.end_byte(),
            start.row,
            start.column,
            end.row,
            end.column,
            field.unwrap_or("-"),
            if node.is_named() { "n" } else { "a" },
            flag(node.is_extra()),
            flag(node.is_missing()),
            flag(node.is_error()),
            flag(node.has_error()),
            node.child_count(),
        )
        .expect("write");
        for index in (0..node.child_count()).rev() {
            let child = node.child(index).expect("child in range");
            stack.push((
                child,
                format!("{path}.{index}"),
                node.field_name_for_child(index),
            ));
        }
    }
    out
}

/// Root `has_error` column of a frozen TSDUMP/2. A damaged input may still be
/// complete for the reference (ocaml `(*` unterminated at EOF is one comment).
fn oracle_has_error(dump: &str) -> bool {
    dump.lines()
        .nth(1)
        .and_then(|row| row.split('\t').nth(tensor_engine::dump::TS2_HAS_ERROR))
        .is_some_and(|flag| flag == "+")
}

/// `corpora/engine-<name>-v1` holds valid inputs and `-malformed-v1` damaged
/// ones; each `FILE.<ext>` has its frozen oracle dump `FILE.ts2`. The error
/// flag follows the oracle, not the directory: a "valid" kotlin file can hold a
/// reference ERROR (comments.kt), a damaged ocaml file can be complete.
struct CorpusBucket {
    lang: &'static str,
    suffix: &'static str,
    total: usize,
}

struct CorpusJob {
    spec: &'static LanguageSpec,
    bucket_idx: usize,
    corpus_path: PathBuf,
    bytes: u64,
}

fn collect_frozen_corpus_jobs() -> (Vec<CorpusBucket>, Vec<CorpusJob>, Vec<String>) {
    let mut pre_failures = Vec::new();
    let mut buckets = Vec::new();
    let mut jobs = Vec::new();
    for spec in SPECS {
        if super::is_extended_tier(spec.name)
            && !checkout_root()
                .join(format!("corpora/engine-{}-v1", spec.name))
                .is_dir()
        {
            continue;
        }
        if try_parser_for(&Language::build(spec)).is_err() {
            pre_failures.push(format!("{}: no loadable language file", spec.name));
            continue;
        }
        let mut seen = 0;
        for suffix in ["v1", "malformed-v1"] {
            let dir = checkout_root().join(format!("corpora/engine-{}-{suffix}", spec.name));
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut inputs: Vec<PathBuf> = entries
                .map(|e| e.expect("entry").path())
                .filter(|p| {
                    p.with_extension("ts2").is_file() && p.extension().is_some_and(|e| e != "ts2")
                })
                .collect();
            inputs.sort();
            let bucket_idx = buckets.len();
            buckets.push(CorpusBucket {
                lang: spec.name,
                suffix,
                total: inputs.len(),
            });
            for corpus_path in inputs {
                seen += 1;
                let bytes = std::fs::metadata(&corpus_path).map_or(0, |m| m.len());
                jobs.push(CorpusJob {
                    spec,
                    bucket_idx,
                    corpus_path,
                    bytes,
                });
            }
        }
        if seen == 0 {
            pre_failures.push(format!(
                "{}: no frozen corpus under corpora/engine-{}-v1",
                spec.name, spec.name
            ));
        }
    }
    // Longest-job-first scheduling keeps large malformed inputs off the parallel tail.
    jobs.sort_by_key(|job| std::cmp::Reverse(job.bytes));
    (buckets, jobs, pre_failures)
}

fn verify_frozen_corpus_job(job: &CorpusJob, pass_counts: &[AtomicUsize]) -> lanes::Lane {
    let mut lane = lanes::Lane::default();
    let mut parser =
        try_parser_for(&Language::build(job.spec)).expect("checked loadable language file");
    let src = std::fs::read_to_string(&job.corpus_path).expect("UTF-8 input");
    let want = std::fs::read_to_string(job.corpus_path.with_extension("ts2")).expect("ts2");
    let Some(tree) = parser.parse(&src, None) else {
        lane.failures
            .push(format!("{}: parse refused", job.corpus_path.display()));
        return lane;
    };
    let got = dump2(&tree);
    if got != want {
        lane.failures.push(format!(
            "{}: {}",
            job.corpus_path.display(),
            first_diff(&want, &got)
        ));
    } else if tree.has_error() != oracle_has_error(&want) {
        lane.failures.push(format!(
            "{}: error flag {}",
            job.corpus_path.display(),
            tree.has_error()
        ));
    } else {
        pass_counts[job.bucket_idx].fetch_add(1, Ordering::Relaxed);
    }
    lane
}

#[test]
fn every_roster_corpus_matches_the_frozen_oracle() {
    let (buckets, jobs, mut failures) = collect_frozen_corpus_jobs();
    let pass_counts: Vec<AtomicUsize> = (0..buckets.len()).map(|_| AtomicUsize::new(0)).collect();
    let (_, mut job_failures) = lanes::run(
        &jobs,
        |job| job.corpus_path.display().to_string(),
        |job| verify_frozen_corpus_job(job, &pass_counts),
    );
    failures.append(&mut job_failures);

    let mut report = String::new();
    for (bucket, count) in buckets.iter().zip(&pass_counts) {
        writeln!(
            report,
            "{} {} {}/{}",
            bucket.lang,
            bucket.suffix,
            count.load(Ordering::Relaxed),
            bucket.total
        )
        .expect("write");
    }

    assert!(
        failures.is_empty(),
        "{report}\n{} divergences:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
