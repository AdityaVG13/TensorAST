//! Content-addressed, concurrent per-grammar compilation cache for integration tests.
//!
//! Each unique `(compiler_fingerprint, grammar_json, scanner_json)` compiles at most once per
//! process (and across runs via a compiler-fingerprinted `.tlang` cache under `CARGO_TARGET_DIR`
//! or the system temp dir), eliminating hundreds of redundant LR(1)+lexgen compilations while
//! auto-invalidating on any compiler, lexer-generator, scanner, or wire-format source change.

#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tensor_engine::compile::CompileError;
use tensor_engine::sha256::{hex, sha256};
use tensor_engine::Language;

type Entry = Arc<OnceLock<Option<Arc<Vec<u8>>>>>;

static CACHE: OnceLock<Mutex<HashMap<[u8; 32], Entry>>> = OnceLock::new();
static COMPILER_FP: OnceLock<[u8; 32]> = OnceLock::new();
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn collect_files(root: &Path, out: &mut Vec<PathBuf>) {
    if root.is_file() {
        out.push(root.to_path_buf());
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|d| d.path()))
        .collect();
    children.sort();
    for path in children {
        if path.is_dir() {
            collect_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn compiler_fingerprint() -> [u8; 32] {
    *COMPILER_FP.get_or_init(|| {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let roots = [
            "compile",
            "compile.rs",
            "grammar",
            "grammar.rs",
            "langfile",
            "langfile.rs",
            "language.rs",
            "lexer",
            "lexer.rs",
            "lexgen",
            "lexgen.rs",
            "lib.rs",
            "lr",
            "lr.rs",
            "parse/deferred",
            "parse/deferred.rs",
            "resolve",
            "resolve.rs",
            "scan",
            "scan.rs",
            "states.rs",
            "table.rs",
            "vocab",
            "vocab.rs",
        ];
        let mut files = Vec::new();
        for name in roots {
            let path = src.join(name);
            if path.exists() {
                collect_files(&path, &mut files);
            }
        }
        files.sort();
        files.dedup();
        let mut buf = Vec::with_capacity(files.len() * 64);
        for path in &files {
            if let Ok(rel) = path.strip_prefix(&src) {
                buf.extend_from_slice(rel.to_string_lossy().as_bytes());
                buf.push(0);
            }
            if let Ok(bytes) = std::fs::read(path) {
                buf.extend_from_slice(&sha256(&bytes));
            }
        }
        sha256(&buf)
    })
}

fn cache_key(grammar: &str, scanner: Option<&str>) -> [u8; 32] {
    let fp = compiler_fingerprint();
    let g_hash = sha256(grammar.as_bytes());
    let mut material = Vec::with_capacity(97);
    material.extend_from_slice(&fp);
    material.extend_from_slice(&g_hash);
    if let Some(sc) = scanner {
        material.push(1);
        material.extend_from_slice(&sha256(sc.as_bytes()));
    } else {
        material.push(0);
    }
    sha256(&material)
}

fn cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("TENSOR_TEST_LANG_CACHE") {
        return PathBuf::from(dir);
    }
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR") {
        PathBuf::from(target).join("tensor-test-lang-cache")
    } else {
        std::env::temp_dir().join("tensor-test-lang-cache")
    }
}

fn persist(key: &[u8; 32], bytes: &[u8]) {
    let dir = cache_dir();
    if std::fs::create_dir_all(&dir).is_ok() {
        let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!("{}.{}.{}.tmp", hex(key), std::process::id(), n));
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join(format!("{}.tlang", hex(key))));
        }
    }
}

