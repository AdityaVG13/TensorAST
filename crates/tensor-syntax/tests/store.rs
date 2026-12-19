//! The recipe store end to end, without network: recipe text, the shipped
//! recipes against the repository's inputs, `add` from a local mirror (the
//! `--from` path), the install invariants, and loading installed files.
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[path = "../src/facade/gzip.rs"]
mod gzip;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};
use tensor_syntax::store::{self, AddOptions, Recipe, Role, StoreErrorKind, recipe::hex};
use tensor_syntax::Language;

fn sha(bytes: &[u8]) -> [u8; 32] {
    tensor_engine::sha256::sha256(bytes)
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: impl AsRef<Path>) -> Vec<u8> {
    let path = path.as_ref();
    std::fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn scratch(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("store-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn mirror(tag: &str, files: &[(String, Vec<u8>)]) -> PathBuf {
    let dir = scratch(tag);
    for (name, bytes) in files {
        std::fs::write(dir.join(name), bytes).unwrap();
    }
    dir
}

fn json_inputs() -> Vec<(String, Vec<u8>)> {
    let dir = repo().join("grammars/json");
    ["grammar.json", "LICENSE", "queries/highlights.scm"]
        .iter()
        .map(|file| {
            let bytes = read(dir.join(file));
            (hex(&sha(&bytes)), bytes)
        })
        .collect()
}

fn decompressed_language(name: &str) -> Vec<u8> {
    let packed = read(repo().join(format!(
        "crates/tensor-syntax/src/languages/{name}.tlang.gz"
    )));
    gzip::inflate_gzip(&packed).unwrap()
}

fn offline(store: &Path, from: &[&Path]) -> AddOptions {
    AddOptions {
        store: Some(store.to_path_buf()),
        from: from.iter().map(|dir| dir.display().to_string()).collect(),
        fetch: false,
    }
}

fn json() -> &'static Recipe {
    store::recipe("json").expect("json recipe")
}

#[test]
#[allow(clippy::too_many_lines)]
fn recipe_text_round_trips_and_refuses_each_malformed_line() {
    for recipe in store::recipes() {
        assert_eq!(
            &Recipe::parse(&recipe.to_string()).unwrap(),
            recipe,
            "{}",
            recipe.name
        );
    }

    let sha = "0123456789abcdef0123456789abcdef01234567";
    let digest = "ab".repeat(32);
    let base = format!("name x\nsource git o/r {sha}\nfile grammar src/grammar.json {digest}\n");
    Recipe::parse(&base).expect("the base recipe parses");
    let cases: &[(String, usize, &str)] = &[
        (
            format!("{base}source crate tree-sitter-foo 0.1.0 {digest}\n"),
            4,
            "unknown source",
        ),
        (
            format!("{base}source crate example-grammar 0.1.0 {digest}\n"),
            4,
            "unknown source",
        ),
        (
            format!("{base}source npm @tree-sitter-grammars/tree-sitter-foo 0.1.0 {digest}\n"),
            4,
            "unknown source",
        ),
        (
            format!("{base}source git o/r v1.0.0\n"),
            4,
            "40-character lowercase hexadecimal commit SHA",
        ),
        (
            format!("{base}source git o/r 0123456789abcdef\n"),
            4,
            "40-character lowercase hexadecimal commit SHA",
        ),
        (
            format!("{base}source git o/r 0123456789ABCDEF0123456789ABCDEF01234567\n"),
            4,
            "40-character lowercase hexadecimal commit SHA",
        ),
        (
            format!("{base}source git o/r\n"),
            4,
            "malformed `source git` line",
        ),
        (
            format!("{base}source git o/r {sha} extra\n"),
            4,
            "malformed `source git` line",
        ),
        (
            format!("{base}source git o/r?x=1 {sha}\n"),
            4,
            "must be owner/name",
        ),
        (
            format!("{base}source git o/r#frag {sha}\n"),
            4,
            "must be owner/name",
        ),
        (
            format!("{base}source git o/r\\x {sha}\n"),
            4,
            "must be owner/name",
        ),
        (
            format!("{base}source git ../r {sha}\n"),
            4,
            "must be owner/name",
        ),
        (
            format!("{base}source git o/.. {sha}\n"),
            4,
            "must be owner/name",
        ),
        (
            format!("{base}source git ./r {sha}\n"),
            4,
            "must be owner/name",
        ),
        (
            format!("{base}source git o/. {sha}\n"),
            4,
            "must be owner/name",
        ),
        (
            format!("{base}file query tags src/tags.scm?x=1 {digest}\n"),
            4,
            "upstream path",
        ),
        (
            format!("{base}file query tags src/tags.scm#frag {digest}\n"),
            4,
            "upstream path",
        ),
        (
            format!("{base}file scanner @scanner.json?x=1 {digest}\n"),
            4,
            "plain file name",
        ),
        (
            format!("{base}file scanner @scanner.json#frag {digest}\n"),
            4,
            "plain file name",
        ),
        (
            format!("{base}file scanner @scanner.json%20 {digest}\n"),
            4,
            "plain file name",
        ),
        (
            format!("{base}file scanner @.hidden {digest}\n"),
            4,
            "plain file name",
        ),
        (
            format!("{base}frobnicate 1\n"),
            4,
            "unknown or malformed line",
        ),
        (
            format!("{base}output {digest}\n"),
            4,
            "unknown or malformed line",
        ),
        (
            format!("{base}file shader a.glsl {digest}\n"),
            4,
            "unknown file role",
        ),
        (
            base.replace("grammar.json ab", "grammar.json AB"),
            3,
            "not a SHA-256",
        ),
        (
            format!("{base}file grammar other/grammar.json {digest}\n"),
            4,
            "appears twice",
        ),
        (
            format!("{base}file query tags ../tags.scm {digest}\n"),
            4,
            "without `..`",
        ),
        (
            format!("{base}file scanner @dir/scanner.json {digest}\n"),
            4,
            "plain file name",
        ),
        (format!("{base}version 1.2\n"), 4, "MAJOR.MINOR.PATCH"),
        (format!("{base}source svn o/r 1\n"), 4, "unknown source"),
        (
            base.replace(&format!("source git o/r {sha}\n"), ""),
            0,
            "missing `source`",
        ),
        (
            base.replace(&format!("file grammar src/grammar.json {digest}\n"), ""),
            0,
            "missing `file grammar`",
        ),
    ];
    for (text, line, reason) in cases {
        let error = Recipe::parse(text).expect_err(text);
        assert_eq!(
            (error.line, error.reason.contains(reason)),
            (*line, true),
            "{text}: {error}"
        );
    }
}

#[test]
fn every_recipe_input_is_the_repository_input() {
    let notices = tensor_syntax::third_party_notices();
    for recipe in store::recipes() {
        let recipe_name = &recipe.name;
        if recipe.files.iter().any(|file| !file.bundled) {
            assert!(
                !recipe.sources.is_empty(),
                "{recipe_name} has non-bundled files but no source"
            );
        }
        assert!(
            recipe.sources.iter().all(|source| {
                let store::Source::Git { reference, .. } = source;
                reference.len() == 40
                    && reference
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            }),
            "{recipe_name} must pin 40-char lowercase hex git commit SHAs"
        );
        let name = &recipe.name;
        let on_disk =
            std::fs::read_to_string(repo().join("recipes").join(format!("{name}.recipe")))
                .expect("root recipe file");
        assert_eq!(
            &Recipe::parse(&on_disk).unwrap(),
            recipe,
            "{name} root recipe"
        );
        let spec = tensor_syntax::SPECS
            .iter()
            .find(|spec| spec.name == recipe.name)
            .expect("shipped recipe has a public roster entry");
        let dir = repo().join("grammars").join(spec.grammar);
        let grammar = recipe.file(&Role::Grammar).unwrap();
        assert_eq!(
            grammar.sha256,
            sha(&read(dir.join("grammar.json"))),
            "{name} grammar.json"
        );
        let scanner = dir.join("scanner.json");
        assert_eq!(
            recipe.file(&Role::Scanner).is_some(),
            scanner.exists(),
            "{name} scanner"
        );
        for file in &recipe.files {
            let local = match &file.role {
                Role::Scanner => vec![read(&scanner)],
                Role::Query(pack) => [dir.clone(), dir.parent().unwrap().to_path_buf()]
                    .iter()
                    .flat_map(|base| scm_files(base, &format!("{pack}.scm")))
                    .collect(),
                Role::License => {
                    let text = read(
                        repo().join(format!("crates/tensor-syntax/src/languages/{name}.LICENSE")),
                    );
                    let notice = notices.iter().find(|(language, _)| language == name);
                    let embedded = tensor_syntax::Language::named(name)
                        .is_some_and(|language| language.artifact_digest().is_some());
                    if embedded {
                        assert_eq!(
                            notice.map(|(_, text)| text.as_bytes()),
                            Some(&text[..]),
                            "{name} notice"
                        );
                    } else {
                        assert!(notice.is_none(), "{name} unembedded notice");
                    }
                    vec![text]
                }
                Role::Grammar => continue,
            };
            assert!(
                local.iter().any(|bytes| sha(bytes) == file.sha256),
                "{name} {}",
                file.path
            );
        }
    }
    let licensed = store::recipes()
        .iter()
        .filter(|recipe| recipe.file(&Role::License).is_some())
        .count();
    let embedded_licensed = store::recipes()
        .iter()
        .filter(|recipe| {
            recipe.file(&Role::License).is_some()
                && tensor_syntax::Language::named(&recipe.name)
                    .is_some_and(|language| language.artifact_digest().is_some())
        })
        .count();
    assert_eq!(
        notices.len(),
        embedded_licensed,
        "one notice per embedded licensed language"
    );
    assert_eq!(
        licensed,
        store::recipes().len(),
        "every shipped language carries its licence"
    );
}

fn scm_files(base: &Path, file: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut stack = vec![base.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|name| name == file) {
                out.push(read(&path));
            }
        }
    }
    out
}

