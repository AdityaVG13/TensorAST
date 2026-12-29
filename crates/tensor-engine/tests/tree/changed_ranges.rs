//! `Tree::changed_ranges` rows pinned against the tree-sitter 0.25.10 runtime
//! (`ts_tree_get_changed_ranges`) on parsers generated from the grammars below
//! by the 0.25.10 CLI: parse, edit, reparse with the edited tree, compare.

use super::edited_clone;
use crate::support::lang_cache::compile_pair;
use tensor_json::{json, Value};
use tensor_engine::control::Invocation;
use tensor_engine::dump::dump2;
use tensor_engine::parse::{parse, parse_with_old_tree};

type Expected = &'static [(u32, u32, (u32, u32), (u32, u32))];

fn lists() -> Value {
    json!({
        "name": "i13_lists",
        "extras": [{"type": "PATTERN", "value": "\\s"}],
        "rules": {
            "source": {"type": "REPEAT", "content": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "_item"},
                {"type": "CHOICE", "members": [{"type": "SYMBOL", "name": "_sep"}, {"type": "BLANK"}]}]}},
            "_item": {"type": "CHOICE", "members": [
                {"type": "SYMBOL", "name": "call"}, {"type": "SYMBOL", "name": "group"},
                {"type": "SYMBOL", "name": "word"}, {"type": "SYMBOL", "name": "num"}]},
            "call": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "word"}, {"type": "STRING", "value": "("},
                {"type": "CHOICE", "members": [{"type": "SEQ", "members": [
                    {"type": "SYMBOL", "name": "_item"},
                    {"type": "REPEAT", "content": {"type": "SEQ", "members": [
                        {"type": "STRING", "value": ","}, {"type": "SYMBOL", "name": "_item"}]}}]},
                    {"type": "BLANK"}]},
                {"type": "STRING", "value": ")"}]},
            "group": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "["},
                {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "_item"}},
                {"type": "STRING", "value": "]"}]},
            "word": {"type": "PATTERN", "value": "[a-z]+"},
            "num": {"type": "PATTERN", "value": "[0-9]+"},
            "_sep": {"type": "PATTERN", "value": ";"}
        }
    })
}

fn pairs() -> Value {
    json!({
        "name": "i13_pairs",
        "extras": [{"type": "PATTERN", "value": "\\s"}],
        "rules": {
            "source": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "pair"}},
            "pair": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "key"}, {"type": "SYMBOL", "name": "_colon"},
                {"type": "SYMBOL", "name": "_value"},
                {"type": "CHOICE", "members": [{"type": "SYMBOL", "name": "_semi"}, {"type": "BLANK"}]}]},
            "_value": {"type": "CHOICE", "members": [
                {"type": "SYMBOL", "name": "num"}, {"type": "SYMBOL", "name": "list"}]},
            "list": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "["},
                {"type": "CHOICE", "members": [{"type": "SEQ", "members": [
                    {"type": "SYMBOL", "name": "_value"},
                    {"type": "REPEAT", "content": {"type": "SEQ", "members": [
                        {"type": "STRING", "value": ","}, {"type": "SYMBOL", "name": "_value"}]}}]},
                    {"type": "BLANK"}]},
                {"type": "STRING", "value": "]"}]},
            "key": {"type": "PATTERN", "value": "[a-z]+"},
            "num": {"type": "PATTERN", "value": "[0-9]+"},
            "_colon": {"type": "PATTERN", "value": ":"},
            "_semi": {"type": "PATTERN", "value": ";"}
        }
    })
}

fn extras() -> Value {
    json!({
        "name": "i13_extras",
        "extras": [
            {"type": "PATTERN", "value": "\\s"},
            {"type": "SYMBOL", "name": "_bang"}, {"type": "SYMBOL", "name": "_tilde"}],
        "rules": {
            "source": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "block"}},
            "block": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "{"},
                {"type": "CHOICE", "members": [
                    {"type": "ALIAS", "content": {"type": "SYMBOL", "name": "_items"},
                        "named": true, "value": "content"},
                    {"type": "BLANK"}]},
                {"type": "STRING", "value": "}"}]},
            "_items": {"type": "REPEAT1", "content": {"type": "SYMBOL", "name": "word"}},
            "word": {"type": "PATTERN", "value": "[a-z]+"},
            "_bang": {"type": "PATTERN", "value": "!"},
            "_tilde": {"type": "PATTERN", "value": "~"}
        }
    })
}

