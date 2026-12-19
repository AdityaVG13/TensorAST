//! TAGS/2 parity for both the reference-shaped and tree convenience APIs.
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use tensor_syntax::{Language, LanguageSpec, Parser, Tag, TagsConfiguration, TagsContext, SPECS};

use super::{
    checkout_root, lanes,
    oracle_text::{escape_oracle_text, first_diff},
    parser::try_parser_for,
    query_packs::pack_dirs,
};

/// TAGS/2 (`corpora/engine-tags-v1/README.md`): one row per tag with every
/// field of the reference `Tag`, in emission order.
fn tags2_rows(config: &TagsConfiguration, tags: &[Tag]) -> String {
    let mut out = String::new();
    for tag in tags {
        let docs = match &tag.docs {
            Some(docs) => escape_oracle_text(docs),
            None => String::from("-"),
        };
        writeln!(
            out,
            "T\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            if tag.is_definition { "def" } else { "ref" },
            config.syntax_type_name(tag.syntax_type_id),
            tag.syntax_type_id,
            tag.name_range.start,
            tag.name_range.end,
            tag.range.start,
            tag.range.end,
            tag.line_range.start,
            tag.line_range.end,
            tag.span.start.row,
            tag.span.start.column,
            tag.span.end.row,
            tag.span.end.column,
            tag.utf16_column_range.start,
            tag.utf16_column_range.end,
            docs,
        )
        .expect("write");
    }
    out
}

/// TAGS/2 of the reference-shaped API: the tag rows, any generation error, and
/// whether the parse had errors.
fn tags2(config: &TagsConfiguration, context: &mut TagsContext, src: &[u8]) -> String {
    let mut out = String::from("TAGS/2\n");
    let (tags, has_error) = match context.generate_tags(config, src, None) {
        Ok(pair) => pair,
        Err(error) => {
            writeln!(out, "E\t{error:?}").expect("write");
            return out;
        }
    };
    let mut rows = Vec::new();
    for tag in tags {
        match tag {
            Ok(tag) => rows.push(tag),
            Err(error) => writeln!(out, "E\t{error:?}").expect("write"),
        }
    }
    out.push_str(&tags2_rows(config, &rows));
    writeln!(out, "H\t{has_error}").expect("write");
    out
}

fn transcript_input_path(dir: &Path, stem: &str, excluded: &[&str]) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .map(|entry| entry.expect("entry").path())
        .find(|path| {
            path.file_stem().is_some_and(|value| value == stem)
                && path
                    .extension()
                    .is_some_and(|ext| !excluded.iter().any(|suffix| ext == *suffix))
        })
}

/// What one language's tags configuration produces: either the compiled
/// configuration, or the single refusal the reference reports instead of any
/// tag (`swift` and `csharp` ship packs outside the capture contract).
enum TagsSource {
    Compiled(Box<TagsConfiguration>),
    Refused(String),
}

impl TagsSource {
    fn render(&self, context: &mut TagsContext, src: &[u8]) -> String {
        match self {
            Self::Compiled(config) => tags2(config, context, src),
            Self::Refused(rows) => rows.clone(),
        }
    }
}

fn check_transcripts(
    dir: &Path,
    corpus: Option<&Path>,
    tags: &TagsSource,
    context: &mut TagsContext,
    label: &str,
    lane: &mut lanes::Lane,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<_> = entries
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "tags"))
        .collect();
    files.sort();
    let (input_dir, excluded): (&Path, &[&str]) = match corpus {
        Some(corpus) => (corpus, &["ts2", "md", "tsv"]),
        None => (dir, &["tags", "scm", "md", "tsv"]),
    };
    let (mut pass, mut rows) = (0, 0);
    for transcript in &files {
        let stem = transcript
            .file_stem()
            .expect("transcript name")
            .to_string_lossy();
        let Some(input) = transcript_input_path(input_dir, &stem, excluded) else {
            lane.failures
                .push(format!("{}: no input", transcript.display()));
            continue;
        };
        let src = std::fs::read(&input).expect("input bytes");
        let want = std::fs::read_to_string(transcript).expect("tags transcript");
        rows += want.lines().filter(|line| line.starts_with("T\t")).count();
        let got = tags.render(context, &src);
        if got == want {
            pass += 1;
        } else {
            lane.failures
                .push(format!("{}: {}", input.display(), first_diff(&want, &got)));
        }
    }
    if !files.is_empty() {
        writeln!(
            lane.report,
            "{label} {pass}/{} files ({rows} oracle tags)",
            files.len()
        )
        .expect("write");
    }
}

struct FrozenPacks {
    tags: std::io::Result<String>,
    locals: String,
}

fn frozen_packs(dir: &Path, spec: &LanguageSpec) -> Result<Option<FrozenPacks>, String> {
    let grammar_pack = pack_dirs(spec.grammar)
        .into_iter()
        .next()
        .map(|path| path.join("tags.scm"))
        .filter(|path| path.is_file());
    let Some(grammar_pack) = grammar_pack else {
        if dir.is_dir() {
            return Err(format!("{}: frozen tags but no tags pack", spec.name));
        }
        return Ok(None);
    };
    if super::is_extended_tier(spec.name) && !dir.is_dir() {
        return Ok(None);
    }
    let tags = std::fs::read_to_string(dir.join("tags.scm"));
    if std::fs::read_to_string(&grammar_pack).expect("tags pack")
        != tags.as_deref().unwrap_or_default()
    {
        return Err(pack_mismatch(spec.name, &grammar_pack, "pack"));
    }
    let locals = std::fs::read_to_string(dir.join("locals.scm")).unwrap_or_default();
    let grammar_locals = grammar_pack.with_file_name("locals.scm");
    if !locals.is_empty()
        && std::fs::read_to_string(&grammar_locals).expect("locals pack") != locals
    {
        return Err(pack_mismatch(spec.name, &grammar_locals, "locals pack"));
    }
    Ok(Some(FrozenPacks { tags, locals }))
}

