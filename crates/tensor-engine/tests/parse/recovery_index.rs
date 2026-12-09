use crate::control::{Invocation, Phase, Refusal, RefusalKind, Work};
use crate::language::Language;
use crate::recipe::{self, Recipe};

pub(super) fn compile_fixture(grammar_json: &str, scanner_json: Option<&str>) -> Language {
    recipe::compile(
        &Recipe {
            grammar_json,
            scanner_json,
            abi: None,
            version: None,
            query_packs: &[],
        },
        recipe::offline_limits(),
    )
    .expect("recovery test fixture compiles")
    .0
}

pub(super) fn symbol_id(language: &Language, name: &str) -> u16 {
    u16::try_from(
        (0..language.symbol_count())
            .find(|&s| language.symbol_name(u16::try_from(s).expect("symbol id")) == name)
            .expect("symbol name"),
    )
    .expect("symbol id fits u16")
}

pub(super) fn fixture() -> Language {
    compile_fixture(
        include_str!("synth_layout_conflict/grammar.json"),
        Some(include_str!("synth_layout_conflict/scanner.json")),
    )
}

#[test]
fn recovery_index_is_lazy_on_a_clean_parse() {
    let compiled = fixture();
    let image = compiled.to_bytes();
    let loaded = Language::from_bytes(&image).expect("v10 fixture loads");
    let source = include_bytes!("synth_layout_conflict/route.txt");
    for language in [&compiled, &loaded] {
        assert!(!crate::parse::parse(language, source).root().has_error());
        assert!(language.derived.3.get().is_none());
    }
}

#[test]
fn recovery_index_agrees_across_v10_backings_after_a_refused_build() {
    let compiled = fixture();
    let image = compiled.to_bytes();
    let loaded = Language::from_bytes(&image).expect("v10 fixture loads");
    let invocation = Invocation::new(1);
    let refusal = loaded
        .recovery_index(Work::new(Some(&invocation), Phase::Recover), 0)
        .expect_err("one unit cannot derive all parser rows");
    assert!(matches!(
        refusal,
        Refusal {
            kind: RefusalKind::Fuel,
            phase: Phase::Recover,
            ..
        }
    ));
    assert!(loaded.derived.3.get().is_none());
    let work = Work::new(None, Phase::Recover);
    let expected = compiled.recovery_index(work, 0).expect("unlimited build");
    assert_eq!(loaded.recovery_index(work, 0), Ok(expected));
    assert!(!expected
        .missing_candidates(&compiled, compiled.table.start(), work, 0)
        .expect("missing candidates")
        .is_empty());
    assert_eq!(compiled.to_bytes(), image);
}