/// Runtime-only fixtures: a cached, validated wire-loaded owner standing in for
/// `tensor_engine::compile_grammar_json`. It is never the in-memory compiler output;
/// compiler-vs-loaded controls use [`compile_pair`].
pub fn compile_grammar_json(
    grammar: &str,
    scanner: Option<&str>,
) -> Result<Language, CompileError> {
    let key = cache_key(grammar, scanner);
    let slot = {
        let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let mut guard = map.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(
            guard
                .entry(key)
                .or_insert_with(|| Arc::new(OnceLock::new())),
        )
    };
    let mut first_load = None;
    let cached = slot.get_or_init(|| {
        let dir = cache_dir();
        let file = dir.join(format!("{}.tlang", hex(&key)));
        if let Ok(bytes) = std::fs::read(&file).map(Arc::new)
            && let Ok(language) = Language::from_shared_bytes(Arc::clone(&bytes))
        {
            first_load = Some(language);
            return Some(bytes);
        }
        let Ok(lang) = tensor_engine::compile_grammar_json(grammar, scanner) else {
            return None;
        };
        let bytes = lang.to_bytes();
        persist(&key, &bytes);
        Some(Arc::new(bytes))
    });
    if let Some(language) = first_load {
        return Ok(language);
    }
    if let Some(bytes) = cached
        && let Ok(lang) = Language::from_shared_bytes(Arc::clone(bytes))
    {
        return Ok(lang);
    }
    tensor_engine::compile_grammar_json(grammar, scanner)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&sha256(bytes))
}

/// Compiler-vs-loaded control: the real in-memory compiler output (never read back
/// from a cache) and its wire-loaded twin, checked for equivalent behavior.
pub fn compile_pair(grammar: &str, scanner: Option<&str>) -> (Language, Language) {
    let compiled = tensor_engine::compile_grammar_json(grammar, scanner).expect("grammar compiles");
    let bytes = compiled.to_bytes();
    persist(&cache_key(grammar, scanner), &bytes);
    let loaded = wire_twin(&compiled, &bytes);
    (compiled, loaded)
}

/// Loads `bytes` (the encoding of `compiled`) and checks the loaded owner against it.
/// The returned owner is untouched: every lazy wire plan is still unmaterialized, so
/// callers exercise first-use plan decoding. Plan, identity and round-trip checks run
/// on a separate wire owner of the same bytes: hashing the identity decodes every plan.
pub fn wire_twin(compiled: &Language, bytes: &[u8]) -> Language {
    let loaded = Language::from_owned_bytes(bytes.to_vec()).expect("language decodes");
    assert_loaded_matches_compiled(compiled, &loaded);
    let check = Language::from_owned_bytes(bytes.to_vec()).expect("language decodes");
    assert_deferred_plans_match(compiled, &check);
    assert_eq!(
        check.prepared_identity(),
        compiled.prepared_identity(),
        "prepared_identity {}",
        compiled.name
    );
    assert_wire_round_trip(&check, bytes, &compiled.name);
    loaded
}

/// Decodes every wire plan of `check` and compares its public summary with the
/// compiled plan. `DeferredTables` equality cannot be used: the compiler-only
/// `symbols` list is not serialized, so a wire owner always carries it empty.
pub fn assert_deferred_plans_match(compiled: &Language, check: &Language) {
    let name = &compiled.name;
    assert_eq!(check.deferred.len(), compiled.deferred.len(), "deferred plans {name}");
    for decision in 0..u32::try_from(compiled.deferred.len()).expect("plan count") {
        assert_eq!(
            check.deferred.summary(decision),
            compiled.deferred.summary(decision),
            "deferred plan {decision} {name}"
        );
    }
}

/// Compares every representation-independent field of compiled and wire-loaded
/// languages. `table`, `lexer`, `scanner` (which embeds `Regex::tables: LexTables`),
/// and `deferred` (eager `DecisionPlan`s vs lazy `WirePlans`) differ by storage layout
/// between compiler output and packed `.tlang` images, so they are verified by parse,
/// controlled-parse, and query behavior instead of structural equality.
pub fn assert_loaded_matches_compiled(compiled: &Language, loaded: &Language) {
    let name = &compiled.name;
    assert_eq!(loaded.name, compiled.name, "name {name}");
    assert_eq!(loaded.grammar_digest, compiled.grammar_digest, "grammar_digest {name}");
    assert_eq!(loaded.metadata(), compiled.metadata(), "metadata {name}");
    assert_eq!(loaded.grammar_abi, compiled.grammar_abi, "grammar_abi {name}");
    assert_eq!(loaded.symbols, compiled.symbols, "symbols {name}");
    assert_eq!(loaded.fields, compiled.fields, "fields {name}");
    assert_eq!(loaded.supertypes, compiled.supertypes, "supertypes {name}");
    assert_eq!(loaded.subtypes, compiled.subtypes, "subtypes {name}");
    assert_eq!(loaded.public_symbols, compiled.public_symbols, "public_symbols {name}");
    assert_eq!(loaded.lookup_symbols, compiled.lookup_symbols, "lookup_symbols {name}");
    assert_eq!(loaded.grammar_visible, compiled.grammar_visible, "grammar_visible {name}");
    assert_eq!(loaded.productions, compiled.productions, "productions {name}");
    assert_eq!(loaded.public_states, compiled.public_states, "public_states {name}");
    assert_eq!(loaded.queries, compiled.queries, "queries {name}");
}

