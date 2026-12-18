use crate::support::{lang_cache, par};
use std::fs;
use std::path::{Path, PathBuf};
use tensor_engine::Language;
use tensor_engine::control::Invocation;
use tensor_engine::dump::dump2;
use tensor_engine::parse::{parse, parse_with_control};
use tensor_engine::query::{Query, QueryCursor};

struct RepoCase {
    dir: &'static str,
    packs: usize,
    corpora: &'static [&'static str],
    exts: &'static [&'static str],
    damaged: &'static [&'static [u8]],
    lazy_plans: bool,
}

const PYTHON_DAMAGED: &[&[u8]] = &[
    b"match x:\n    case _:\n        f(()\n        ...\n    case x:\n        g()\n",
    b"def f():\n    if x:\n        a = (\n    b\nc\n",
    b"class A:\n    def f(self):\n        return [\n\nx = 1\n",
    b"if a:\n  b\n    c\n d\ne\n",
    b"def g():\n    s = \"open\n    return s\n",
];

const CASES: &[RepoCase] = &[
    RepoCase {
        dir: "json",
        packs: 1,
        corpora: &["engine-json-v1", "engine-json-malformed-v1"],
        exts: &["json"],
        damaged: &[],
        lazy_plans: false,
    },
    RepoCase {
        dir: "css",
        packs: 2,
        corpora: &["engine-css-v1", "engine-css-malformed-v1"],
        exts: &["css"],
        damaged: &[],
        lazy_plans: false,
    },
    RepoCase {
        dir: "hcl",
        packs: 2,
        corpora: &["engine-hcl-v1", "engine-hcl-malformed-v1"],
        exts: &["hcl"],
        damaged: &[],
        lazy_plans: false,
    },
    RepoCase {
        dir: "python",
        packs: 2,
        corpora: &["engine-python-malformed-v1", "kernel-python-heldout-v1"],
        exts: &["py", "pyi"],
        damaged: PYTHON_DAMAGED,
        lazy_plans: true,
    },
    RepoCase {
        dir: "python/v0.20.4",
        packs: 2,
        corpora: &[
            "engine-python_v0_20_4-v1",
            "engine-python_v0_20_4-malformed-v1",
        ],
        exts: &["py"],
        damaged: PYTHON_DAMAGED,
        lazy_plans: true,
    },
];

fn sorted_files(dir: &Path, keep: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("read {}: {err}", dir.display()))
        .map(|entry| {
            entry
                .unwrap_or_else(|err| panic!("read entry of {}: {err}", dir.display()))
                .path()
        })
        .filter(|path| keep(path))
        .collect();
    files.sort();
    files
}

fn query_packs(dir: &Path, expected: usize) -> Vec<PathBuf> {
    if expected == 0 {
        match fs::metadata(dir) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(err) => panic!("stat {}: {err}", dir.display()),
            Ok(_) => panic!("{} has unexpected query packs", dir.display()),
        }
    }
    let packs = sorted_files(dir, |path| path.extension().is_some_and(|ext| ext == "scm"));
    assert_eq!(packs.len(), expected, "{} query packs", dir.display());
    packs
}

fn capture_rows(language: &Language, query: &Query, source: &[u8]) -> Vec<String> {
    let tree = parse(language, source);
    QueryCursor::new()
        .captures(query, tree.root(), source)
        .iter()
        .map(|(matched, capture)| {
            let capture = &matched.captures[*capture];
            format!(
                "{} {} {} {}..{}",
                matched.pattern_index,
                query.capture_names()[capture.index as usize],
                capture.node.kind(),
                capture.node.start_byte(),
                capture.node.end_byte()
            )
        })
        .collect()
}

fn controlled_dump(language: &Language, source: &[u8]) -> String {
    let tree = parse_with_control(language, source, &[], None, &Invocation::unlimited())
        .expect("controlled parse succeeds");
    dump2(&tree)
}

fn query_error(language: &Language) -> Option<String> {
    Query::new(language, "(no_such_node) @x")
        .err()
        .map(|err| err.to_string())
}