#[test]
fn add_installs_from_a_mirror_once_and_loads_the_same_language() {
    let store = scratch("install");
    let from = mirror("inputs", &json_inputs());
    let missing = Language::load_installed_from(&store, "json").expect_err("not installed yet");
    assert_eq!(missing.kind, StoreErrorKind::NotInstalled);
    assert!(missing.fix.contains("tensorast add json"), "{missing}");

    let expected_sha = sha(&decompressed_language("json"));
    let key = hex(&store::cache_key(json()));
    let paths = store::add_with(&["json", "json"], &offline(&store, &[&from])).expect("add json");
    let path = store::language_path(&store, "json").unwrap();
    assert_eq!(paths, vec![path.clone()]);
    assert_eq!(sha(&read(&path)), expected_sha);
    assert!(std::fs::metadata(&path).unwrap().permissions().readonly());
    let license = json().file(&Role::License).unwrap();
    let notice = store::version_dir(&store).join(format!("{key}.LICENSE"));
    assert_eq!(sha(&read(&notice)), license.sha256);

    let installed = Language::load_installed_from(&store, "json").expect("load installed");
    assert_eq!(installed.artifact_digest(), Some(expected_sha));
    let source = "{\"a\": [1, true, null], \"b\": {\"c\": \"d\"}}";
    assert_eq!(
        installed.parse(source).root_node().to_sexp(),
        Language::JSON.parse(source).root_node().to_sexp()
    );

    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let again = store::add_with(&["json"], &offline(&store, &[])).expect("re-add");
    assert_eq!(again, vec![path.clone()]);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        modified
    );
    let mut entries: Vec<String> = std::fs::read_dir(store::version_dir(&store))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(
        entries,
        vec![format!("{key}.LICENSE"), format!("{key}.tlang")],
        "no temporaries left"
    );
}

