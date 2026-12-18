//! Oracle query observations through compiled or prepared language files.
// Expected step windows are lists of inclusive ranges; one-element lists are intended.
#![allow(
    clippy::single_range_in_vec_init,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::assert_is_empty
)]

use std::{collections::BTreeMap, fs, path::{Path, PathBuf}, sync::OnceLock};
#[cfg(feature = "compiler")]
use crate::support::{lang_cache, par};
#[cfg(feature = "compiler")]
use lang_cache::compile_grammar_json;
use tensor_engine::query::{Query, QueryCursor};
use tensor_engine::{LangFileError, Language, parse::parse};

#[path = "query/aggregate_budget.rs"]
mod aggregate_budget;
#[path = "query/observations.rs"]
mod observations;
#[cfg(feature = "compiler")]
#[path = "query/streaming.rs"]
mod streaming;
#[cfg(feature = "compiler")]
#[path = "query/structure.rs"]
mod structure;
#[path = "query/predicates.rs"]
mod predicates;
#[cfg(feature = "compiler")]
#[path = "query/frontier.rs"]
mod frontier;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn languages() -> &'static BTreeMap<String, Language> {
    static LANGUAGES: OnceLock<BTreeMap<String, Language>> = OnceLock::new();
    LANGUAGES.get_or_init(|| {
        let names = [
            ("json", "json"),
            ("lua", "lua"),
            ("toml", "toml"),
            ("css", "css"),
            ("html", "html"),
            ("r", "r"),
            ("hcl", "hcl"),
            ("kotlin", "kotlin"),
            ("perl", "perl"),
            ("yaml_v0_5_0", "yaml/v0.5.0"),
        ];
        let files = std::env::var_os("TA_ENGINE_QUERY_FILES").map(PathBuf::from);
        #[cfg(feature = "compiler")]
        {
            if let Some(files) = &files {
                fs::create_dir_all(files).expect("prepared query language directory");
            }
            par::map(&names, |&(name, dir)| {
                let (grammar, scanner) = lang_cache::load_repo_grammar(dir);
                let language = compile_grammar_json(&grammar, scanner.as_deref()).expect(name);
                if let Some(files) = &files {
                    fs::write(files.join(format!("{name}.tlang")), language.to_bytes())
                        .expect("export actual compiled language file");
                }
                (name.to_string(), language)
            })
            .into_iter()
            .collect()
        }
        #[cfg(not(feature = "compiler"))]
        {
            let files = files.as_ref().expect(
                "TA_ENGINE_QUERY_FILES must name language files exported by the compiler-enabled query test",
            );
            let mut out = BTreeMap::new();
            for (name, _) in names {
                let bytes = fs::read(files.join(format!("{name}.tlang")))
                    .expect("actual prepared language file");
                let language =
                    Language::from_bytes(&bytes).expect("activate prepared query language");
                out.insert(name.to_string(), language);
            }
            out
        }
    })
}

#[test]
#[ignore = "soak: exercises query refusal at the 256 MiB policy limit"]
fn prepared_queries_refuse_excessive_materialization_without_invalidating_live_handles()
-> Result<(), String> {
    aggregate_budget::check_aggregate_budget(
        &languages()["json"],
        "string",
        br#"["kept"]"#,
        tensor_engine::langfile::MAX_LANGFILE_MATERIALIZATION_BYTES,
        Query::from_bytes,
    )
}
