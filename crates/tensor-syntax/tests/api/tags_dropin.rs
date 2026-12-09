//! Drop-in shape check: a program written against `tree-sitter-tags` 0.27.1
//! compiles against `tensor_syntax::tags` by changing only the `use` line, and
//! runs. Every signature, field name, field type and [`Error`] variant here is
//! the reference's, so a divergence in shape fails to compile rather than
//! silently changing meaning.
use std::ops::Range;
use std::sync::atomic::AtomicUsize;
use tensor_syntax::tags::{Error, NamedCapture, Tag, TagsConfiguration, TagsContext};
use tensor_syntax::{Language, Point};

const TAGS_QUERY: &str = "
(function_item name: (identifier) @name) @definition.function
(call_expression function: (identifier) @name) @reference.call
";

const LOCALS_QUERY: &str =
    "(function_item (parameters (parameter pattern: (identifier) @local.definition)))";

/// The reference's `TagsConfiguration::new(language, tags_query, locals_query)`.
fn configuration() -> TagsConfiguration {
    TagsConfiguration::new(Language::RUST, TAGS_QUERY, LOCALS_QUERY).expect("configuration")
}

#[test]
fn a_reference_style_program_compiles_and_runs() {
    let config = configuration();
    // `TagsConfiguration { pub language, pub query }`.
    let _: &Language = &config.language;
    let _: usize = config.query.pattern_count();
    let id: u32 = 0;
    let _: &str = config.syntax_type_name(id);

    // `TagsContext::new()`, `Default`, `parser(&mut self) -> &mut Parser`.
    let mut context = TagsContext::default();
    let _: &mut tensor_syntax::Parser = context.parser();
    let mut context = TagsContext::new();

    // `generate_tags(&mut self, &config, source, Option<&AtomicUsize>)`, whose
    // returned bool is whether the tree had errors.
    let flag = AtomicUsize::new(0);
    let (tags, has_error): (_, bool) = context
        .generate_tags(&config, b"fn add(a: i64) { helper(a); }", Some(&flag))
        .expect("tags");
    let mut seen = Vec::new();
    for tag in tags {
        let tag: Tag = tag.expect("one tag");
        let _: Range<usize> = tag.range.clone();
        let _: Range<usize> = tag.name_range.clone();
        let _: Range<usize> = tag.line_range.clone();
        let _: Range<Point> = tag.span.clone();
        let _: Range<usize> = tag.utf16_column_range.clone();
        let _: Option<String> = tag.docs.clone();
        let _: bool = tag.is_definition;
        let _: u32 = tag.syntax_type_id;
        seen.push((tag.syntax_type_id, tag.is_definition));
    }
    assert!(!has_error);
    assert_eq!(
        seen.iter()
            .map(|(id, definition)| (config.syntax_type_name(*id), *definition))
            .collect::<Vec<_>>(),
        [("function", true), ("call", false)]
    );

    // `NamedCapture { pub syntax_type_id, pub is_definition }`.
    let named = NamedCapture {
        syntax_type_id: 1,
        is_definition: true,
    };
    assert_eq!(named.syntax_type_id, 1);

    // The reference's five `Error` variants, matched exhaustively: an added,
    // removed or renamed variant stops compiling.
    let classify = |error: Error| -> String {
        match error {
            Error::Query(error) => format!("{error}"),
            Error::Regex(error) => format!("{error:?}"),
            Error::Cancelled => String::from("cancelled"),
            Error::InvalidLanguage(error) => format!("{error}"),
            Error::InvalidCapture(name) => name,
        }
    };
    let invalid = TagsConfiguration::new(Language::RUST, "(identifier) @bogus", "")
        .expect_err("capture outside the tags contract");
    assert!(matches!(&invalid, Error::InvalidCapture(name) if name == "bogus"));
    assert_eq!(classify(invalid), "bogus");
    assert_eq!(classify(Error::Cancelled), "cancelled");
    assert!(
        TagsConfiguration::new(Language::RUST, "(no_such_kind) @name", "")
            .expect_err("unknown node kind")
            .to_string()
            .starts_with("query:")
    );
}

#[test]
fn long_strip_pattern_matches_iteratively_without_stack_overflow() {
    let long_prefix = "a".repeat(20_000);
    let query = format!(
        "((line_comment) @doc . (function_item name: (identifier) @name) @definition.function (#strip! @doc \"{long_prefix}\"))"
    );
    let config = TagsConfiguration::new(Language::RUST, &query, "").expect("long strip pattern");
    let mut context = TagsContext::new();
    let source = format!("// {long_prefix}hello\nfn f() {{}}");
    let (tags, has_error) = context
        .generate_tags(&config, source.as_bytes(), None)
        .expect("tags");
    assert!(!has_error);
    let tags: Vec<Tag> = tags.collect::<Result<_, _>>().expect("tag stream");
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].docs.as_deref(), Some("// hello"));
}

#[cfg(feature = "lang-rust")]
#[test]
fn overlapping_strip_quantifiers_complete_without_exponential_backtracking() {
    use std::time::{Duration, Instant};

    let rust = Language::RUST.activate().expect("rust activates");
    let count = 14;
    let text = "a".repeat(count);
    let source = format!("// {text}\nfn f() {{}}");

    for pattern in [
        format!("{}b", "a*".repeat(count)),
        format!("{}b", "a+".repeat(count)),
        format!("{}b", ".*".repeat(count)),
    ] {
        let query = format!(
            "((line_comment) @doc . (function_item name: (identifier) @name) @definition.function (#strip! @doc \"{pattern}\"))"
        );
        let config = TagsConfiguration::new(rust.clone(), &query, "").expect("tags config");
        let mut context = TagsContext::new();
        let started = Instant::now();
        let (tags, has_error) = context
            .generate_tags(&config, source.as_bytes(), None)
            .expect("generate tags");
        assert!(!has_error);
        let tags: Vec<Tag> = tags.collect::<Result<_, _>>().expect("tag stream");
        let elapsed = started.elapsed();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].docs.as_deref(), Some(format!("// {text}").as_str()));
        assert!(
            elapsed < Duration::from_millis(500),
            "strip pattern {pattern:?} exhibited super-linear backtracking: {elapsed:?}"
        );
    }
}