#[test]
fn add_refuses_bytes_that_differ_from_the_recipe() {
    let key = hex(&store::cache_key(json()));
    let expected_sha = sha(&decompressed_language("json"));

    let highlights = hex(&json()
        .file(&Role::Query("highlights".to_owned()))
        .unwrap()
        .sha256);
    let mut inputs = json_inputs();
    inputs
        .iter_mut()
        .find(|(name, _)| *name == highlights)
        .unwrap()
        .1 = b"(tampered) @x".to_vec();
    let store = scratch("tampered-input");
    let error = store::add_with(
        &["json"],
        &offline(&store, &[&mirror("bad-input", &inputs)]),
    )
    .expect_err("tampered");
    assert_eq!(error.kind, StoreErrorKind::Fetch, "{error}");
    assert!(error.detail.contains("queries/highlights.scm"), "{error}");
    assert!(!store::language_path(&store, "json").unwrap().exists());

    let mut files = json_inputs();
    files.push((format!("{key}.tlang"), b"TALANG but tampered".to_vec()));
    let store = scratch("tampered-output");
    let path = store::add_with(
        &["json"],
        &offline(&store, &[&mirror("bad-output", &files)]),
    )
    .expect("add")[0]
        .clone();
    assert_eq!(sha(&read(&path)), expected_sha);

    let store = scratch("tampered-store");
    let path = store::language_path(&store, "json").unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"tampered").unwrap();
    let error = store::add_with(
        &["json"],
        &offline(&store, &[&mirror("good", &json_inputs())]),
    )
    .expect_err("corrupt store file");
    assert_eq!(error.kind, StoreErrorKind::Refused, "{error}");
    assert_eq!(read(&path), b"tampered");

    let store = scratch("wrong-grammar-store");
    let path = store::language_path(&store, "json").unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let toml_bytes = decompressed_language("toml");
    std::fs::write(&path, &toml_bytes).unwrap();
    let error = store::add_with(
        &["json"],
        &offline(&store, &[&mirror("good2", &json_inputs())]),
    )
    .expect_err("wrong grammar digest");
    assert_eq!(error.kind, StoreErrorKind::Digest, "{error}");
    assert_eq!(read(&path), toml_bytes);
}

