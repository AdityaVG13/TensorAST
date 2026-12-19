# tensor-syntax contract

Parse source text into a concrete syntax tree, walk it, query it, and reparse
after edits, over 48 catalog languages from one Rust crate: no C, no grammar
crates, no per-language code. The crate ships one pinned recipe per language and
embeds the compiled language file of every enabled `lang-<name>` feature (see
[Distribution](#distribution-recipes-store-and-features)). Requires Rust 1.95+
(edition 2024). Alpha.

This file is the crate's documentation (`#![doc = include_str!("../CONTRACT.md")]`),
so every `rust` block below is a doc-test. Non-Rust blocks are fenced `sh`,
`text` or `toml` so rustdoc never compiles them.

## Purpose and layer

L6. `tensor-syntax` owns the public Rust API, language selection and the lifetime of supplied or embedded language data. It delegates recognition, recovery and query matching to `tensor-engine`. Its replacement target is the caller-visible behavior of the reference, not an ABI for loading reference parser code.

The replacement target is one runtime over grammar *data*. Shipping a language
means adding a data file plus one selection row, never a `cpp.rs` or
`haskell.rs` module. Caller-observable parity (kinds, ids, fields, spans, points,
flags, child order, ERROR/MISSING structure, queries, edits, ranges) is the
contract; internal mechanism is not.

Native parsing accepts text; the `Parser` also accepts byte slices, chunked
readers, UTF-16 and explicit custom decoding. Every tree prints as a plain-text
S-expression (`Node::to_sexp`), so results can be read, diffed and asserted
without any viewer.

## Module map

| Area | Files | Responsibility |
|---|---|---|
| crate root & unsafe leaves | `src/lib.rs`, `src/arena.rs`, `src/capture_names.rs`, `src/digest.rs`, `src/streaming_iterator.rs` | Crate re-exports (`LANGUAGE_VERSION = 15`, `MIN_COMPATIBLE_LANGUAGE_VERSION = 13`, `third_party_notices`), audited `LoggerSlot` `Sync` wrapper, query capture arena, erased-lifetime `CaptureNames` holder, lazy `ArtifactDigest`, native `StreamingIterator` traits. |
| facade core & catalog | `catalog.tsv`, `src/facade/{mod,catalog,roster,bundle,language,langfiles,gzip}.rs` | 48-row `catalog.tsv` driving build-generated `SPECS`, `SPECS_BY_NAME` binary search, and `core`/`compat` `Language` constants; `Language` / `LanguageBundle` handles, `OnceLock` process caches (`LANGS`, `PACKS` compiled builtin query packs, `TAG_CONFIGS`), gzip inflation, notices. |
| parsing, trees & projections | `src/facade/{parser,tree,types,projection}.rs` | `Parser` (`Send + Sync`, encodings, included ranges, timeout/fuel/cancellation), `Tree` / `Node` / `TreeCursor`, `InputEdit`, structural `Surface` / `JobHit` / `compile_span` / `construct_at_line`. |
| queries & tags | `src/facade/{query,tags,strip}.rs` | `Query`, `QueryCursor`, `QueryMatches` / `QueryCaptures`, `tree-sitter-tags` 0.27.1 compatible `TagsConfiguration` / `TagsContext`, and bounded `#strip!` operator (`strip.rs`). |
| offline store & CLI | `src/store/{mod,recipe,root,add,fetch,map}.rs`, `src/bin/tensorast.rs` | Recipe parser (`Recipe`, `cache_key`), store path resolution (`TENSORAST_STORE`), atomic read-only `v12` installation, batched `curl --compressed` / mirror fetcher (`feature = "add"`), `mmap` cache (`feature = "mmap"`), and `tensorast` installer CLI (`feature = "cli"`). |

## Public surface

The crate root re-exports the types below and exposes three public modules:
`store`, `streaming_iterator` and `tags`.

- Selection: `Language`, `Language::named`, `Language::from_path`,
  `Language::from_source`, `Language::all` (48 handles, catalog order),
  `Language::selection_name`, `Language::name`, `Language::abi_version`,
  `Language::metadata`, `Language::supertypes`,
  `Language::subtypes_for_supertype`, `Language::grammar_digest`,
  `Language::artifact_digest`, `Language::prepared_identity`,
  `Language::is_parseable`, `Language::activate`, `Language::from_bytes`
  (gzip or raw supplied artifact), `Language::query_pack`,
  `Language::query_pack_names`.
- Parsing: `Language::parse` / `Language::try_parse` (bytes, like the reference
  `Parser::parse`: `&str`, `String`, `&[u8]`, `Vec<u8>`), `Language::parse_file`,
  `Language::parse_path`, `ParseFailure`, and the tree-sitter call shape `Parser`
  (`new`, `set_language`, `parse`,
  `reset`, `set_timeout_micros`, `set_included_ranges`, `set_cancellation_flag`,
  `set_logger`, `print_dot_graphs` on Unix and Windows), plus `parse_utf16_le`,
  `parse_utf16_be`, `parse_with`, `parse_with_options`, `parse_custom_encoding`
  and the `*_with_options` variants. Like the reference, `Parser` owns its
  configuration: no lifetime parameter, `Send + Sync`, and `set_logger` takes a
  `Send + 'static` callback. `set_cancellation_flag(Option<Arc<AtomicUsize>>)`
  is an extension the reference does not have. `ParseOptions`, `ParseState`, `Logger`,
  `LogType`, `Decode`, `IncludedRangesError`, `LookaheadIterator`.
- Trees: `Tree` (`root_node`, `walk`, `source`, `has_error`, `edit`,
  `reparse`, `try_reparse`, `query`, `nodes_of_kind`, `tags`, `defs`, `calls`, `imports`,
  `impls`, `items`, `surface`, `changed_ranges`, `included_ranges`,
  `construct_at_line`, `print_dot_graph`), `Node`, `TreeCursor`, `Point`,
  `Range`, `NamedSpan`, `CallSite`, `StructuralJob`, `JobSpan`, `Surface`,
  `JobHit`, `compile_span`/`construct_at_line`/`format_sexp`,
  `CompileSpanError`/`CompileSpanCause`.
- Edits: `InputEdit` with `edit_point`/`edit_range` relocation.
- Queries: `Query` (`new`, `capture_name`, `capture_index_for_name`,
  `pattern_count`, `start_byte_for_pattern`, `end_byte_for_pattern`,
  `is_pattern_rooted`, `is_pattern_non_local`, `is_pattern_guaranteed_at_step`,
  `disable_capture`, `disable_pattern`, `deep_clone`), `QueryCursor`
  (`matches`, `captures`, `*_with_options`, byte/point range setters,
  `set_containing_*`, `set_max_start_depth`, `set_match_limit`,
  `did_exceed_match_limit`), `QueryMatch`, `OwnedQueryMatch`, `QueryCapture`, `QueryMatches`,
  `QueryCaptures`, `QueryCursorOptions`, `QueryCursorState`, `QueryError`,
  `QueryErrorKind`, `QueryPredicate`, `QueryPredicateArg`, `QueryProperty`,
  `CaptureQuantifier`, `TextProvider`.
- Supply and packaging: `LanguageBundle`, `LanguageBundleEntry`,
  `LanguageBundleError`, `LanguageArtifact`, `LanguageDescriptor`,
  `LanguageMetadata`, `QueryPacks`, `CapabilityRequirement`,
  `SUPPORTED_CAPABILITIES`, `LanguageSpec`, `SPECS`, `LanguageLoadError`,
  `LanguageActivationError`, `LanguageError`, `LanguageRef`, `Tag`, `TagsError`,
  `LossyUtf8`.
- Tags: the `tags` module, a drop-in for `tree-sitter-tags` 0.27.1 (see
  [Tags](#tags)): `TagsConfiguration`, `TagsContext`, `Tag`, `NamedCapture`,
  `Error`, re-exported at the crate root except `tags::Error`.
- Distribution: `Language::load_installed`, `Language::load_installed_from`,
  `third_party_notices()` (licence text per embedded language) and the
  `store` module: `root`, `version_dir`, `recipes`, `recipe`, `cache_key`,
  `language_path`, `Recipe`/`Source`/`File`/`Role`/`RecipeError`,
  `StoreError`/`StoreErrorKind`, `LANGFILE_VERSION`, and with feature `add`
  `add`, `add_with`, `AddOptions`.
- Constants: `LANGUAGE_VERSION` (15, newest accepted grammar ABI) and
  `MIN_COMPATIBLE_LANGUAGE_VERSION` (13).
- Streaming iterators: the `streaming_iterator` module, a native copy of the
  `streaming-iterator` 0.1.9 trait surface that tree-sitter re-exports
  (`StreamingIterator`, `StreamingIteratorMut`, every method and the adapters
  they return; without that crate's `alloc`-only `owned` and double-ended
  `rev`). Both traits are re-exported at the crate root, so
  `use tensor_syntax::StreamingIterator;` replaces
  `use tree_sitter::StreamingIterator;`. Code that imports these traits from
  the external `streaming_iterator` crate imports them from
  `tensor_syntax::streaming_iterator` instead. That crate's sources (`convert`,
  `convert_ref`, `convert_mut`, `empty`, `from_fn`, `once`, `once_with`,
  `repeat`, `repeat_with`, `successors`), `windows_mut`,
  `IntoStreamingIterator` and double-ended traits are not provided.
  Once `fuse()` reaches the end, its size hint is exactly zero even if the
  source could resume.

The safe API is the compatibility target. This crate does not expose
tree-sitter's raw C ABI (`TSParser*` / `c_lib`) or generator interfaces;
the workspace's own C99 ABI lives in [`crates/tensor-ffi`](../tensor-ffi/CONTRACT.md).

## Quickstart

The examples assume `features = ["all-languages"]` (the doc-tests run with it).
Pick a language by name, file path or extension, then parse and print:

```rust
use tensor_syntax::{Language, LanguageBundle};

let json = Language::named("json").expect("shipped grammar");
let tree = json.parse("[1, true]");
assert_eq!(tree.root_node().to_sexp(), "(document (array (number) (true)))");
assert!(!tree.has_error());

assert_eq!(
    Language::from_path("src/main.rs").expect("by extension").name(),
    Some("rust")
);
let toml = LanguageBundle::builtins()
    .from_path("Cargo.lock")
    .expect("unambiguous")
    .expect("by exact file name");
// The pinned TOML grammar is ABI 13; like the reference, `name()` reports
// names only for ABI 15 languages.
assert_eq!(toml.name(), None);
assert_eq!(toml.parse("a = 1\n").root_node().kind(), "document");
```
Walk the tree: nodes expose kind, byte span, children and field names; a
cursor visits every node in preorder.

```rust
use tensor_syntax::Language;

let src = "fn add(a: i32) -> i32 { a + 1 }";
let tree = Language::RUST.parse(src);
let item = tree.root_node().named_child(0).expect("item");
assert_eq!(item.kind(), "function_item");
let name = item.child_by_field_name("name").expect("name field");
assert_eq!(name.utf8_text(src.as_bytes()).expect("utf8"), "add");

assert_eq!(tree.nodes_of_kind("function_item").len(), 1);
assert_eq!(item.named_child_count(), 4);
```

Query with tree-sitter query syntax (S-expression patterns and `@captures`):

```rust
use tensor_syntax::{Language, Query, QueryCursor, StreamingIterator};

let src = "fn kept() {}\nfn other() {}";
let tree = Language::RUST.parse(src);
let names: Vec<_> = tree
    .query("(function_item name: (identifier) @name)")
    .expect("query compiles")
    .iter()
    .map(|m| m.get("name").expect("capture").utf8_text(src.as_bytes()).expect("utf8"))
    .collect();
assert_eq!(names, ["kept", "other"]);

// The same through the explicit Query/QueryCursor shape.
let query = Query::new(&tree.language(), "(function_item) @f").expect("query compiles");
assert_eq!(QueryCursor::new().matches(&query, tree.root_node(), src).count(), 2);
```

Edit and reparse: describe the replaced byte range, then reparse the new
text with the edited tree as the old tree. The result equals a fresh parse.

```rust
use tensor_syntax::{InputEdit, Language};

let old = "fn a() { one(); }";
let new = "fn a() { two(); }";
let mut tree = Language::RUST.parse(old);
let start = old.find("one").expect("call");
tree.edit(&InputEdit {
    start_byte: start,
    old_end_byte: start + "one".len(),
    new_end_byte: start + "two".len(),
    ..Default::default()
});
let tree = tree.reparse(new);
assert_eq!(tree.root_node().to_sexp(), Language::RUST.parse(new).root_node().to_sexp());
```

Malformed input still yields a complete tree; `has_error()` reports it and the
S-expression shows `ERROR` / `MISSING` nodes where recovery happened.

## Roster

48 languages in `catalog.tsv`: 35 `core` primary grammars, six `compat`
older-reference schema variants, and seven `extended` grammars (`graphql`, `make`,
`solidity`, `glsl`, `diff`, `regex`, `nix`). TypeScript ships `typescript` and
`tsx`; OCaml ships three grammars. Each `core` or `compat` row declares its own
`lang-<name>` feature (`all-languages` enables every `core`/`compat` row);
`extended` rows omit Cargo features and embed via
`TENSORAST_EMBED_LANGUAGES` or load from the store.
Name, then the file extensions (and exact file names) that select it:

| name | selected by |
| --- | --- |
| rust | .rs |
| python | .py .pyi |
| javascript | .js .mjs .cjs .jsx |
| typescript | .ts .mts .cts |
| tsx | .tsx |
| go | .go |
| java | .java |
| c | .c .h |
| cpp | .cc .cpp .cxx .hpp .hh .hxx .ipp .cu .cuh |
| csharp | .cs |
| kotlin | .kt .kts |
| ruby | .rb, Gemfile, Rakefile |
| php | .php |
| swift | .swift |
| dart | .dart |
| moonbit | .mbt .mbti .mbtx |
| lua | .lua |
| bash | .sh .bash .zsh |
| zig | .zig |
| scala | .scala .sc |
| haskell | .hs |
| elixir | .ex .exs |
| julia | .jl |
| perl | .pl .pm |
| r | .r .R |
| hcl | .hcl |
| ocaml | .ml |
| `ocaml_interface` | .mli |
| `ocaml_type` | (by name only) |
| json | .json |
| html | .html .htm |
| css | .css |
| yaml | .yaml .yml |
| toml | .toml, Cargo.lock |
| protobuf | .proto |
| `yaml_v0_5_0`, `go_v0_20_0`, `javascript_v0_20_1`, `typescript_v0_20_3`, `tsx_v0_20_3`, `python_v0_20_4` | (by name only; older pins) |
| graphql (`extended`) | .graphql .gql |
| make (`extended`) | .mk .mak, Makefile, makefile, `GNUmakefile` |
| solidity (`extended`) | .sol |
| glsl (`extended`) | .glsl .vert .frag .comp .geom .tesc .tese |
| diff (`extended`) | .diff .patch |
| regex (`extended`) | (by name only) |
| nix (`extended`) | .nix |

`#!` interpreter lines and a small set of leading openers also select
(`Language::from_source`). The table is `SPECS` in code:

```rust
use tensor_syntax::{Language, SPECS};

assert_eq!(SPECS.len(), 48);
assert!(SPECS.iter().all(|spec| Language::named(spec.name).is_some()));
assert_eq!(Language::all().len(), SPECS.len());
```

## Data-file model

One language file per grammar, zero per-language code. `grammar.json`, an
optional `scanner.json` (declarative external-token rules) and query packs
compile into one `<name>.tlang` through `tensor_engine::recipe::build`, which
the repository writer (`dump` example) and `store::add` share, so the same
inputs give the same bytes. Shipping a language means a `catalog.tsv` row and
a recipe (plus a `lang-<name>` feature for `core`/`compat` rows), never parsing
code. The same engine runs every language.

By default, the embedded file is inflated at build time and aligned to 8 bytes
in place (zero-copy views never depend on linker placement); its
build-time-verified SHA-256 is the artifact digest. With feature
`embed-compressed`, enabled `lang-<name>` files are embedded as `.tlang.gz`
bytes instead (cutting embedded payload size ~7×) and inflated lazily once on
first activation of each language, while retaining the same build-time
uncompressed TALANG `artifact_digest`.
The build script does not validate language files: a file written before a
wire-format change is refused at load time, and `tests/roster.rs` names it, the
loader's reason and the regeneration command. `Language::from_bytes` loads a
caller's file (gzip or raw) and hashes it on the first `artifact_digest` call,
as does a caller-supplied `LanguageArtifact::Embedded` or `Owned` entry. A
gzip file inflates into exactly its trailer-declared size. It is refused as
malformed when its stream disagrees with the `CRC32` or `ISIZE` trailer, when
bytes sit between the final DEFLATE block and the trailer, when a reserved
header flag is set or the header CRC is wrong, or when a Huffman code is
over-full or incomplete (a lone one-bit code, or no distance codes, is allowed).
A language file whose trailer declares more than the engine's 256 MiB
materialization limit is refused before any buffer is allocated, and the
buffer itself is reserved fallibly.

## Distribution: recipes, store and features

- **Recipe** (repository root `recipes/<name>.recipe`, staged into packaged
  `recipes/<name>.recipe` with `@file` inputs under `recipes/<name>/`; format
  in `src/store/recipe.rs`): ABI, version, upstream sources (`source git` at
  immutable 40-character lowercase hexadecimal commit SHAs; no `crate` or `npm`
  sources are accepted) and every input's SHA-256. `@file`
  inputs are TensorAST-authored (`scanner.json`, tags packs) resolved directly
  from `grammars/` in a checkout and staged into packaged `recipes/<name>/` for
  archive builds. `build.rs` refuses a row without a recipe or feature, a
  recipe without a row, and a bundled file that differs from its line.
- **Store**: `<root>/v<LANGFILE_VERSION>/<key>.tlang` and `<key>.LICENSE`, where
  `<key>` (`store::cache_key`) hashes `(LANGFILE_VERSION, pkg_version, recipe
  name, abi, version, non-License input roles + SHA-256s)`; root
  `TENSORAST_STORE`, else the user cache (`$XDG_CACHE_HOME` or `~/.cache`,
  `~/Library/Caches`, `%LOCALAPPDATA%`) plus `tensorast`. Install writes a
  temporary file, syncs it, makes it read-only and links it into place; an
  existing file is re-verified, never rewritten. No locks.
- **`store::add`** (feature `add`; CLI `tensorast add <name>...|--all [--from
  <dir|url>]`, `path [<name>...]`, `list`, feature `cli`): keep a verified
  installed file, else take a valid `<key>.tlang` from a mirror, else fetch
  only the pinned inputs (mirrors, then raw git files via batched
  `curl --compressed`), verify input SHA-256s, compile, validate the compiled
  image and query packs, and install. Licences go first; `TENSORAST_NO_FETCH`
  forbids downloads, and directory/`file://` mirrors still work.
- **`Language::load_installed(name)`** never fetches, compiles or eagerly
  hashes (`artifact_digest` hashes lazily on demand); `mmap` maps each path
  once per process. `NotInstalled` names `tensorast add`.
- **Build resolution** per enabled `lang-<name>`: `TENSORAST_LANG_DIR`
  (`<key>.tlang`, `<name>.tlang.gz`, `<name>.tlang`), then the store, then an
  automatic `tensorast add` (installer under `<root>/tools/`, offline then
  online; `TENSORAST_BOOTSTRAP=1` and `DOCS_RS` embed nothing). Every file's
  header and embedded `grammar_digest` are verified on every build, and
  `.cargo/config.toml` points `TENSORAST_LANG_DIR` at `src/languages` so
  checkout builds never fetch. A `<name>.tlang(.gz)` from a directory holding
  `receipts.tsv` (required in the checkout's `src/languages`, written by
  `scripts/regenerate-language-files.sh`) must also match its receipt: the
  version-independent receipt key (omits the crate version), every per-input
  row digest, and its raw SHA-256, so a scanner or query pack change or a
  corrupted receipt row refuses the stale file by name. In a checkout, every
  input `dump.rs` reads under `grammars/<dir>` is also verified against the
  recipe. Verified bytes are staged in `OUT_DIR` before embedding. Other
  directories keep the header check alone. Feature `embed-compressed` keeps resolved
  `.tlang.gz` files compressed in the binary (and deterministically gzips raw
  store `.tlang` files at build time) instead of inflating them into `OUT_DIR`.
- **Failure**: one paragraph naming the languages, the store,
  `TENSORAST_LANG_DIR`, `tensorast add` and why the automatic add stopped. A
  roster language whose file is not embedded refuses with `NotEmbedded`, naming
  `lang-<name>`, `all-languages`, and `load_installed` for `core`/`compat` rows,
  or `tensorast add`, `load_installed`, and `TENSORAST_EMBED_LANGUAGES` for
  `extended` rows.
- **Notices**: `third_party_notices()` is `(language, licence)` for every
  embedded language whose recipe pins a licence (all 48 catalog languages
  currently pin one).

## Tags

`tags` mirrors `tree-sitter-tags` 0.27.1, the release pairing with runtime
0.27.1: `TagsConfiguration::new(Language, &str, &str)`, `syntax_type_name(&self,
u32) -> &str`, public `language`/`query` fields, `TagsContext::new()`,
`Default`, `parser(&mut self) -> &mut Parser`, and `generate_tags<'a>(&'a mut
self, &'a TagsConfiguration, &'a [u8], Option<&'a AtomicUsize>) -> Result<(impl
Iterator<Item = Result<Tag, Error>> + 'a, bool), Error>` with the reference's
five `Error` variants and eight `Tag` fields. `Tag` adds `syntax_type`, the
id's name, and `Error::Regex` carries its reason string because this crate links
no regex crate; `syntax_type_name` returns `""` past the table where the
reference panics. `Tree::tags()` is a convenience over the same core. Honoured
operators: `#strip!` (a bounded pattern subset, refused otherwise),
`#select-adjacent!` and `#is-not? local` (lexical resolution over the locals
query); `#is? local` and the cancellation flag are inert in 0.27.1. The probes
and frozen transcripts live in `corpora/engine-tags-v1/README.md`.

## Invariants

- Every shipped artifact loads through the same validated engine format and
  runtime; there is no legacy or per-language parser path.
- Activated built-ins retain the SHA-256 of their embedded payload, computed at
  build time. Supplied and store-loaded artifacts hash their payload on the
  first `artifact_digest` request. Store files are named by `store::cache_key`.
- Trees retain their language and source ownership independently of later
  parser language switches.
- Public nodes include required anonymous tokens and extras, with stable kind,
  field, span, point and error metadata.
- Empty included-range configuration selects the whole document; a nonempty
  zero-width window selects nothing. Failed setters preserve prior
  configuration.
- UTF-16 and custom-decoding entrypoints preserve original-encoding coordinates
  and distinguish invalid input from valid replacement characters.
- Edits and queries operate on the authoritative tree and never silently switch
  grammar or language.
- Language-specific behavior lives in artifacts and query packs, never in
  facade dispatch on a language name.
- Tag coordinates are the canonical text's, so an encoded tree reports the same
  tags as the same text parsed natively.
- Four owner-approved leaves sit outside the forbidden-unsafe facade; see
  [Unsafe boundary](#unsafe-boundary).
- Query iterators resume the engine traversal on demand. A match may require a whole
  subtree or the whole search scope (finite limits, for example). Callback-controlled
  execution publishes only a complete successful batch. Capture slices remain valid
  across advances; match IDs and removal are local to an execution.

## Selection versus source metadata

`selection_name()` is the stable host/bundle identity used by indexing,
persistence and `CodeMode`. The reference-compatible `name()`, `abi_version()` and
`metadata()` report the source grammar declaration, not the selection label or
its package version. Older source ABIs expose neither a public name nor version
metadata (the TOML ABI-13 example above). A roster handle carries no grammar of
its own: every metadata query (`name`, `abi_version`, `metadata`,
`node_kind_for_id`, `field_name_for_id`, `next_state`, supertypes, prepared and
artifact identity) reads its shipped language file, decoded once per process
alongside cached `PACKS` and `TAG_CONFIGS`, so a dormant handle answers what an
activated one does. `LanguageBundle::builtins()` entries reuse that same decode,
so they compare equal to the activated roster handle. Any other bytes, even an
equal copy or a prefix of the shipped file, are decoded and validated as
supplied data and compare unequal.

## Error model

- `Parser::set_language` reports `LanguageError::{Version, NotParseable}`.
- Activation retains byte/reason diagnostics in `LanguageActivationError`.
- Supplied-artifact and catalog loading use `LanguageLoadError` and
  `LanguageBundleError`.
- Query compilation returns `QueryError` with kind and source position.
- Invalid included ranges return `IncludedRangesError(usize)`, a tuple struct
  whose field is the index of the first invalid range (reference shape);
  invalid span compilation returns `CompileSpanError`.
- Tags failures use `tags::Error` (the reference's variants) from an explicit
  configuration and `TagsError::{NoPack, Refused}` from `Tree::tags()`.
- Store operations return `StoreError { kind, detail, fix }`; kinds
  `UnknownLanguage`, `NoRoot`, `NotInstalled`, `Io`, `Fetch`, `Compile`,
  `Digest` (bytes differ from the pin; never replaced) and `Refused`.
- The compatibility `Parser::parse` shape returns `Option<Tree>`: `None` means
  no language or an engine refusal. Controlled entrypoints keep the structured
  refusal.

A syntax-error tree is a valid parse result and is distinct from a refused
call. A decoder protocol violation refuses with an encoding error and publishes
nothing; a negative scalar becomes an INVALID lexical atom rather than a panic.

## Determinism

For identical language artifacts, input, ranges, query settings and control
decisions, public output is deterministic. Catalog order is roster or descriptor
order; capture order follows the query executor contract. Cached activation must
not change coordinates, output order or error behavior.

## Fuel, cancellation and call boundary

Every operation is synchronous and caller owned. `ParseOptions`, timeouts,
cancellation flags, query limits and engine `Invocation` values share explicit
call permission. Logger and progress callbacks execute inside the triggering
call. No host thread, watcher or background loop is created. DOT output is
emitted within the initiating parse or explicit tree call; no trace daemon.
A parse writes its graph only after its final cancellation, timeout and
progress check, so a refused parse writes nothing. Once writing starts it
cannot be cancelled; a write error refuses the parse (`Resource` at `Publish`)
and may leave a partial graph.
Destruction, lazy access and activation costs belong to the triggering call.

## Unsafe boundary

The facade and the engine forbid unsafe code. Four owner-approved leaves live
outside the facade module:

- `src/lib.rs` `logger::LoggerSlot`: one audited `unsafe impl Sync`. Shared
  access exposes only the opaque `FnMut` trait object, never its concrete
  captures; calling or replacing it needs an exclusive mutable borrow. This
  holder must not be generalized to concrete callback types.
- `src/capture_names.rs`: retains immutable boxed query names through shared
  ownership and stores a private erased-lifetime view so the public const getter
  can borrow names from its holder. Every clone retains the owners; views drop
  first; no string or static reference escapes.
- `src/arena.rs`: the chunked bump arena behind `QueryMatch::captures`. Each
  `QueryCursor` keeps capture slots typed with an erased lifetime (lifetimes
  never change layout) and hands out `&'cursor [QueryCapture<'tree>]` slices
  with `'tree: 'cursor`. Chunks are only written past every earlier slice
  through spare capacity, and are reused or freed only by a reset that needs
  `&mut` access to the cursor, so no slice outlives its slots. Two `unsafe`
  blocks: the slot write and the slice view.
- `src/store/map.rs` (feature `mmap`): one `memmap2::Mmap::map` over a store
  file, sound because store files are written to a unique temporary file, made
  read-only before linking into place and never rewritten (hand edits void it);
  the mapping is leaked and cached per path.

Move/clone/thread tests and Miri cover the first two, the `arena` unit tests
under Miri the third, and `tests/store.rs` with `mmap` the fourth.

## Feature flags

Cargo unifies features across the dependency graph, so one crate that enables
`embed-compressed` compresses every language file embedded in that build. Only
final binaries and host packages enable it; a library leaves it off and never
turns it on by default. The workspace end products forward it as their own
opt-in `embed-compressed` feature: `tensor-node` (the N-API cdylib),
`tensor-codemode` (the `tensor-codemode` binary) and `tensor-measure`.
`identity-reopen` never activates a language, so it links no language file
and has no such feature. The cost is memory: each activated language's
inflated file stays on the heap until the process exits (the 40-image Alpha
checkpoint total was about 121 MiB, see [wire format](../../docs/architecture/wire-format.md)),
where a raw build reads it from the binary's read-only data.

- `default = ["engine-compiler"]`: full query regex compiler, so `#match?`
  predicates outside the bounded subset can use Unicode classes and richer syntax.
- `--no-default-features`: compiler-free runtime. Language loading, prepared
  query packs and the bounded-regex subset still work. The subset includes
  grouped alternatives, optional groups and scalar dots with repetition.
  All shipped query sources compile in this mode; this is not full regex parity.
- `lang-<name>` per `core` or `compat` row in `catalog.tsv` and
  `all-languages` embed languages (none by default); `extended` rows embed
  only via `TENSORAST_EMBED_LANGUAGES` (comma-separated names, `core`, `compat`,
  `extended`, or `all`) or load from the store. `embed-compressed` embeds
  enabled payloads gzip-compressed for smaller binaries with lazy one-time
  inflation on first use; `add` (`store::add`), `cli` (the `tensorast` binary),
  `mmap` (mapped loads).

Dependencies: `tensor-digest` (artifact digests), `tensor-engine` (the only
syntax authority), optional `memmap2` (`mmap`); gzip language files inflate
natively (`src/facade/gzip.rs`, shared with `build.rs`). Unix DOT output (`print_dot_graph` / `print_dot_graphs`)
takes `&impl std::os::fd::AsFd` where the reference takes `&impl AsRawFd`, so a
type that implements only `AsRawFd`, or a bare `RawFd`, does not compile. On
Windows they take `&impl std::os::windows::io::AsHandle` where the reference
takes `&impl AsRawHandle`, so a bare `RawHandle` does not compile. Each call
duplicates the descriptor or handle with `try_clone_to_owned`, keeping
`#[forbid(unsafe_code)]` on `facade`. Like the reference's `fdopen(fd, "a")`,
output is appended to the end of a seekable file, and `print_dot_graphs`
ignores a descriptor that refuses writes, such as a read-only file. Downloads
run the `curl` program; no HTTP or TLS crate is linked. This crate never depends on a
tree-sitter runtime.

## Build and regenerate

When grammar, scanner or query inputs change, first refresh the affected recipes
with `python3 scripts/generate-recipes.py [names]`. The recipes pin the input
SHA-256s. Then regenerate the language files from the same inputs. The script
validates each image and updates both the compressed file and its receipt:

```sh
sh scripts/regenerate-language-files.sh            # all core/compat rows
sh scripts/regenerate-language-files.sh rust json  # named rows only
```

The gzip *bytes* are reproducible only on the same gzip implementation; across
hosts compare the raw `target/langfile/<name>.tlang` SHA-256s.
`sh scripts/check_language_files.sh` rebuilds every row under
`target/langfile/staged` (`regenerate-language-files.sh --stage-images`) and
fails if any shipped image's decompressed SHA-256 or `receipts.tsv` differs
from the fresh build.

Examples: `cargo run -p tensor-syntax --example parse_query` (selection, parse,
query), `cargo run -p tensor-syntax --example sexp -- FILE` (prints FILE's tree
as text, grammar chosen from the file name) and `examples/consumer.rs`, the
worked example of the whole advertised surface.

## Tests

- `tests/api.rs` and `tests/api/`: public compatibility, encodings, parser
  controls, node edits, query streams, caller-supplied languages, shared family
  checks, per-language contracts, and the `tags_dropin` reference-style program
  and strip-quantifier `ReDoS` guard. It runs with or without `engine-compiler`;
  only tests that build their own grammar require the compiler.
- `tests/roster.rs` and `tests/roster/`: every shipped image loads and carries
  exactly its grammar's query packs. Frozen vocabularies, TSDUMP/2 corpora,
  recovery pins, and TAGS/2 transcripts check public behavior against the oracle.
  The roster-wide comparisons report every language's gap in one run.
- `tests/support/`: shared ordered test lanes, parser setup, and checkout or
  SDK-store artifact loading.
- `tests/query_names.rs`: query-name views survive owner moves, clones and
  thread handoff (the `src/capture_names.rs` leaf).
- `tests/native.rs`: native `try_parse`/`try_reparse`, query, unembedded refusal,
  and the tags-backed `defs`/`calls` projections.
- `tests/store.rs` (features `add`, `all-languages`, optionally `mmap`; no
  network): recipe round trip and refusals, recipe inputs equal `grammars/`,
  notices, json compiled from a mirror to a validated store artifact parsing
  like the embedded file, tampered inputs/outputs/store files refused, no
  rewrite, and eight concurrent installers leaving one complete file.
- `tests/gzip.rs` (no features): the native gzip module on its own:
  deterministic compressor round trips, every shipped image inflating and
  round-tripping, and refusal of truncated input, wrong `CRC32`/`ISIZE`
  trailers, bad header flags and header CRC, bad stored, fixed and dynamic
  blocks, and bytes between the final block and the trailer.
- `build.rs` itself: catalog rows, recipes, features and bundled files must
  correspond; every embedded file must carry a valid `.tlang` header and
  `grammar_digest` matching its `GrammarJson` input.

These checks do not replace packaged execution on every native host, complete
latency qualification or the paired release examples.

## Status and limits

Alpha, unpublished. No latency claim appears here: complete-call sub-1ms
qualification is open, and first use (activation, cold tables) is charged to the call.

Parity is measured by `tests/roster.rs`, not asserted by this document. Known
divergences at this alpha are recorded row by row, with evidence paths, in
`docs/KNOWN_ISSUES.md` and `docs/known-issues/api-packaging-and-stack.md`: public parser
state graphs and lookahead order, query error text,
directive patterns under byte/point windows, several recovery shapes, changed
ranges, progress-cadence differences and the perf-corpus rows.

Distribution limits: tests cover only the mirror path of `add`, on Linux and
Windows CI; downloads, the build-script bootstrap and the `write_once` rename
fallback for file systems without hard links are untested.

Not claimed: API presence is not complete drop-in qualification; no tree-sitter
raw C ABI (`c_lib` / `TSParser*`), WASM engine replacement, arbitrary
application migration or language-standard compiler behavior; no preprocessing,
type checking, macro execution or evaluation; no semantic-write authority beyond
what evidence, ambiguity and the explicitly supported operations allow. `c_lib`
is not mirrored: tree-sitter's raw C ABI is out of scope (the workspace's own C99
ABI is provided by [`crates/tensor-ffi`](../tensor-ffi/CONTRACT.md)). For verified workspace parity, latency, and SDK runs, see
[`docs/BENCHMARKS.md`](../../docs/BENCHMARKS.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md) in the repository root.
See the repository root `NOTICE.md` and
`THIRD-PARTY-GRAMMARS.md` for license status; publication is not authorized.
