use super::recovery_gates::assert_fuel_edges;
use super::{compile_pair, dump2, parse, sha256_hex};
use tensor_json::Value;
use std::collections::HashSet;
use std::fmt::Write;
use tensor_engine::parse::parse_with_old_tree;
use tensor_engine::tree::InputEdit;

fn text_array<const N: usize>(value: &Value) -> [String; N] {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

fn shapes(mut visit: impl FnMut(&str, &Value, &str, [usize; 5])) {
    let matrix: Value = tensor_json::from_str(include_str!(
        "../../../../corpora/engine-recovery-v1/transfer.json"
    ))
    .unwrap();
    let axis = |key: &str| matrix[key].as_object().unwrap();
    for (shell, outer) in axis("shells") {
        let [start, gap, next, end] = text_array::<4>(&outer["text"]);
        for (entry, item) in axis("items") {
            let [left, right] = text_array::<2>(&item["text"]);
            for (body, value) in axis("bodies") {
                let mut grammar = matrix["grammar"].clone();
                let mut rules = tensor_json::Map::new();
                for part in [outer, item, value] {
                    rules.extend(part["rules"].as_object().unwrap().clone());
                }
                rules.insert("name".into(), matrix["name"].clone());
                grammar["rules"] = Value::Object(rules);
                let sample = value["text"].as_str().unwrap();
                let unit = format!("{left}{sample}{right}");
                let source = format!("{start}{unit}{gap}{unit}{next}{unit}{end}");
                let first = start.len() + unit.len();
                let second = first + gap.len() + unit.len();
                let offset = unit.find('x').unwrap();
                let sites = [
                    start.len() + offset,
                    first - 1,
                    first + gap.len() + offset,
                    second - 1,
                    second + next.len() + offset,
                ];
                visit(&format!("{shell}/{entry}/{body}"), &grammar, &source, sites);
            }
        }
    }
}

fn mutations(
    clean: &str,
    sites: [usize; 5],
    mut visit: impl FnMut(&str, &str, usize, usize, usize),
) {
    for (site, at) in sites.into_iter().enumerate() {
        let token = &clean[at..=at];
        for (kind, start, end, replacement) in [
            ("delete", at, at + 1, ""),
            (
                "duplicate",
                at + 1,
                at + 1,
                if token == "x" { " x" } else { token },
            ),
            ("closer", at + 1, at + 1, "}"),
            ("truncate", at, clean.len(), ""),
        ] {
            let mut edited = clean.to_owned();
            edited.replace_range(start..end, replacement);
            visit(
                &format!("{kind}{site}"),
                &edited,
                start,
                end,
                start + replacement.len(),
            );
        }
    }
}

fn edit(start: usize, old: usize, new: usize) -> InputEdit {
    let [start, old, new] = [start, old, new].map(|offset| u32::try_from(offset).unwrap());
    InputEdit {
        start_byte: start,
        old_end_byte: old,
        new_end_byte: new,
        start_position: (0, start),
        old_end_position: (0, old),
        new_end_position: (0, new),
    }
}

fn leaf_digest(dump: &str) -> String {
    let mut leaves = String::new();
    for line in dump.lines().skip(1) {
        let cells: Vec<_> = line.split('\t').collect();
        assert_eq!(cells.len(), tensor_engine::dump::TS2_COLUMNS);
        if cells[14] == "0" {
            writeln!(
                leaves,
                "{}\t{}",
                cells[1..8].join("\t"),
                cells[9..14].join("\t")
            )
            .unwrap();
        }
    }
    sha256_hex(&leaves)
}

#[test]
fn recovery_transfers_across_unseen_combinations() {
    let mut pins = include_str!("../../../../corpora/engine-recovery-v1/transfer.tsv")
        .lines()
        .skip(1);
    let mut distinct = HashSet::new();
    let mut inputs = String::new();
    let mut grammars = String::new();
    let mut open = 0;
    let mut matched = 0;
    shapes(|shape, grammar, clean, sites| {
        let grammar = grammar.to_string();
        grammars.push_str(&grammar);
        let (compiled, loaded) = compile_pair(&grammar, None);
        assert!(
            distinct.insert(compiled.to_bytes()),
            "duplicate grammar: {shape}"
        );
        let mut sources = HashSet::new();
        let mut check = |case: &str, text: &str| {
            let row = pins.next().expect("missing reference");
            let [family, op, multi, status, oracle, leaves]: [&str; 6] =
                row.split('\t').collect::<Vec<_>>().try_into().unwrap();
            assert_eq!((family, op), (shape, case));
            assert!(matches!(multi, "0" | "1"));
            assert!(sources.insert(text.to_owned()), "duplicate input: {row}");
            writeln!(inputs, "{shape}\t{case}\t{text}").unwrap();
            let bytes = text.as_bytes();
            let tree = parse(&loaded, bytes);
            assert_eq!(tree.root().has_error(), case != "clean", "{row}");
            let actual = dump2(&tree);
            let digest = sha256_hex(&actual);
            if status == "open" {
                assert_ne!(case, "clean");
                assert_ne!(leaves, "-");
                open += 1;
            } else {
                assert!(matches!(status, "pass" | "gain"));
                assert_eq!(digest, oracle, "{shape} {case}: {text:?}\n{actual}");
            }
            if leaves != "-" {
                assert_eq!(leaf_digest(&actual), leaves, "{row}\n{actual}");
            }
            matched += usize::from(digest == oracle);
            assert_eq!(dump2(&parse(&compiled, bytes)), actual, "{row}");
            for lang in [&compiled, &loaded] {
                assert_fuel_edges(lang, bytes, &actual);
            }
            (tree, actual)
        };
        let (start_tree, start_dump) = check("clean", clean);
        mutations(clean, sites, |case, text, start, old, new| {
            let (_, fresh) = check(case, text);
            let mut tree = start_tree.clone();
            tree.edit(&edit(start, old, new));
            let mut changed = parse_with_old_tree(&loaded, text.as_bytes(), Some(&tree));
            assert_eq!(dump2(&changed), fresh, "edit {shape} {case}: {text:?}");
            changed.edit(&edit(start, new, old));
            let restored = parse_with_old_tree(&loaded, clean.as_bytes(), Some(&changed));
            assert_eq!(
                dump2(&restored),
                start_dump,
                "undo {shape} {case}: {text:?}"
            );
        });
        assert_eq!(sources.len(), 21);
    });
    assert!(pins.next().is_none());
    assert_eq!(distinct.len(), 100);
    assert_eq!(open, 27);
    inputs.push_str(&grammars);
    assert_eq!(
        sha256_hex(&inputs),
        "f8bf60591f45af781b949b0aa5a15f4c2227b6c998344bfec3a6f7455ccf79ca",
        "the frozen inputs or grammar combinations changed"
    );
    println!(
        "Recovery transfer: {} / 2000 mutations matched, 100 clean",
        matched - distinct.len()
    );
}
