//! Compare each grammar's query packs with those carried by its shipped file.
use std::path::PathBuf;
use tensor_syntax::{Language, LanguageSpec, Query, SPECS};

use super::{checkout_root, lanes, regeneration_command};

/// A pin directory is named by its upstream version tag (`v0.2.0`) or full commit
/// hash; extra-mode directories (moonbit `mbtp`) are other grammars' packs.
fn is_pin(name: &str) -> bool {
    let tag = name
        .strip_prefix('v')
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    tag || (name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `grammars/<grammar>/queries`, else the `queries` of pin directories (no
/// `grammar.json` of their own) beside the grammar or beside its family
/// directory: dart `v0.2.0/queries`, moonbit `<commit>/queries`, and the one
/// OCaml `v0.26.0/queries` shared by `ocaml/ocaml`, `ocaml-interface` and
/// `ocaml_type` (oracle: every pack compiles against all three).
pub(super) fn pack_dirs(grammar: &str) -> Vec<PathBuf> {
    let grammars = checkout_root().join("grammars");
    let own = grammars.join(grammar);
    if own.join("queries").is_dir() {
        return vec![own.join("queries")];
    }
    let mut dirs = Vec::new();
    for base in [Some(own.as_path()), own.parent().filter(|p| *p != grammars)]
        .into_iter()
        .flatten()
    {
        let Ok(entries) = std::fs::read_dir(base) else {
            continue;
        };
        for entry in entries {
            let path = entry.expect("entry").path();
            let pinned = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(is_pin);
            if pinned && !path.join("grammar.json").exists() && path.join("queries").is_dir() {
                dirs.push(path.join("queries"));
            }
        }
        if !dirs.is_empty() {
            break;
        }
    }
    dirs.sort();
    dirs
}

fn grammar_query_packs(spec: &LanguageSpec) -> Vec<PathBuf> {
    let mut packs: Vec<_> = pack_dirs(spec.grammar)
        .into_iter()
        .next()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "scm"))
        .collect();
    packs.sort();
    packs
}

fn pack_shape(query: &Query) -> (String, Vec<(usize, usize)>) {
    let spans = (0..query.pattern_count())
        .map(|i| {
            (
                query.start_byte_for_pattern(i),
                query.end_byte_for_pattern(i),
            )
        })
        .collect();
    (query.capture_names().join(","), spans)
}

fn check_carried_pack(
    language: &Language,
    spec: &LanguageSpec,
    pack: &std::path::Path,
    stem: &str,
    failures: &mut Vec<String>,
) {
    let text = std::fs::read_to_string(pack).expect("query text");
    match language.query_pack_text(stem) {
        Some(Ok(carried)) if carried == text => {}
        Some(Err(error)) => {
            failures.push(format!("{}: carried query text: {error}", pack.display()));
        }
        _ => failures.push(format!(
            "{}: carried query text differs for {}",
            pack.display(),
            regeneration_command(spec)
        )),
    }
    let compiled = match Query::new(language, &text) {
        Ok(query) => query,
        Err(error) => {
            failures.push(format!("{}: {error:?}", pack.display()));
            return;
        }
    };
    let Some(Ok(carried)) = language.query_pack(stem) else {
        return;
    };
    if pack_shape(&compiled) != pack_shape(&carried) {
        failures.push(format!(
            "{}: carried pack is stale: {}",
            pack.display(),
            regeneration_command(spec)
        ));
    }
}

fn check_language_packs(spec: &'static LanguageSpec) -> lanes::Lane {
    let mut lane = lanes::Lane::default();
    let Ok(language) = Language::build(spec).activate() else {
        return lane;
    };
    let packs = grammar_query_packs(spec);
    let stems: Vec<_> = packs
        .iter()
        .map(|path| {
            path.file_stem()
                .expect("pack name")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let mut names = stems.clone();
    names.sort(); // pack order is by name; highlights-jsx.scm sorts first as a path
    let carried_names = language.query_pack_names();
    if carried_names != names {
        lane.failures.push(format!(
            "{}: language file carries {carried_names:?}, grammar has {stems:?}: {}",
            spec.name,
            regeneration_command(spec)
        ));
    }
    for (pack, stem) in packs.iter().zip(&stems) {
        check_carried_pack(&language, spec, pack, stem, &mut lane.failures);
    }
    lane
}

#[test]
fn every_shipped_query_pack_compiles_and_is_carried_by_its_language_file() {
    let (_, failures) = lanes::run(
        SPECS,
        |spec| spec.name.to_owned(),
        |&spec| check_language_packs(spec),
    );
    assert!(
        failures.is_empty(),
        "query packs failed:\n{}",
        failures.join("\n")
    );
}
