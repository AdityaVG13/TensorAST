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

/// Drop-in cached replacement for `tensor_engine::compile_grammar_json` in runtime/parser tests.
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
        if std::fs::create_dir_all(&dir).is_ok() {
            let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let tmp = dir.join(format!(
                "{}.{}.{}.tmp",
                hex(&key),
                std::process::id(),
                n
            ));
            if std::fs::write(&tmp, &bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &file);
            }
        }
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

pub fn compile_pair(grammar: &str, scanner: Option<&str>) -> (Language, Language) {
    let compiled = compile_grammar_json(grammar, scanner).expect("grammar compiles");
    let loaded = Language::from_owned_bytes(compiled.to_bytes()).expect("language decodes");
    (compiled, loaded)
}

type LanguagePair = Arc<(Language, Language)>;
type RepoSource = (String, Option<String>);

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

pub fn cached_pair(key: &str, grammar: &str, scanner: Option<&str>) -> LanguagePair {
    let fixture = repo_fixture(key);
    Arc::clone(fixture.pair.get_or_init(|| Arc::new(compile_pair(grammar, scanner))))
}

pub fn cached_repo_pair(rel_dir: &str) -> LanguagePair {
    let fixture = repo_fixture(rel_dir);
    Arc::clone(fixture.pair.get_or_init(|| {
        let (grammar, scanner) = fixture.source(rel_dir);
        Arc::new(compile_pair(grammar, scanner.as_deref()))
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