/// Wire round trip: re-encoding the loaded owner reproduces the image exactly, and
/// loading it again yields the same prepared identity.
pub fn assert_wire_round_trip(loaded: &Language, bytes: &[u8], label: &str) {
    let encoded = loaded.to_bytes();
    assert!(encoded == bytes, "wire round trip {label}");
    let reloaded = Language::from_owned_bytes(encoded).expect("language reloads");
    assert_eq!(
        reloaded.prepared_identity(),
        loaded.prepared_identity(),
        "reloaded prepared_identity {label}"
    );
}

type LanguagePair = Arc<(Language, Language)>;
type RepoSource = (String, Option<String>);
type Slots<T> = OnceLock<Mutex<HashMap<String, Arc<OnceLock<T>>>>>;

fn slot<T>(slots: &'static Slots<T>, key: &str) -> Arc<OnceLock<T>> {
    let mut map = slots
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(map.entry(key.to_owned()).or_default())
}

#[derive(Default)]
struct RepoFixture {
    source: OnceLock<RepoSource>,
    pair: OnceLock<LanguagePair>,
}

fn repo_fixture(rel_dir: &str) -> Arc<RepoFixture> {
    static REPO: OnceLock<Mutex<HashMap<String, Arc<RepoFixture>>>> = OnceLock::new();
    let mut fixtures = REPO
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(fixtures.entry(rel_dir.to_owned()).or_default())
}

impl RepoFixture {
    fn source(&self, rel_dir: &str) -> &RepoSource {
        self.source.get_or_init(|| {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../grammars")
                .join(rel_dir);
            let grammar_path = dir.join("grammar.json");
            let grammar = std::fs::read_to_string(&grammar_path)
                .unwrap_or_else(|err| panic!("failed to read {}: {err}", grammar_path.display()));
            let scanner_path = dir.join("scanner.json");
            let scanner = match std::fs::read_to_string(&scanner_path) {
                Ok(data) => Some(data),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => panic!("failed to read {}: {err}", scanner_path.display()),
            };
            (grammar, scanner)
        })
    }
}

pub fn load_repo_grammar(rel_dir: &str) -> RepoSource {
    repo_fixture(rel_dir).source(rel_dir).clone()
}

pub fn with_repo_scanner<T>(rel_dir: &str, f: impl FnOnce(&str, &str) -> T) -> T {
    let fixture = repo_fixture(rel_dir);
    let (grammar, scanner) = fixture.source(rel_dir);
    let scanner = scanner
        .as_deref()
        .unwrap_or_else(|| panic!("missing scanner.json for {rel_dir}"));
    f(grammar, scanner)
}

/// Runtime pair cached per process under `key`, in a map of its own so a key shared
/// with a repo fixture can never return the repo fixture's pair: like
/// [`cached_repo_pair`], the fingerprinted wire-cached owner of `grammar` and its
/// reloaded twin, or with `TENSOR_TEST_LIVE_COMPILER` set the real compiler output
/// and its wire twin ([`compile_pair`]).
pub fn cached_pair(key: &str, grammar: &str, scanner: Option<&str>) -> LanguagePair {
    static PAIRS: Slots<LanguagePair> = OnceLock::new();
    Arc::clone(slot(&PAIRS, key).get_or_init(|| {
        if std::env::var_os("TENSOR_TEST_LIVE_COMPILER").is_some() {
            return Arc::new(compile_pair(grammar, scanner));
        }
        let runtime = compile_grammar_json(grammar, scanner).expect("grammar compiles");
        let loaded = wire_twin(&runtime, &runtime.to_bytes());
        Arc::new((runtime, loaded))
    }))
}

