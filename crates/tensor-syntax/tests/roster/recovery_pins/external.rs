use super::{checkout_root, dump2, try_parser_for};
use std::path::PathBuf;
use tensor_digest::{hex, sha256};
use tensor_engine::{CompileLimits, grammar::Generator};
use tensor_syntax::{InputEdit, Language, Parser, Point, Tree};

fn reparse(
    parser: &mut Parser,
    mut tree: Tree,
    start: usize,
    old: &str,
    new: &str,
    tail: usize,
) -> Tree {
    let point = |s: &str| {
        Point::new(
            s.matches('\n').count(),
            s.rsplit('\n').next().unwrap().len(),
        )
    };
    tree.edit(&InputEdit {
        start_byte: start,
        old_end_byte: old.len() - tail,
        new_end_byte: new.len() - tail,
        start_position: point(&old[..start]),
        old_end_position: point(&old[..old.len() - tail]),
        new_end_position: point(&new[..new.len() - tail]),
    });
    parser
        .parse(new, Some(&tree))
        .expect("reparse supplied grammar")
}

#[test]
#[ignore = "requires TA_GRAMMAR_CACHE with the pinned external grammar specifications"]
fn external_grammar_transfer() {
    replay("external-10.tsv", 10, [232, 237]);
}

#[test]
#[ignore = "requires TA_GRAMMAR_CACHE with the pinned extension specifications"]
fn extended_grammar_transfer() {
    replay("external-90.tsv", 90, [2131, 2147]);
}

fn replay(file: &str, grammars: usize, expected_matches: [usize; 2]) {
    let cache = PathBuf::from(std::env::var_os("TA_GRAMMAR_CACHE").expect("set TA_GRAMMAR_CACHE"));
    let fixture = std::fs::read_to_string(
        checkout_root()
            .join("corpora/engine-recovery-v1")
            .join(file),
    )
    .unwrap();
    let rows: Vec<_> = fixture
        .lines()
        .skip(1)
        .map(|line| {
            let cells: [&str; 12] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            cells
        })
        .collect();
    assert_eq!(rows.len(), grammars * 5);
    let mut counts = [[0; 5]; 2];
    let mut required = [0; 2];
    let mut seen = std::collections::HashSet::new();
    for samples in rows.as_chunks::<5>().0 {
        let package = samples[0][0];
        assert!(seen.insert(package), "duplicate recipe: {package}");
        let path = cache.join(package).join("src/grammar.json");
        let grammar =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let digest = hex(&sha256(grammar.as_bytes()));
        assert_eq!(digest, samples[0][1], "{package}: wrong grammar revision");
        for (index, target) in [None, Some(Generator::Current)].into_iter().enumerate() {
            let compiled = match target {
                None => tensor_engine::compile_grammar_json(&grammar, None),
                Some(generator) => generator
                    .compile(&grammar, None, CompileLimits::default())
                    .map(|(language, _)| language),
            }
            .unwrap_or_else(|e| panic!("{package} {target:?}: {e}"));
            let language = Language::from_bytes(&compiled.to_bytes()).unwrap();
            let mut parser = try_parser_for(&language).unwrap();
            for mut sample in samples.iter().copied() {
                assert_eq!((sample[0], sample[1]), (package, digest.as_str()));
                if let Some((inferred, current)) = sample[5].split_once('/') {
                    sample[5] = [inferred, current][index];
                }
                required[index] += check_sample(&mut parser, sample, &mut counts[index]);
            }
        }
    }
    assert_eq!(required, expected_matches);
    for (target, totals) in ["inferred", "current"].into_iter().zip(counts) {
        println!(
            "{file} {target} (base, delete, duplicate, closer, truncate), each /{}: {totals:?}",
            rows.len()
        );
    }
}

fn check_sample(parser: &mut Parser, sample: [&str; 12], counts: &mut [usize; 5]) -> usize {
    let [package, _, prefix, token, suffix, floor, flags, hashes @ ..] = sample;
    let mut required = 0;
    for bits in [floor, flags] {
        assert_eq!(bits.len(), 5);
        assert!(bits.bytes().all(|b| matches!(b, b'0' | b'1')));
    }
    let prefix = prefix.replace('↵', "\n");
    let suffix = suffix.replace('↵', "\n");
    let text = format!("{prefix}{token}{suffix}\n");
    let original = parser.parse(&text, None).unwrap();
    let before = dump2(&original);
    let gap = if token.starts_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '#') {
        " "
    } else {
        ""
    };
    let closer = if token == ")" { "]" } else { ")" };
    let tail = suffix.len() + 1;
    let after = prefix.len() + token.len();
    let cases = [
        (text.clone(), 0, 0),
        (format!("{prefix}{suffix}\n"), prefix.len(), tail),
        (
            format!("{prefix}{token}{gap}{token}{suffix}\n"),
            after,
            tail,
        ),
        (format!("{prefix}{token}{closer}{suffix}\n"), after, tail),
        (prefix.clone(), prefix.len(), 0),
    ];
    for (index, ((source, start, tail), expected)) in cases.into_iter().zip(hashes).enumerate() {
        let fresh = parser.parse(&source, None).unwrap();
        let dump = dump2(&fresh);
        let actual = hex(&sha256(dump.as_bytes()));
        counts[index] += usize::from(actual == expected);
        if floor.as_bytes()[index] == b'1' {
            required += 1;
            assert_eq!(actual, expected, "{package}: {source:?}");
            assert_eq!(
                fresh.root_node().has_error(),
                flags.as_bytes()[index] == b'1'
            );
        }
        if index > 0 {
            let changed = reparse(parser, original.clone(), start, &text, &source, tail);
            assert_eq!(dump2(&changed), dump, "{package} edit: {source:?}");
            let restored = reparse(parser, changed, start, &source, &text, tail);
            assert_eq!(dump2(&restored), before, "{package} undo: {source:?}");
        }
    }
    required
}
