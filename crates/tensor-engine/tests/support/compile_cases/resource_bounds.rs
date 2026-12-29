use crate::support::par;
use tensor_engine::{CompileErrorKind, CompileLimits, compile_grammar_json_with_limits, dump::dump2, parse};

pub(super) const GRAMMAR: &str = r#"{"name":"bounded","extras":[],"rules":{
 "source":{"type":"SEQ","members":[{"type":"SYMBOL","name":"word"},{"type":"STRING","value":";"}]},
 "word":{"type":"PATTERN","value":"[a-z]+"}}}"#;
pub(super) const EXPECTED: &str = concat!(
    "TSDUMP/2\n",
    "0\tsource\t0\t2\t0\t0\t0\t2\t-\tn\t-\t-\t-\t-\t2\n",
    "0.0\tword\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
    "0.1\t;\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
);

#[test]
fn complete_compiler_refuses_resources_without_poisoning_retained_languages_or_retry() {
    let limits = CompileLimits::default();
    let (retained, _) = compile_grammar_json_with_limits(GRAMMAR, None, limits).unwrap();
    let retained_tree = parse::parse(&retained, b"a;");
    assert_eq!(dump2(&retained_tree), EXPECTED);
    for exhausted in [
        CompileLimits {
            max_work: 0,
            ..limits
        },
        CompileLimits {
            max_input_bytes: GRAMMAR.len() - 1,
            ..limits
        },
        CompileLimits {
            max_allocation_bytes: 0,
            ..limits
        },
        CompileLimits {
            max_table_cells: 0,
            ..limits
        },
        CompileLimits {
            max_depth: 1,
            ..limits
        },
        CompileLimits {
            max_duration: std::time::Duration::ZERO,
            ..limits
        },
    ] {
        let error = compile_grammar_json_with_limits(GRAMMAR, None, exhausted)
            .expect_err("an exhausted complete compiler call must not publish a Language");
        assert_eq!(error.kind, CompileErrorKind::Resource, "{error}");
        assert_eq!(
            dump2(&retained_tree),
            EXPECTED,
            "a refusal changed an existing tree"
        );
        let (retry, _) = compile_grammar_json_with_limits(GRAMMAR, None, limits)
            .expect("a clean retry does not inherit exhausted state");
        assert_eq!(dump2(&parse::parse(&retry, b"a;")), EXPECTED);
    }
    let unsupported = compile_grammar_json_with_limits(
        r#"{"name":"invalid","rules":{"source":{"type":"NOPE"}}}"#,
        None,
        limits,
    )
    .unwrap_err();
    assert_eq!(unsupported.kind, CompileErrorKind::Unsupported);
    // The retained result must remain a complete usable prepared artifact.
    let bytes = retained.to_bytes();
    let loaded = tensor_engine::Language::from_bytes(&bytes).expect("load complete language file");
    assert_eq!(dump2(&parse::parse(&loaded, b"a;")), EXPECTED);
}

#[test]
fn each_pipeline_stage_obeys_the_same_call_permission() {
    let limits = CompileLimits::default();
    for (index, stage) in tensor_engine::compile::control::STAGES.iter().enumerate() {
        let mut exhausted = limits;
        exhausted.max_stage_work[index] = 0;
        let error = compile_grammar_json_with_limits(GRAMMAR, None, exhausted)
            .expect_err("no stage may reset or bypass its caller's permission");
        assert_eq!(error.kind, CompileErrorKind::Resource, "{error}");
        assert_eq!(error.stage, *stage, "{error}");
    }
    let mut tight_load = limits;
    // Enough for budget.input + parse_json's raw-byte work charge, fewer than GRAMMAR's JSON value count.
    tight_load.max_stage_work[0] = GRAMMAR.len() * 2 + 2;
    let error = compile_grammar_json_with_limits(GRAMMAR, None, tight_load)
        .expect_err("parse_json must bound max_values by remaining stage work");
    assert_eq!(error.kind, CompileErrorKind::Resource, "{error}");
    assert_eq!(error.stage, "load", "{error}");
}

#[test]
#[ignore = "heavy 4-grammar checkpoint benchmark; run via --ignored"]
fn finite_checkpoint_compiles_complete_langfiles_with_default_call_limits() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../grammars");
    let results = par::map(&["cpp", "typescript", "tsx", "scala"], |&name| {
        let grammar_dir = root.join(name);
        let grammar = std::fs::read_to_string(grammar_dir.join("grammar.json")).unwrap();
        let scanner_path = grammar_dir.join("scanner.json");
        let scanner = scanner_path
            .exists()
            .then(|| std::fs::read_to_string(scanner_path).unwrap());
        match compile_grammar_json_with_limits(
            &grammar,
            scanner.as_deref(),
            CompileLimits::default(),
        ) {
            Ok((language, stats)) => {
                let bytes = language.to_bytes();
                let loaded = tensor_engine::Language::from_bytes(&bytes)
                    .expect("complete checkpoint language file");
                assert_eq!(loaded.grammar_digest, language.grammar_digest, "{name}");
                assert_eq!(loaded.symbols, language.symbols, "{name}");
                let source: &[u8] = if name == "cpp" {
                    b"int value;"
                } else if name == "scala" {
                    b"val value = 1\n"
                } else {
                    b"let value: number = 1;"
                };
                let tree = parse::parse(&language, source);
                assert!(!tree.root().has_error(), "{name}: {}", dump2(&tree));
                assert_eq!(
                    dump2(&parse::parse(&loaded, source)),
                    dump2(&tree),
                    "{name}"
                );
                if let Some(out) = std::env::var_os("TA_ENGINE_COMPILE_OUT") {
                    let out = std::path::PathBuf::from(out);
                    std::fs::create_dir_all(&out).expect("checkpoint artifact directory");
                    std::fs::write(out.join(format!("{name}.tlang")), &bytes)
                        .expect("retain complete checkpoint language file");
                    std::fs::write(out.join(format!("{name}.ts2")), dump2(&tree))
                        .expect("retain checkpoint observation");
                }
                let mut logs = vec![format!(
                    "COMPILE-CHECKPOINT {name} input={} work={} allocation={} cells={} seconds={:.6} langfile={}",
                    stats.input_bytes,
                    stats.work,
                    stats.allocation_bytes,
                    stats.table_cells,
                    stats.elapsed.as_secs_f64(),
                    bytes.len()
                )];
                for stage in stats.stages {
                    logs.push(format!(
                        "COMPILE-STAGE {name} {} work={} allocation={} cells={}",
                        stage.stage, stage.work, stage.allocation_bytes, stage.table_cells
                    ));
                }
                Ok(logs)
            }
            Err(error) => Err(format!("{name}: {error}")),
        }
    });
    let mut refusals = Vec::new();
    for result in results {
        match result {
            Ok(logs) => {
                for line in logs {
                    eprintln!("{line}");
                }
            }
            Err(error) => refusals.push(error),
        }
    }
    assert!(refusals.is_empty(), "{}", refusals.join("\n"));
}