/// The real in-memory compiler output of a repo grammar, compiled at most once per
/// process (never read back from the wire cache).
pub fn live_repo_compiled(rel_dir: &str) -> Arc<Language> {
    static LIVE: Slots<Arc<Language>> = OnceLock::new();
    Arc::clone(slot(&LIVE, rel_dir).get_or_init(|| {
        let (grammar, scanner) = load_repo_grammar(rel_dir);
        Arc::new(
            tensor_engine::compile_grammar_json(&grammar, scanner.as_deref())
                .unwrap_or_else(|err| panic!("{rel_dir} compiles: {err:?}")),
        )
    }))
}

/// A repo grammar's owner for runtime fixtures that adjust it before taking its wire
/// twin: the fingerprinted wire-cached owner, or with `TENSOR_TEST_LIVE_COMPILER` set
/// the real compiler output ([`live_repo_compiled`]).
pub fn repo_owner(rel_dir: &str) -> Language {
    if std::env::var_os("TENSOR_TEST_LIVE_COMPILER").is_some() {
        return (*live_repo_compiled(rel_dir)).clone();
    }
    let fixture = repo_fixture(rel_dir);
    let (grammar, scanner) = fixture.source(rel_dir);
    compile_grammar_json(grammar, scanner.as_deref()).expect("grammar compiles")
}

/// Runtime repo fixture: the cached wire-loaded owner and its reloaded twin, so the
/// full-size repo grammars are not recompiled on every run. With
/// `TENSOR_TEST_LIVE_COMPILER` set it is the real compiler output and its wire twin
/// ([`compile_pair`]), turning every repo fixture into a compiler-vs-loaded control.
pub fn cached_repo_pair(rel_dir: &str) -> LanguagePair {
    let fixture = repo_fixture(rel_dir);
    Arc::clone(fixture.pair.get_or_init(|| {
        let (grammar, scanner) = fixture.source(rel_dir);
        if std::env::var_os("TENSOR_TEST_LIVE_COMPILER").is_some() {
            return Arc::new(compile_pair(grammar, scanner.as_deref()));
        }
        let runtime = compile_grammar_json(grammar, scanner.as_deref()).expect("grammar compiles");
        let loaded = wire_twin(&runtime, &runtime.to_bytes());
        Arc::new((runtime, loaded))
    }))
}

pub fn assert_pair_dump_digests(langs: &[&Language], cases: &[(&str, &str)], label: &str) {
    for (source, expected_hash) in cases {
        for language in langs {
            let tree = tensor_engine::parse::parse(language, source.as_bytes());
            let dump = tensor_engine::dump::dump2(&tree);
            assert_eq!(
                sha256_hex(dump.as_bytes()),
                *expected_hash,
                "{label} {source:?}\n{dump}"
            );
        }
    }
}

pub fn assert_pair_dumps_and_controlled(
    langs: &[&Language],
    cases: &[(&[u8], &str)],
    label: &str,
) {
    for &(source, expected) in cases {
        for language in langs {
            let ordinary = tensor_engine::dump::dump2(&tensor_engine::parse::parse(language, source));
            assert_eq!(ordinary, expected, "{label}");
            let controlled = tensor_engine::parse::parse_with_control(
                language,
                source,
                &[],
                None,
                &tensor_engine::control::Invocation::unlimited(),
            )
            .expect("controlled parse succeeds");
            assert_eq!(
                tensor_engine::dump::dump2(&controlled),
                expected,
                "controlled {label}"
            );
        }
    }
}

pub fn named_shape(node: tensor_engine::NodeRef<'_, '_>) -> String {
    let mut result = format!("({}", node.kind());
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i)
            && child.is_named()
        {
            result.push(' ');
            result.push_str(&named_shape(child));
        }
    }
    result.push(')');
    result
}