fn pack_mismatch(name: &str, path: &Path, pack: &str) -> String {
    format!(
        "{name}: {} is not the frozen {pack}: sh corpora/engine-tags-v1/freeze.sh {name}",
        path.display()
    )
}

fn corpus_dir(name: &str, suffix: &str) -> PathBuf {
    checkout_root().join(format!("corpora/engine-{name}-{suffix}"))
}

fn first_corpus_specimen(name: &str, suffix: &str) -> Option<PathBuf> {
    std::fs::read_dir(corpus_dir(name, suffix))
        .ok()?
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            path.is_file()
                && !path
                    .extension()
                    .is_some_and(|ext| ext == "ts2" || ext == "md" || ext == "tsv")
        })
        .min()
}

fn check_tree_tags(
    path: &Path,
    parser: &mut Parser,
    config: &TagsConfiguration,
    context: &mut TagsContext,
) -> Result<(), String> {
    let Ok(src) = std::fs::read(path) else {
        return Ok(());
    };
    let Some(tree) = parser.parse(&src, None) else {
        return Ok(());
    };
    let tags = tree
        .tags()
        .map_err(|error| format!("{}: tags: {error}", path.display()))?;
    let got = tags2_rows(config, &tags);
    let want = tags2(config, context, &src)
        .lines()
        .filter(|line| line.starts_with("T\t"))
        .fold(String::new(), |mut rows, line| {
            writeln!(rows, "{line}").expect("write");
            rows
        });
    if got != want {
        return Err(format!(
            "{}: Tree::tags differs from TagsContext: {}",
            path.display(),
            first_diff(&want, &got)
        ));
    }
    Ok(())
}

fn check_transcript_sets(
    frozen: &Path,
    name: &str,
    pack: &str,
    tags: &TagsSource,
    context: &mut TagsContext,
    lane: &mut lanes::Lane,
) -> bool {
    let dir = frozen.join(name);
    for suffix in ["v1", "malformed-v1"] {
        check_transcripts(
            &dir.join(suffix),
            Some(&corpus_dir(name, suffix)),
            tags,
            context,
            &format!("{name} {suffix}"),
            lane,
        );
    }
    let focus = frozen.join("focus").join(name);
    let focus_pack = focus.join("tags.scm");
    if focus.is_dir() && std::fs::read_to_string(&focus_pack).unwrap_or_default() != pack {
        lane.failures
            .push(pack_mismatch(name, &focus_pack, "focus pack"));
        return false;
    }
    check_transcripts(&focus, None, tags, context, &format!("{name} focus"), lane);
    true
}

fn check_language_tags(frozen: &Path, spec: &'static LanguageSpec) -> Result<lanes::Lane, String> {
    let mut lane = lanes::Lane::default();
    let dir = frozen.join(spec.name);
    let Some(packs) = frozen_packs(&dir, spec)? else {
        return Ok(lane);
    };
    let language = Language::build(spec)
        .activate()
        .map_err(|_| format!("{}: no loadable language file", spec.name))?;
    let pack = packs.tags.expect("frozen pack");
    let tags = match TagsConfiguration::new(language.clone(), &pack, &packs.locals) {
        Ok(config) => TagsSource::Compiled(Box::new(config)),
        Err(error) => TagsSource::Refused(format!("TAGS/2\nE\t{error:?}\n")),
    };
    let mut context = TagsContext::new();
    if !check_transcript_sets(frozen, spec.name, &pack, &tags, &mut context, &mut lane) {
        return Ok(lane);
    }
    if let TagsSource::Compiled(config) = tags {
        check_tree_parity(spec, &config, &mut context, &mut lane.failures);
    }
    Ok(lane)
}

fn check_tree_parity(
    spec: &'static LanguageSpec,
    config: &TagsConfiguration,
    context: &mut TagsContext,
    failures: &mut Vec<String>,
) {
    let Ok(mut parser) = try_parser_for(&Language::build(spec)) else {
        failures.push(format!("{}: no parser", spec.name));
        return;
    };
    // The convenience method uses the same stream on one clean and one malformed specimen.
    for suffix in ["v1", "malformed-v1"] {
        if let Some(path) = first_corpus_specimen(spec.name, suffix)
            && let Err(failure) = check_tree_tags(&path, &mut parser, config, context)
        {
            failures.push(failure);
        }
    }
}

/// Every roster language whose grammar ships a tags pack reproduces the frozen
/// tree-sitter-tags 0.27.1 transcripts (`corpora/engine-tags-v1`, TAGS/2) field
/// by field, through the reference-shaped [`TagsConfiguration`]/[`TagsContext`]
/// API with the pack's own locals query, and [`Tree::tags`] agrees with it.
#[test]
fn every_tags_pack_matches_the_frozen_tags_oracle() {
    let frozen = checkout_root().join("corpora/engine-tags-v1");
    let (report, failures) = lanes::run(
        SPECS,
        |spec| spec.name.to_owned(),
        |&spec| match check_language_tags(&frozen, spec) {
            Ok(lane) => lane,
            Err(failure) => lanes::Lane {
                failures: vec![failure],
                ..lanes::Lane::default()
            },
        },
    );
    eprint!("{report}");
    assert!(
        failures.is_empty(),
        "{report}\n{} tags divergences:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
