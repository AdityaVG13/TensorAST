//! Every roster language through the public facade: its shipped language file loads
//! with the current wire format, its frozen oracle corpora match byte for byte
//! (TSDUMP/2), and its grammar's query packs compile. One run reports every
//! gap across all languages at once.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tensor_syntax::{Language, LanguageBundle, LanguageSpec, SPECS};

#[path = "../src/facade/gzip.rs"]
mod gzip;
#[path = "support/lanes.rs"]
mod lanes;
#[path = "support/parser.rs"]
mod parser;
#[path = "support/shipped_files.rs"]
mod shipped_files;

#[path = "roster/oracle_text.rs"]
mod oracle_text;
#[path = "roster/query_packs.rs"]
mod query_packs;
#[path = "roster/recovery_pins.rs"]
mod recovery_pins;
#[path = "roster/tags_transcripts.rs"]
mod tags_transcripts;
#[path = "roster/tsdump.rs"]
mod tsdump;
#[path = "roster/vocabulary.rs"]
mod vocabulary;

use shipped_files::{languages_dir, shipped_file_bytes};

fn checkout_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn regeneration_command(spec: &LanguageSpec) -> String {
    format!("sh scripts/regenerate-language-files.sh {}", spec.name)
}

/// The encoding the build script embeds: gzip wins when both exist. Without the
/// checkout's `src/languages` (a package ships recipes), the store's files.
fn shipped_language_files() -> Vec<(String, PathBuf)> {
    let dir = languages_dir();
    let mut rows: Vec<(String, PathBuf)> = Vec::new();
    if !dir.is_dir() {
        let root = tensor_syntax::store::root().expect("store root");
        for recipe in tensor_syntax::store::recipes() {
            let path = tensor_syntax::store::language_path(&root, &recipe.name).expect("recipe");
            rows.push((recipe.name.clone(), path));
        }
        return rows;
    }
    for entry in std::fs::read_dir(dir).expect("src/languages") {
        let path = entry.expect("language file entry").path();
        let Some(file) = path.file_name().and_then(|f| f.to_str()) else {
            continue;
        };
        let Some(name) = file
            .strip_suffix(".tlang.gz")
            .or_else(|| file.strip_suffix(".tlang"))
        else {
            continue;
        };
        let is_gz = Path::new(&file)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("gz"));
        match rows.iter_mut().find(|(n, _)| n == name) {
            Some(row) if is_gz => row.1.clone_from(&path),
            Some(_) => {}
            None => rows.push((name.to_owned(), path)),
        }
    }
    rows.sort();
    rows
}

#[test]
fn every_shipped_file_loads_with_the_current_wire_format() {
    let files = shipped_language_files();
    let (_, stale) = lanes::run(
        &files,
        |(name, _)| name.clone(),
        |(name, path)| {
            let mut lane = lanes::Lane::default();
            let bytes = shipped_file_bytes(name, Some(path));
            if let Err(error) = Language::from_bytes(&bytes) {
                let fix = SPECS.iter().find(|s| s.name == name).map_or_else(
                    || "not in the roster: remove or add it".to_owned(),
                    |spec| regeneration_command(spec),
                );
                lane.failures
                    .push(format!("{}: {error}\n    fix: {fix}", path.display()));
            }
            lane
        },
    );
    assert!(
        stale.is_empty(),
        "stale shipped language files:\n{}",
        stale.join("\n")
    );
}

pub(crate) fn is_extended_tier(name: &str) -> bool {
    static EXTENDED: OnceLock<BTreeSet<String>> = OnceLock::new();
    EXTENDED
        .get_or_init(|| {
            let text = std::fs::read_to_string(
                checkout_root().join("crates/tensor-syntax/catalog.tsv"),
            )
            .expect("catalog.tsv");
            text.lines()
                .filter_map(|line| {
                    let line = line.trim_end_matches('\r');
                    if line.is_empty() || line.starts_with('#') {
                        return None;
                    }
                    let mut cols = line.split('\t');
                    let lang = cols.next()?;
                    let tier = cols.next()?;
                    (tier == "extended").then(|| lang.to_owned())
                })
                .collect()
        })
        .contains(name)
}

#[test]
fn every_roster_language_is_shipped_and_selectable() {
    let shipped: Vec<String> = shipped_language_files()
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    let mut gaps = Vec::new();
    for spec in SPECS {
        if !shipped.iter().any(|n| n == spec.name) {
            gaps.push(format!(
                "{}: no shipped language file\n    generate: {}",
                spec.name,
                regeneration_command(spec)
            ));
            continue;
        }
        match LanguageBundle::builtins().named(spec.name) {
            Ok(Some(_)) => {}
            Ok(None) => gaps.push(format!(
                "{}: shipped but not in the builtin bundle",
                spec.name
            )),
            Err(_)
                if is_extended_tier(spec.name)
                    && Language::build(spec).artifact_digest().is_none() => {}
            Err(error) => gaps.push(format!("{}: {error}", spec.name)),
        }
        for ext in spec.extensions {
            let path = format!("x.{ext}");
            match Language::from_path(&path) {
                Some(found) if found.selection_name() == spec.name => {}
                other => gaps.push(format!("{}: {path} selects {other:?}", spec.name)),
            }
        }
    }
    assert!(gaps.is_empty(), "roster gaps:\n{}", gaps.join("\n"));
}