fn visible_extras() -> Value {
    json!({
        "name": "i13_visible_extras",
        "extras": [
            {"type": "PATTERN", "value": "\\s"},
            {"type": "SYMBOL", "name": "bang"}, {"type": "SYMBOL", "name": "tilde"}],
        "rules": {
            "source": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "block"}},
            "block": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "{"},
                {"type": "CHOICE", "members": [
                    {"type": "ALIAS", "content": {"type": "SYMBOL", "name": "_items"},
                        "named": true, "value": "content"},
                    {"type": "BLANK"}]},
                {"type": "STRING", "value": "}"}]},
            "_items": {"type": "REPEAT1", "content": {"type": "SYMBOL", "name": "word"}},
            "word": {"type": "PATTERN", "value": "[a-z]+"},
            "bang": {"type": "PATTERN", "value": "!"},
            "tilde": {"type": "PATTERN", "value": "~"}
        }
    })
}

fn assert_reference_ranges(grammar: &Value, cases: &[(&str, &str, u32, u32, &str, Expected)]) {
    let (compiled, loaded) = compile_pair(&grammar.to_string(), None);
    for language in [&compiled, &loaded] {
        for &(label, source, start, end, replacement, expected) in cases {
            let old = parse(language, source.as_bytes());
            let (edited, changed) =
                edited_clone(&old, source.as_bytes(), start, end, replacement.as_bytes());
            let new = parse_with_old_tree(language, &changed, Some(&edited));
            assert_eq!(dump2(&new), dump2(&parse(language, &changed)), "{label}");
            let collect = |ranges: &mut dyn Iterator<Item = tensor_engine::tree::Range>| {
                ranges
                    .map(|r| (r.start_byte, r.end_byte, r.start_point, r.end_point))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                collect(&mut edited.changed_ranges(&new)),
                expected,
                "{label}"
            );
            assert!(
                edited
                    .changed_ranges_with_control(&new, &Invocation::new(0))
                    .is_err(),
                "{label}"
            );
            for fuel in [1, 2, 4, 8, 16, 64, 256] {
                if let Ok(mut ranges) =
                    edited.changed_ranges_with_control(&new, &Invocation::new(fuel))
                {
                    assert_eq!(collect(&mut ranges), expected, "{label} fuel {fuel}");
                }
            }
        }
    }
}

#[test]
fn changed_ranges_report_original_points() {
    let (compiled, loaded) = compile_pair(&lists().to_string(), None);
    for language in [&compiled, &loaded] {
        let tree = parse(language, b"a\nb");
        let mut stop = |p: &tensor_engine::control::Progress| p.byte != 3;
        let permission = Invocation::unlimited().with_progress(&mut stop);
        let failure = tree
            .changed_ranges_with_control(&tree, &permission)
            .err()
            .expect("refused at EOF");
        assert_eq!((failure.byte, failure.point), (3, (1, 1)));
    }
}

#[test]
fn changed_ranges_follow_hidden_separators_and_padding_like_the_reference() {
    assert_reference_ranges(
        &lists(),
        &[
            (
                "a separator splitting a word changes the separator and the new word",
                "foo  \n",
                1,
                1,
                ";",
                &[(1, 4, (0, 1), (0, 4))],
            ),
            (
                "a resynchronized suffix after a shortened item stays unchanged",
                "a\na \n (   )\nab ",
                1,
                4,
                "",
                &[(0, 1, (0, 0), (0, 1))],
            ),
            (
                "a deleted closer changes only the padding left in its place",
                "ab ; \n [ \n [ab]\n]\n   [[  \n] [\n1\n] \n ] \n \n",
                26,
                29,
                "",
                &[(26, 27, (5, 0), (6, 0))],
            ),
        ],
    );
    assert_reference_ranges(
        &pairs(),
        &[
            (
                "a hidden colon ends the change where both trees resynchronize",
                "ab:[\n22]x:1;\n",
                8,
                10,
                "1",
                &[(8, 10, (1, 3), (1, 5))],
            ),
            (
                "a deletion that reparses to the same shape reports no change",
                "a :[ 7, \n [  ]] \n x\n:7foo: \n 1 \n",
                19,
                22,
                "",
                &[],
            ),
        ],
    );
}