/// Real in-memory compiler output against its untouched wire-loaded twin on full repo
/// grammars small enough to compile on every run: metadata, parse trees (whole and
/// truncated inputs, error and dedent recovery), controlled parses, query packs and
/// query errors must all agree. Python's declared conflicts give the twin lazy wire
/// plans, each decoded on its first use by these parses.
#[test]
fn repo_compiler_output_behaves_like_its_wire_twin() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    par::map(CASES, |case| {
        let name = case.dir;
        let mut compiled = (*lang_cache::live_repo_compiled(name)).clone();
        let packs = query_packs(&root.join("grammars").join(name).join("queries"), case.packs);
        for pack in &packs {
            let stem = pack.file_stem().and_then(|stem| stem.to_str()).unwrap();
            let text = fs::read_to_string(pack).unwrap();
            compiled.add_query_pack(stem, &text).expect(stem);
        }
        let loaded = lang_cache::wire_twin(&compiled, &compiled.to_bytes());
        if case.lazy_plans {
            assert!(!compiled.deferred.is_empty(), "{name} deferred plans");
            assert!(
                format!("{:?}", loaded.deferred).contains("wire: Some(WirePlans"),
                "{name} twin keeps lazy wire plans"
            );
        }
        let names: Vec<&str> = compiled.queries.names().collect();
        assert_eq!(names.len(), case.packs, "{name} query packs");
        assert!(query_error(&compiled).is_some(), "{name} query error");
        assert_eq!(
            query_error(&loaded),
            query_error(&compiled),
            "{name} query error"
        );
        let mut sources: Vec<(String, Vec<u8>)> = Vec::new();
        for corpus in case.corpora {
            let files = sorted_files(&root.join("corpora").join(corpus), |path| {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| case.exts.contains(&ext))
            });
            assert!(!files.is_empty(), "{name} corpus {corpus}");
            for path in files {
                let full = fs::read(&path).unwrap();
                let half = full[..full.len() / 2].to_vec();
                let label = path.display().to_string();
                sources.push((format!("{label} [..{}]", half.len()), half));
                sources.push((label, full));
            }
        }
        for (index, damaged) in case.damaged.iter().enumerate() {
            sources.push((format!("{name} damaged {index}"), damaged.to_vec()));
        }
        let counts = par::map(&sources, |(label, source)| {
            let twin_tree = parse(&loaded, source);
            let tree = parse(&compiled, source);
            let dump = dump2(&tree);
            assert_eq!(dump2(&twin_tree), dump, "{label}");
            assert_eq!(controlled_dump(&loaded, source), dump, "{label} controlled");
            assert_eq!(controlled_dump(&compiled, source), dump, "{label} controlled");
            let mut captures = 0;
            for pack in &names {
                let compiled_query = compiled.query_pack(pack).unwrap().expect(pack);
                let loaded_query = loaded.query_pack(pack).unwrap().expect(pack);
                let rows = capture_rows(&compiled, &compiled_query, source);
                let twin = capture_rows(&loaded, &loaded_query, source);
                assert_eq!(twin, rows, "{label} {pack}");
                captures += rows.len();
            }
            (usize::from(tree.root().has_error()), captures)
        });
        let recovered: usize = counts.iter().map(|&(recovered, _)| recovered).sum();
        let captures: usize = counts.iter().map(|&(_, captures)| captures).sum();
        assert!(case.packs == 0 || captures > 0, "{name} queries capture nothing");
        assert!(recovered > 0, "{name} exercises no error recovery");
    });
}

const CALLER_RECOVERY_GRAMMAR: &str = r#"{
    "name": "caller_recovery_wire",
    "extras": [],
    "conflicts": [["branch_a_gate", "branch_b_close", "branch_c_other"]],
    "externals": [
        {"type": "SYMBOL", "name": "ext_close"},
        {"type": "SYMBOL", "name": "ext_gate"}
    ],
    "rules": {
        "root": {"type": "CHOICE", "members": [
            {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "branch_a_gate"},
                {"type": "STRING", "value": "x"},
                {"type": "SYMBOL", "name": "ext_gate"},
                {"type": "STRING", "value": "2"}
            ]},
            {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "branch_b_close"},
                {"type": "STRING", "value": "x"},
                {"type": "SYMBOL", "name": "ext_close"},
                {"type": "STRING", "value": "1"}
            ]},
            {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "branch_c_other"},
                {"type": "STRING", "value": "x"},
                {"type": "STRING", "value": "z"}
            ]},
            {"type": "SYMBOL", "name": "inner_accept"}
        ]},
        "branch_a_gate": {"type": "STRING", "value": "("},
        "branch_b_close": {"type": "STRING", "value": "("},
        "branch_c_other": {"type": "STRING", "value": "("},
        "inner_accept": {"type": "SEQ", "members": [
            {"type": "STRING", "value": "{"},
            {"type": "CHOICE", "members": [
                {"type": "SYMBOL", "name": "ext_gate"},
                {"type": "SYMBOL", "name": "ext_close"}
            ]},
            {"type": "STRING", "value": "}"}
        ]}
    }
}"#;

