//! Single-pass full-roster soak: compiles each grammar once under default limits
//! (proving LR admission and declared conflict resolution simultaneously),
//! checks current wire encoding and all three byte loaders, and verifies exact
//! `dump2` parity and corpus floors across all selected rows.
#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::num::NonZeroU16;
use std::path::Path;
use tensor_engine::{
    CompileLimits, Language, compile_grammar_json_with_limits, dump::dump2, parse::parse,
};

use crate::support::{lang_cache, par, ts2, wire};
use wire::{array, numbers, section};

type CompiledRosterEntry = Result<(Language, [Language; 3], Vec<String>), String>;

fn origin_abis(root: &Path) -> BTreeMap<String, NonZeroU16> {
    let path = root.join("grammars/origins.json");
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let origins: tensor_json::Value =
        tensor_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let origins = origins
        .as_object()
        .unwrap_or_else(|| panic!("{}: expected an object", path.display()));
    origins
        .iter()
        .filter_map(|(name, entry)| {
            let abi = entry
                .get("abi")
                .and_then(tensor_json::Value::as_u64)
                .and_then(|value| u16::try_from(value).ok())
                .and_then(NonZeroU16::new)?;
            Some((name.clone(), abi))
        })
        .collect()
}

#[derive(Default)]
struct CorpusScore {
    checked: usize,
    log: Vec<String>,
    sidecars: Vec<(std::path::PathBuf, Vec<u8>, Vec<u8>)>,
    regression: Option<String>,
}

fn compile_roster_grammar(
    name: &str,
    abis: &BTreeMap<String, NonZeroU16>,
) -> CompiledRosterEntry {
    let (grammar, scanner) = lang_cache::load_repo_grammar(name);
    let (mut direct, compile_stats) =
        compile_grammar_json_with_limits(&grammar, scanner.as_deref(), CompileLimits::default())
            .map_err(|error| error.to_string().replace(['\n', '\r'], " "))?;
    if name == "c" {
        assert!(
            !direct.deferred.is_empty(),
            "C grammar must exercise declared conflict resolution"
        );
    }
    if let Some(&abi) = abis.get(name) {
        direct.grammar_abi = Some(abi);
    }
    let bytes = direct.to_bytes();
    assert_eq!(
        &bytes[8..12],
        &tensor_engine::langfile::VERSION.to_le_bytes(),
        "{name}: new writes must use the current wire version"
    );
    let loaded = Language::from_bytes(&bytes).unwrap_or_else(|error| {
        let lexer = section(&bytes, 3);
        let mut pos = lexer + 272;
        let (_, modes) = array(&bytes, &mut pos, 24);
        let (_, state_count, _) = numbers(&bytes, &mut pos);
        panic!(
            "{name} compiled language file must validate: {error:?}; main lexer at {lexer}, {modes} modes, {state_count} states, row array ends at {pos}"
        );
    });
    assert_eq!(loaded.grammar_digest, direct.grammar_digest, "{name}");
    assert_eq!(loaded.symbols, direct.symbols, "{name}");
    let owned = Language::from_owned_bytes(bytes.clone()).expect("owned language file");
    let embedded = Language::from_static_bytes(Box::leak(bytes.clone().into_boxed_slice()))
        .expect("embedded language file");
    for language in [&loaded, &owned, &embedded] {
        assert_eq!(bytes, language.to_bytes(), "{name}: lossless wire tables");
    }
    if let Ok(out) = std::env::var("TA_ENGINE_COMPILE_OUT") {
        let out_dir = Path::new(&out);
        fs::create_dir_all(out_dir).expect("checkpoint artifact directory");
        let slug = name.replace(['/', '.'], "_");
        fs::write(out_dir.join(format!("{slug}.tlang")), &bytes)
            .expect("retain complete checkpoint language file");
    }
    let mut logs = Vec::new();
    let emit_stats = matches!(name, "cpp" | "typescript" | "tsx" | "scala")
        || std::env::var_os("TA_ENGINE_COMPILE_STATS").is_some();
    if emit_stats {
        logs.push(format!(
            "COMPILE-CHECKPOINT {name} input={} work={} allocation={} cells={} seconds={:.6} langfile={}",
            compile_stats.input_bytes,
            compile_stats.work,
            compile_stats.allocation_bytes,
            compile_stats.table_cells,
            compile_stats.elapsed.as_secs_f64(),
            bytes.len()
        ));
        for stage in compile_stats.stages {
            logs.push(format!(
                "COMPILE-STAGE {name} {} work={} allocation={} cells={}",
                stage.stage, stage.work, stage.allocation_bytes, stage.table_cells
            ));
        }
    }
    Ok((direct, [loaded, owned, embedded], logs))
}

fn checked_fixture_dump(
    fixture: &ts2::Fixture,
    direct: &Language,
    variants: &[Language],
) -> String {
    let source = fs::read(&fixture.source)
        .unwrap_or_else(|e| panic!("{}: {e}", fixture.source.display()));
    let actual = dump2(&parse(direct, &source));
    for language in variants {
        let reloaded = dump2(&parse(language, &source));
        assert_eq!(actual, reloaded, "{}", fixture.source.display());
    }
    actual
}

