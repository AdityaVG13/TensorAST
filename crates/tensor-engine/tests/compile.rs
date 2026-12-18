//! Whole-compiler resource refusal and retry through the public compile call.
#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use crate::support::lang_cache;
use tensor_engine::Language;

#[path = "support/compile_cases/resource_bounds.rs"]
mod resource_bounds;
#[path = "support/compile_cases/public_graph.rs"]
mod public_graph;
#[path = "support/compile_cases/reductions.rs"]
mod reductions;
#[path = "support/compile_cases/caller_states.rs"]
mod caller_states;
#[path = "support/compile_cases/repo_wire_twin.rs"]
mod repo_wire_twin;

fn compile_pair(grammar: &str) -> [Language; 2] {
    let (compiled, loaded) = lang_cache::compile_pair(grammar, None);
    [compiled, loaded]
}

#[test]
fn generator_target_is_independent_of_the_source_and_retains_its_digest() {
    use tensor_engine::{
        compile_grammar_json, grammar::Generator, parse::parse, CompileErrorKind, CompileLimits,
    };

    const SOURCE: &str = r#"{"name":"marks","rules":{
        "root":{"type":"SEQ","members":[{"type":"STRING","value":"["},
            {"type":"SYMBOL","name":"_mark"},{"type":"STRING","value":"]"}]},
        "_mark":{"type":"STRING","value":"~"}}}"#;
    let inferred = compile_grammar_json(SOURCE, None).unwrap();
    let reloaded = Language::from_bytes(&inferred.to_bytes()).unwrap();
    let limits = CompileLimits::default();
    for (target, children) in [(Generator::PreSchema, 2), (Generator::Current, 3)] {
        let (built, _) = target.compile(SOURCE, None, limits).unwrap();
        let loaded = Language::from_bytes(&built.to_bytes()).unwrap();
        assert_eq!(target.vocabulary_of(SOURCE).unwrap().symbols, built.symbols);
        for (language, baseline) in [(&built, &inferred), (&loaded, &reloaded)] {
            assert_eq!(language.grammar_digest, baseline.grammar_digest);
            assert_eq!(
                language.prepared_identity() == baseline.prepared_identity(),
                target == Generator::PreSchema
            );
            let tree = parse(language, b"[~]");
            assert!(!tree.root().has_error());
            assert_eq!(tree.root().child_count(), children);
            if children == 3 {
                let mark = tree.root().child(1).unwrap();
                assert_eq!((mark.kind(), mark.is_named()), ("~", false));
            }
        }
    }
    let tight = CompileLimits {
        max_input_bytes: SOURCE.len() - 1,
        ..limits
    };
    let error = Generator::Current
        .compile(SOURCE, None, tight)
        .err()
        .unwrap();
    assert_eq!(error.kind, CompileErrorKind::Resource);
    assert_eq!(
        compile_grammar_json(SOURCE, None).unwrap().to_bytes(),
        inferred.to_bytes()
    );
}