const CALLER_RECOVERY_SCANNER: &str = r##"{
    "version": 1,
    "selection": "first",
    "tokens": [
        {"external": "ext_gate", "primitive": "pattern", "pattern": "@"},
        {"external": "ext_close", "primitive": "pattern", "pattern": "#"},
        {
            "external": "ext_close",
            "primitive": "pattern",
            "pattern": "!",
            "recovery": true,
            "context": {"recovery_from_caller": true},
            "guard": {"if_valid": ["ext_gate"]}
        }
    ]
}"##;

/// Real in-memory compiler output vs its wire-loaded twin for a caller-dependent
/// external recovery scanner (`context.recovery_from_caller: true`).
///
/// On `b"(x!1"`, after shifting `(` and hitting the 3-way reduce/reduce conflict on `x`,
/// the deferred decision runner probes `branch_a_gate` first (`S_gate`, `ext_gate` valid)
/// at `pos = 2` (`'!'`), matching `!` as `ext_close (2..3)` via `recovery_from_caller`
/// and eliminating `branch_a_gate`. It then probes `branch_b_close` (`S_close`,
/// `ext_close` valid, `ext_gate` invalid) at the same cursor with identical `ext_flags`:
/// with `receiver_recovery == true`, `S_close` misses the cache (`M_close != M_gate`),
/// sees no match, and yields `branch_c_other`; if `langfile::decode` drops
/// `receiver_recovery` to `false`, `S_close` hits `S_gate`'s cached `ext_close (2..3)`
/// and selects `branch_b_close` instead, diverging loudly from the compiled owner.
#[test]
fn caller_dependent_recovery_scanner_matches_wire_twin() {
    let (compiled, loaded) =
        lang_cache::compile_pair(CALLER_RECOVERY_GRAMMAR, Some(CALLER_RECOVERY_SCANNER));
    assert!(
        !compiled.deferred.is_empty(),
        "caller_recovery_wire deferred plans"
    );
    assert!(
        format!("{:?}", loaded.deferred).contains("wire: Some(WirePlans"),
        "caller_recovery_wire twin keeps lazy wire plans"
    );

    for clean in [
        b"(x@2".as_slice(),
        b"(x#1".as_slice(),
        b"(xz".as_slice(),
        b"{#}".as_slice(),
        b"{@}".as_slice(),
    ] {
        let label = std::str::from_utf8(clean).unwrap();
        let compiled_tree = parse(&compiled, clean);
        assert!(!compiled_tree.root().has_error(), "{label} clean baseline");
        let dump = dump2(&compiled_tree);
        assert_eq!(dump2(&parse(&loaded, clean)), dump, "{label} ordinary");
        assert_eq!(
            controlled_dump(&compiled, clean),
            dump,
            "{label} controlled compiled"
        );
        assert_eq!(
            controlled_dump(&loaded, clean),
            dump,
            "{label} controlled loaded"
        );
    }

    let positive = b"{!}";
    let compiled_pos_tree = parse(&compiled, positive);
    let pos_dump = dump2(&compiled_pos_tree);
    assert!(
        pos_dump.contains("\text_close\t1\t2\t"),
        "positive recovery_from_caller matches ! as ext_close (1..2):\n{pos_dump}"
    );
    assert_eq!(
        dump2(&parse(&loaded, positive)),
        pos_dump,
        "positive ordinary"
    );
    assert_eq!(
        controlled_dump(&compiled, positive),
        pos_dump,
        "positive controlled compiled"
    );
    assert_eq!(
        controlled_dump(&loaded, positive),
        pos_dump,
        "positive controlled loaded"
    );

    let iso = b"(x!1";
    let compiled_iso_tree = parse(&compiled, iso);
    assert!(
        compiled_iso_tree.root().has_error(),
        "(x!1 cache isolation exercises error recovery"
    );
    let iso_dump = dump2(&compiled_iso_tree);
    assert!(
        iso_dump.contains("\tbranch_c_other\t0\t1\t"),
        "(x!1 intact owner selects branch_c_other:\n{iso_dump}"
    );
    assert_eq!(dump2(&parse(&loaded, iso)), iso_dump, "(x!1 ordinary");
    assert_eq!(
        controlled_dump(&compiled, iso),
        iso_dump,
        "(x!1 controlled compiled"
    );
    assert_eq!(
        controlled_dump(&loaded, iso),
        iso_dump,
        "(x!1 controlled loaded"
    );
}