impl CorpusScore {
    fn record_fixture(
        &mut self,
        root: &Path,
        corpus: &ts2::Corpus,
        fixture: &ts2::Fixture,
        actual: String,
        emit_fixtures: bool,
    ) -> bool {
        let matching = fixture.matches(actual.as_bytes());
        let shown = fixture.source.strip_prefix(root).unwrap_or(&fixture.source).display();
        if emit_fixtures {
            self.log.push(format!(
                "ENGINE-PARITY-FIXTURE\t{}\t{shown}\t{}",
                corpus.row,
                u8::from(matching)
            ));
        }
        if matching {
            return true;
        }
        if ts2::show_diff(&corpus.language, &fixture.source)
            || ts2::show_diff(&corpus.row, &fixture.source)
        {
            self.log.push(format!(
                "ENGINE-PARITY-DIFF {shown}: {}",
                fixture.difference(actual.as_bytes())
            ));
        }
        if emit_fixtures {
            self.sidecars.push((fixture.source.clone(), fixture.expected.clone(), actual.into_bytes()));
        }
        false
    }
}

fn score_corpus_row(
    root: &Path,
    corpus: &ts2::Corpus,
    floor: usize,
    compiled: &CompiledRosterEntry,
    emit_fixtures: bool,
) -> CorpusScore {
    let fixtures = ts2::fixtures(root, corpus);
    let mut score = CorpusScore::default();
    let mut counts = [(0_usize, 0_usize); 2];
    for fixture in &fixtures {
        counts[usize::from(fixture.malformed)].1 += 1;
    }
    if let Ok((direct, loaded, _)) = compiled {
        for (index, fixture) in fixtures.iter().enumerate() {
            let variants = if index == 0 { &loaded[..] } else { &loaded[..1] };
            let actual = checked_fixture_dump(fixture, direct, variants);
            let matching = score.record_fixture(root, corpus, fixture, actual, emit_fixtures);
            counts[usize::from(fixture.malformed)].0 += usize::from(matching);
        }
        score.checked = fixtures.len();
    } else {
        assert_eq!(floor, 0, "{}: a ratcheted pin cannot silently refuse", corpus.row);
    }
    let matching = counts[0].0 + counts[1].0;
    let refusal = compiled
        .as_ref()
        .err()
        .map(|error| format!("; refused={error}"))
        .unwrap_or_default();
    score.log.push(format!(
        "ENGINE-PARITY {}: clean {}/{} malformed {}/{}; {matching}/{} matching; floor {floor}; +{}{refusal}",
        corpus.row,
        counts[0].0,
        counts[0].1,
        counts[1].0,
        counts[1].1,
        fixtures.len(),
        matching.saturating_sub(floor)
    ));
    score.regression = (matching < floor).then(|| {
        format!("{}: {matching}/{} matching, below floor {floor}", corpus.row, fixtures.len())
    });
    score
}

/// Convenience sidecars are byte-exact, never normalized or regenerated.
fn write_diagnostics(out: &Path, language: &str, source: &Path, oracle: &[u8], engine: &[u8]) {
    let dir = out.join(language);
    fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    let name = source.file_name().expect("fixture source filename");
    let mut outputs = vec![("engine.ts2", engine.to_vec())];
    if !oracle.is_empty() {
        outputs.push(("oracle.ts2", oracle.to_vec()));
        outputs.push(("diff.txt", ts2::full_diff(oracle, engine).into_bytes()));
    }
    for (suffix, bytes) in outputs {
        let path = dir.join(name).with_extension(suffix);
        fs::write(&path, bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    }
}

fn log_compiled_languages(languages: &BTreeMap<&str, &CompiledRosterEntry>) {
    for (name, result) in languages {
        match result {
            Ok((_, _, logs)) => {
                for line in logs {
                    eprintln!("{line}");
                }
            }
            Err(error) => eprintln!("LANGFILE-REFUSED {name}: {error}"),
        }
    }
}

#[test]
#[ignore = "full-roster soak; run via -- --ignored roster_"]
fn roster_loaded_matches_direct_and_meets_floors() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut corpora = ts2::corpora(&root);
    let floors = ts2::floors(&root, &corpora);
    if let Ok(rows) = std::env::var("TA_ENGINE_PARITY_ROWS") {
        let selected: BTreeSet<_> = rows.split(',').collect();
        assert!(
            selected
                .iter()
                .all(|row| corpora.iter().any(|corpus| corpus.row == *row))
        );
        corpora.retain(|corpus| selected.contains(corpus.row.as_str()));
    }
    let output = std::env::var_os("TA_ENGINE_PARITY_OUT");
    let abis = origin_abis(&root);
    let names: Vec<String> = corpora
        .iter()
        .map(|corpus| corpus.language.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let compiled = par::map(&names, |name| compile_roster_grammar(name, &abis));
    let languages: BTreeMap<&str, &CompiledRosterEntry> =
        names.iter().map(String::as_str).zip(&compiled).collect();
    log_compiled_languages(&languages);
    let emit_fixtures = output.is_some();
    let rows = par::map(&corpora, |corpus| {
        score_corpus_row(
            &root,
            corpus,
            floors[&corpus.row],
            languages[corpus.language.as_str()],
            emit_fixtures,
        )
    });
    let mut checked = 0_usize;
    let mut regressions = Vec::new();
    for (corpus, score) in corpora.iter().zip(rows) {
        checked += score.checked;
        for line in score.log {
            eprintln!("{line}");
        }
        if let Some(out) = &output {
            for (source, oracle, engine) in &score.sidecars {
                write_diagnostics(Path::new(out), &corpus.language, source, oracle, engine);
            }
        }
        regressions.extend(score.regression);
    }
    let refused = compiled.iter().filter(|result| result.is_err()).count();
    assert!(checked > 0, "roundtrip must not vacuously skip every pin");
    eprintln!(
        "LANGFILE-ROUNDTRIP {checked} files, {} languages; {refused} compile refusals",
        compiled.len() - refused
    );
    assert!(
        regressions.is_empty(),
        "parity floor regressions:\n{}",
        regressions.join("\n")
    );
}