#[test]
fn changed_ranges_see_a_hidden_extra_before_an_aliased_child_like_the_reference() {
    assert_reference_ranges(
        &extras(),
        &[
            (
                "a swapped extra in front of an aliased child changes",
                "{!ab}\n",
                1,
                2,
                "~",
                &[(1, 2, (0, 1), (0, 2))],
            ),
            (
                "an extra losing its aliased sibling changes",
                "{!ab}\n",
                2,
                4,
                "",
                &[(1, 2, (0, 1), (0, 2))],
            ),
            (
                "a padded extra in a later block changes after its padding",
                "{ab}\n{ !cd}\n",
                7,
                8,
                "~",
                &[(7, 8, (1, 2), (1, 3))],
            ),
            (
                "a swapped extra in front of a plain closer does not change",
                "{!}\n",
                1,
                2,
                "~",
                &[],
            ),
            (
                "a swapped extra after the aliased child does not change",
                "{ab!}\n",
                3,
                4,
                "~",
                &[],
            ),
        ],
    );
}

#[test]
fn changed_ranges_see_a_visible_extra_before_an_aliased_child_like_the_reference() {
    assert_reference_ranges(
        &visible_extras(),
        &[
            (
                "a visible extra losing its aliased sibling changes",
                "{!ab}\n",
                2,
                4,
                "",
                &[(1, 2, (0, 1), (0, 2))],
            ),
            (
                "a visible extra gaining an aliased sibling changes with it",
                "{!}\n",
                2,
                2,
                "ab",
                &[(1, 4, (0, 1), (0, 4))],
            ),
            (
                "a padded visible extra in a later block changes",
                "{ab}\n{ !cd}\n",
                8,
                10,
                "",
                &[(7, 8, (1, 2), (1, 3))],
            ),
            (
                "a visible extra keeping its aliased sibling does not change",
                "{!ab}\n",
                2,
                4,
                "cd",
                &[],
            ),
        ],
    );
}

#[test]
fn changed_ranges_charge_included_boundaries_even_for_one_token() {
    use tensor_engine::control::{Phase, Progress, RefusalKind};
    use tensor_engine::parse::parse_with_ranges;

    let grammar = r#"{
        "name": "range_work",
        "rules": {"source": {"type":"PATTERN","value":"[a-z]+"}}
    }"#;
    let (compiled, loaded) = compile_pair(grammar, None);
    let source = [b'a'; 511];
    let windows: Vec<_> = (0..511)
        .step_by(2)
        .map(|i| super::range(i, i + 1, 0, i, 0, i + 1))
        .collect();

    for language in [&compiled, &loaded] {
        let whole = parse(language, &source);
        let split = parse_with_ranges(language, &source, &windows).unwrap();
        assert_eq!(split.included_ranges(), windows);
        assert_eq!(dump2(&whole), dump2(&split));
        let small = Invocation::new(64);
        assert!(whole.changed_ranges_with_control(&whole, &small).is_ok());
        for (old, new) in [(&whole, &split), (&split, &whole)] {
            let limited = Invocation::new(64);
            let Err(failure) = old.changed_ranges_with_control(new, &limited) else {
                panic!("a small tree does not imply a small window comparison");
            };
            assert_eq!(failure.kind, RefusalKind::Fuel);
            assert_eq!(failure.phase, Phase::Reconcile);

            let mut stop = |progress: &Progress| progress.work < 256;
            let interrupted = Invocation::unlimited().with_progress(&mut stop);
            let Err(failure) = old.changed_ranges_with_control(new, &interrupted) else {
                panic!("a callback can interrupt the boundary scan");
            };
            assert_eq!(failure.kind, RefusalKind::Callback);
            assert_eq!(failure.phase, Phase::Reconcile);

            let permitted = Invocation::new(4_096);
            let ranges = old.changed_ranges_with_control(new, &permitted).unwrap();
            assert!(ranges.eq(old.changed_ranges(new)));
            assert!(permitted.work() >= windows.len() as u64);
        }
    }
}