#[test]
fn concurrent_installs_leave_one_complete_file() {
    let key = hex(&store::cache_key(json()));
    let json_bytes = decompressed_language("json");
    let expected_sha = sha(&json_bytes);
    let mut files = json_inputs();
    files.push((format!("{key}.tlang"), json_bytes));
    let from = mirror("concurrent", &files);
    let store = scratch("concurrent");
    let barrier = Arc::new(Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (barrier, store, from) = (Arc::clone(&barrier), store.clone(), from.clone());
            std::thread::spawn(move || {
                barrier.wait();
                store::add_with(&["json"], &offline(&store, &[&from]))
            })
        })
        .collect();
    let path = store::language_path(&store, "json").unwrap();
    for handle in handles {
        assert_eq!(
            handle.join().unwrap().expect("every installer succeeds"),
            vec![path.clone()]
        );
    }
    assert_eq!(sha(&read(&path)), expected_sha);
    assert_eq!(
        std::fs::read_dir(store::version_dir(&store))
            .unwrap()
            .count(),
        2,
        "one file and its licence"
    );
}

#[test]
fn receipt_key_omits_crate_version_and_tracks_inputs() {
    let mut recipe = store::recipe("toml").expect("toml recipe").clone();
    let v1_store = recipe.key_input("0.1.0", store::LANGFILE_VERSION);
    let v2_store = recipe.key_input("0.2.0", store::LANGFILE_VERSION);
    assert_ne!(v1_store, v2_store);
    let receipt_bytes = recipe.receipt_key_input(store::LANGFILE_VERSION);
    assert_ne!(receipt_bytes, v1_store);
    assert_eq!(store::receipt_key(&recipe), store::receipt_key(&recipe));
    assert_ne!(store::receipt_key(&recipe), store::cache_key(&recipe));

    let before = store::receipt_key(&recipe);
    assert_ne!(
        recipe.receipt_key_input(store::LANGFILE_VERSION + 1),
        receipt_bytes
    );
    let scanner = recipe
        .files
        .iter_mut()
        .find(|file| file.role == store::Role::Scanner)
        .expect("toml has a scanner");
    scanner.sha256[0] ^= 0xff;
    assert_ne!(store::receipt_key(&recipe), before);
}

#[test]
fn add_installs_missing_license_alongside_mirrored_tlang_without_compile_inputs() {
    let key = hex(&store::cache_key(json()));
    let json_bytes = decompressed_language("json");
    let license_bytes = read(repo().join("grammars/json/LICENSE"));
    let from = mirror(
        "mirrored-tlang-and-license",
        &[
            (format!("{key}.tlang"), json_bytes.clone()),
            (format!("{key}.LICENSE"), license_bytes.clone()),
        ],
    );
    let store = scratch("mirrored-tlang-and-license");
    let paths = store::add_with(&["json"], &offline(&store, &[&from]))
        .expect("mirrored .tlang + .LICENSE need no compile inputs");
    let lang_path = store::language_path(&store, "json").unwrap();
    let license_path = store::version_dir(&store).join(format!("{key}.LICENSE"));
    assert_eq!(paths, vec![lang_path.clone()]);
    assert_eq!(read(&lang_path), json_bytes);
    assert_eq!(read(&license_path), license_bytes);
}
