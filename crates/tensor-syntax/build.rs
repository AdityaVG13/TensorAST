//! Resolve and embed the language files of the enabled `lang-<name>` features.
//!
//! Recipes live at `recipes/<name>.recipe` in a packaged crate or
//! `../../recipes/<name>.recipe` in the workspace checkout; `@` authored inputs
//! resolve from packaged `recipes/<name>/` when present, else `../../grammars/`.
//! `DOCS_RS` and `TENSORAST_BOOTSTRAP` embed nothing.
//!
//! Language files are header-checked against their recipe's `grammar` SHA-256
//! at build time so stale grammar builds fail early; full wire-format validation
//! stays at load time so `tests/roster.rs` reports wire-version drift cleanly.
//!
//! A `<name>.tlang(.gz)` from a `TENSORAST_LANG_DIR` holding `receipts.tsv`
//! (always the checkout's `src/languages`) must also match its receipt: the
//! version-independent receipt key, every per-input row digest, and the raw
//! image SHA-256 written by `scripts/regenerate-language-files.sh`, plus (in a
//! checkout) every input `dump.rs` reads under `grammars/<dir>`. Verified bytes
//! are staged in `OUT_DIR` before embedding so nothing re-reads the source path.
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

#[path = "src/facade/gzip.rs"]
mod gzip;

#[macro_use]
#[path = "src/facade/catalog.rs"]
mod catalog;

#[allow(dead_code)]
#[path = "src/store/recipe.rs"]
mod recipe;

#[allow(dead_code)]
#[path = "src/store/root.rs"]
mod root;

macro_rules! roster_rows {
    ($($id:ident $name:literal $grammar:literal $ext:tt $file:tt $interp:tt $open:tt;)*) => {
        &[$(($name, $grammar)),*]
    };
}

const ROSTER: &[(&str, &str)] = catalog!(roster_rows);

const ENV: &[&str] = &[
    "TENSORAST_LANG_DIR",
    "TENSORAST_NO_FETCH",
    "TENSORAST_BOOTSTRAP",
    "DOCS_RS",
];

struct LoadedRecipe {
    grammar_dir: &'static str,
    recipe_path: PathBuf,
    parsed: recipe::Recipe,
    key: [u8; 32],
    receipt_key: [u8; 32],
    bundled: Vec<(String, PathBuf)>,
}

struct Found {
    name: &'static str,
    path: PathBuf,
    digest: [u8; 32],
    license: Option<PathBuf>,
}

/// `receipts.tsv`: `<name>\t<field>\t<sha256>` rows, where field is `key`
/// (the version-independent receipt key), `image` (raw SHA-256) or a key input role.
struct Receipts {
    path: PathBuf,
    rows: BTreeMap<String, BTreeMap<String, [u8; 32]>>,
}

fn var(name: &str) -> Option<OsString> {
    env::var_os(name).filter(|value| !value.is_empty())
}

fn fail(message: &str) -> ! {
    eprintln!("error: {message}");
    std::process::exit(1)
}

fn recipes_dir(manifest: &Path) -> PathBuf {
    let packaged = manifest.join("recipes");
    if packaged.is_dir() {
        packaged
    } else {
        manifest.join("../../recipes")
    }
}

fn main() {
    let manifest = PathBuf::from(
        var("CARGO_MANIFEST_DIR").unwrap_or_else(|| fail("no CARGO_MANIFEST_DIR")),
    );
    let out_dir = PathBuf::from(var("OUT_DIR").unwrap_or_else(|| fail("no OUT_DIR")));
    let dir = recipes_dir(&manifest);
    println!("cargo:rerun-if-changed=src/facade/catalog.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed={}", dir.display());
    for name in ENV.iter().chain(root::ROOT_VARS) {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let recipes = load_recipes(&manifest, &dir);
    check_features(&manifest);
    let enabled: Vec<&'static str> = ROSTER
        .iter()
        .map(|&(name, _)| name)
        .filter(|name| env::var_os(format!("CARGO_FEATURE_LANG_{}", name.to_uppercase())).is_some())
        .collect();
    let embed = var("DOCS_RS").is_none() && var("TENSORAST_BOOTSTRAP").is_none();
    let embed_compressed = env::var_os("CARGO_FEATURE_EMBED_COMPRESSED").is_some();
    let found = if embed && !enabled.is_empty() {
        resolve(&manifest, &out_dir, &enabled, &recipes, embed_compressed)
    } else {
        Vec::new()
    };
    write_languages(&out_dir, &found, embed_compressed);
    write_recipes(&out_dir, &recipes, env::var_os("CARGO_FEATURE_ADD").is_some());
}

fn load_recipes(manifest: &Path, dir: &Path) -> BTreeMap<&'static str, LoadedRecipe> {
    let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let entries =
        fs::read_dir(dir).unwrap_or_else(|error| fail(&format!("{}: {error}", dir.display())));
    let mut recipes = BTreeMap::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Some(stem) = path
            .file_name()
            .and_then(|f| f.to_str())
            .filter(|f| !f.starts_with("._"))
            .and_then(|f| f.strip_suffix(".recipe"))
        else {
            continue;
        };
        let Some(&(name, grammar_dir)) = ROSTER.iter().find(|&&(name, _)| name == stem) else {
            fail(&format!(
                "recipes/{stem}.recipe has no row in src/facade/catalog.rs: add the row or remove the recipe"
            ));
        };
        println!("cargo:rerun-if-changed={}", path.display());
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|error| fail(&format!("{}: {error}", path.display())));
        let parsed = recipe::Recipe::parse(&text)
            .unwrap_or_else(|error| fail(&format!("recipes/{stem}.recipe: {error}")));
        if parsed.name != name {
            fail(&format!(
                "recipes/{stem}.recipe names {:?}: the name line must equal the file name",
                parsed.name
            ));
        }
        let mut bundled = Vec::new();
        for file in parsed.files.iter().filter(|file| file.bundled) {
            let resolved = resolve_bundled(manifest, dir, name, grammar_dir, file);
            println!("cargo:rerun-if-changed={}", resolved.display());
            let bytes = fs::read(&resolved)
                .unwrap_or_else(|error| fail(&format!("{}: {error}", resolved.display())));
            if tensor_digest::sha256(&bytes) != file.sha256 {
                fail(&format!(
                    "{} differs from recipes/{name}.recipe: rerun scripts/generate-recipes.py",
                    resolved.display()
                ));
            }
            bundled.push((file.path.clone(), resolved));
        }
        let key = tensor_digest::sha256(&parsed.key_input(&pkg_version, root::LANGFILE_VERSION));
        let receipt_key =
            tensor_digest::sha256(&parsed.receipt_key_input(root::LANGFILE_VERSION));
        recipes.insert(
            name,
            LoadedRecipe {
                grammar_dir,
                recipe_path: path,
                parsed,
                key,
                receipt_key,
                bundled,
            },
        );
    }
    for &(name, _) in ROSTER {
        if !recipes.contains_key(name) {
            fail(&format!(
                "catalog row {name:?} has no recipes/{name}.recipe: run scripts/generate-recipes.py or drop the row"
            ));
        }
    }
    recipes
}

fn resolve_bundled(
    manifest: &Path,
    recipes_dir: &Path,
    name: &str,
    grammar_dir: &str,
    file: &recipe::File,
) -> PathBuf {
    let packaged = recipes_dir.join(name).join(&file.path);
    if packaged.is_file() {
        return packaged;
    }
    let grammar = manifest.join("../../grammars").join(grammar_dir);
    let candidate = match &file.role {
        recipe::Role::Query(_) => pack_dir(&grammar)
            .unwrap_or_else(|error| fail(&error))
            .map(|dir| dir.join(&file.path)),
        recipe::Role::License => [Some(grammar.as_path()), grammar.parent()]
            .into_iter()
            .flatten()
            .map(|dir| dir.join(&file.path))
            .find(|path| path.is_file()),
        recipe::Role::Grammar | recipe::Role::Scanner => Some(grammar.join(&file.path)),
    };
    candidate
        .filter(|path| path.is_file())
        .unwrap_or_else(|| {
            fail(&format!(
                "recipes/{name}.recipe: missing bundled file @{} under {} or {}",
                file.path,
                packaged.display(),
                grammar.display()
            ))
        })
}

fn is_pin(name: &str) -> bool {
    let tag = name
        .strip_prefix('v')
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    tag || (name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn pack_dir(grammar: &Path) -> Result<Option<PathBuf>, String> {
    let own = grammar.join("queries");
    if own.is_dir() {
        return Ok(Some(own));
    }
    for base in [Some(grammar), grammar.parent()].into_iter().flatten() {
        let mut pins = Vec::new();
        for entry in fs::read_dir(base).map_err(|error| format!("{}: {error}", base.display()))? {
            let path = entry
                .map_err(|error| format!("{}: {error}", base.display()))?
                .path();
            if path.file_name().and_then(|n| n.to_str()).is_some_and(is_pin)
                && !path.join("grammar.json").exists()
                && path.join("queries").is_dir()
            {
                pins.push(path);
            }
        }
        pins.sort();
        if let Some(pin) = pins.first() {
            return Ok(Some(pin.join("queries")));
        }
    }
    Ok(None)
}

fn check_features(manifest: &Path) {
    let path = manifest.join("Cargo.toml");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| fail(&format!("{}: {error}", path.display())));
    let all = text
        .split("all-languages = [")
        .nth(1)
        .and_then(|rest| rest.split(']').next())
        .unwrap_or("");
    for &(name, _) in ROSTER {
        let feature = format!("lang-{name}");
        if !text
            .lines()
            .any(|line| line.trim_start().starts_with(&format!("{feature} = ")))
            || !all.contains(&format!("\"{feature}\""))
        {
            fail(&format!(
                "catalog row {name:?} needs `{feature} = []` in Cargo.toml [features] and in `all-languages`"
            ));
        }
    }
}

struct ResolveCtx<'a> {
    manifest: &'a Path,
    lang_dir: Option<&'a Path>,
    receipts: Option<&'a Receipts>,
    store: Option<&'a Path>,
    out_dir: &'a Path,
    embed_compressed: bool,
}

fn resolve(
    manifest: &Path,
    out_dir: &Path,
    enabled: &[&'static str],
    recipes: &BTreeMap<&'static str, LoadedRecipe>,
    embed_compressed: bool,
) -> Vec<Found> {
    let lang_dir = var("TENSORAST_LANG_DIR").map(PathBuf::from);
    if let Some(dir) = &lang_dir {
        println!("cargo:rerun-if-changed={}", dir.display());
    }
    let store = root::root_from(var);
    let receipts = lang_dir
        .as_deref()
        .and_then(|dir| load_receipts(manifest, dir));
    let ctx = ResolveCtx {
        manifest,
        lang_dir: lang_dir.as_deref(),
        receipts: receipts.as_ref(),
        store: store.as_deref(),
        out_dir,
        embed_compressed,
    };
    let locate = |name: &'static str| locate(&ctx, name, &recipes[name]);
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for &name in enabled {
        match locate(name) {
            Some(file) => found.push(file),
            None => missing.push(name),
        }
    }
    if !missing.is_empty() {
        let reason = if var("TENSORAST_NO_FETCH").is_some() {
            "TENSORAST_NO_FETCH is set".to_owned()
        } else if let Some(store) = &store {
            match bootstrap(manifest, out_dir, store, &missing) {
                Ok(()) => "the installer finished without installing them".to_owned(),
                Err(reason) => reason,
            }
        } else {
            "no store directory is known (set TENSORAST_STORE)".to_owned()
        };
        missing.retain(|&name| match locate(name) {
            Some(file) => {
                found.push(file);
                false
            }
            None => true,
        });
        if !missing.is_empty() {
            fail(&failure(&missing, store.as_deref(), &reason));
        }
    }
    found.sort_by_key(|file| file.name);
    found
}

fn locate(ctx: &ResolveCtx<'_>, name: &'static str, loaded: &LoadedRecipe) -> Option<Found> {
    let hex = recipe::hex(&loaded.key);
    let mut candidates = Vec::new();
    if let Some(dir) = ctx.lang_dir {
        candidates.push((dir.join(format!("{hex}.tlang")), None));
        for file in [format!("{name}.tlang.gz"), format!("{name}.tlang")] {
            candidates.push((dir.join(file), ctx.receipts));
        }
    }
    if let Some(store) = ctx.store {
        candidates.push((root::language_file(store, &hex), None));
    }
    let (path, receipts) = candidates.into_iter().find(|(path, _)| path.is_file())?;
    println!("cargo:rerun-if-changed={}", path.display());
    let bytes =
        fs::read(&path).unwrap_or_else(|error| fail(&format!("{}: {error}", path.display())));
    let was_gzip = gzip::is_gzip(&bytes);
    let payload = if was_gzip {
        gzip::inflate_gzip(&bytes)
            .unwrap_or_else(|| fail(&format!("{}: malformed gzip language file", path.display())))
    } else {
        bytes.clone()
    };
    let grammar = loaded
        .parsed
        .file(&recipe::Role::Grammar)
        .unwrap_or_else(|| fail(&format!("recipes/{name}.recipe: missing grammar line")));
    if payload.len() < 64 || &payload[..8] != b"TALANG\0\0" {
        fail(&format!("{}: malformed language file header", path.display()));
    }
    let mut embedded_grammar = [0u8; 32];
    embedded_grammar.copy_from_slice(&payload[32..64]);
    if embedded_grammar != grammar.sha256 {
        fail(&format!(
            "{} carries grammar SHA-256 {}, but recipes/{name}.recipe pins {}: regenerate \
             with scripts/regenerate-language-files.sh or remove the stale file",
            path.display(),
            recipe::hex(&embedded_grammar),
            recipe::hex(&grammar.sha256)
        ));
    }
    let actual = tensor_digest::sha256(&payload);
    if let Some(receipts) = receipts {
        check_receipt(ctx.manifest, name, loaded, &path, &actual, receipts);
    }
    // Always stage verified bytes in OUT_DIR so include_bytes! embeds the
    // exact buffer that was checked, never a later read of the source path.
    let embedded = if ctx.embed_compressed {
        let out_path = ctx.out_dir.join(format!("{name}.tlang.gz"));
        if was_gzip {
            write_bytes_if_changed(&out_path, &bytes);
        } else {
            let compressed = gzip::compress_gzip(&payload);
            write_bytes_if_changed(&out_path, &compressed);
        }
        out_path
    } else {
        let out_path = ctx.out_dir.join(format!("{name}.tlang"));
        write_bytes_if_changed(&out_path, &payload);
        out_path
    };
    Some(Found {
        name,
        path: embedded,
        digest: actual,
        license: license(
            name,
            &loaded.parsed,
            &hex,
            ctx.lang_dir,
            ctx.store,
            ctx.out_dir,
        ),
    })
}

fn load_receipts(manifest: &Path, dir: &Path) -> Option<Receipts> {
    let path = dir.join("receipts.tsv");
    let text = match fs::read_to_string(&path) {
        Ok(text) => {
            println!("cargo:rerun-if-changed={}", path.display());
            text
        }
        Err(error) => {
            // Only an absent file opts an override directory out of checks.
            // Invalid UTF-8 or an I/O error must not disable stale-image detection.
            if error.kind() != std::io::ErrorKind::NotFound {
                println!("cargo:rerun-if-changed={}", path.display());
                fail(&format!("{}: {error}", path.display()));
            }
            let checkout = manifest.join("src/languages");
            if !matches!(
                (fs::canonicalize(dir), fs::canonicalize(&checkout)),
                (Ok(dir), Ok(checkout)) if dir == checkout
            ) {
                return None;
            }
            println!("cargo:rerun-if-changed={}", path.display());
            fail(&format!(
                "{}: {error}: the checkout's language files are checked against their \
                 receipts; rerun scripts/regenerate-language-files.sh",
                path.display()
            ));
        }
    };
    let mut rows: BTreeMap<String, BTreeMap<String, [u8; 32]>> = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let (Some(name), Some(field), Some(digest), None) = (
            fields.next(),
            fields.next(),
            fields.next().and_then(recipe::parse_sha256),
            fields.next(),
        ) else {
            fail(&format!(
                "{}:{}: write `<name>\\t<field>\\t<sha256>` with a lowercase hex SHA-256",
                path.display(),
                index + 1
            ));
        };
        let row = rows.entry(name.to_owned()).or_default();
        if row.insert(field.to_owned(), digest).is_some() {
            fail(&format!(
                "{}:{}: repeats {name} {field}",
                path.display(),
                index + 1
            ));
        }
    }
    Some(Receipts { path, rows })
}

fn check_receipt(
    manifest: &Path,
    name: &str,
    loaded: &LoadedRecipe,
    path: &Path,
    raw: &[u8; 32],
    receipts: &Receipts,
) {
    let rerun = format!("rerun scripts/regenerate-language-files.sh {name}");
    let Some(row) = receipts.rows.get(name) else {
        fail(&format!(
            "{} has no receipt in {}: {rerun}",
            path.display(),
            receipts.path.display()
        ));
    };
    let inputs = loaded.parsed.key_files();
    let mut changes: Vec<String> = inputs
        .iter()
        .filter_map(|file| match row.get(&file.role.to_string()) {
            Some(digest) if digest == &file.sha256 => None,
            Some(_) => Some(format!("{} {file}", file.role)),
            None => Some(format!("added {} {file}", file.role)),
        })
        .collect();
    changes.extend(
        row.keys()
            .filter(|field| {
                !matches!(field.as_str(), "key" | "image")
                    && !inputs.iter().any(|file| file.role.to_string() == **field)
            })
            .map(|field| format!("removed {field}")),
    );
    let key_matches = row.get("key") == Some(&loaded.receipt_key);
    if !key_matches || !changes.is_empty() {
        if !key_matches && !changes.is_empty() {
            fail(&format!(
                "{} is stale: recipes/{name}.recipe changed {} since {} was written; {rerun}",
                path.display(),
                changes.join(", "),
                receipts.path.display()
            ));
        }
        if key_matches {
            fail(&format!(
                "{} has inconsistent receipt rows for {name} ({}): {rerun}",
                receipts.path.display(),
                changes.join(", ")
            ));
        }
        fail(&format!(
            "{} is stale: the receipt key of {name} changed with the same inputs \
             (language file version, or the recipe's abi or version line) since {} was written; {rerun}",
            path.display(),
            receipts.path.display()
        ));
    }
    if row.get("image") != Some(raw) {
        fail(&format!(
            "{} has raw SHA-256 {}, but {} records {} for {name}: {rerun}",
            path.display(),
            recipe::hex(raw),
            receipts.path.display(),
            row.get("image")
                .map_or_else(|| "none".to_owned(), recipe::hex)
        ));
    }
    if !manifest.join("recipes").is_dir() && manifest.join("../../grammars").is_dir() {
        check_checkout_grammar_inputs(manifest, name, loaded);
    }
}

/// Verify every file `dump.rs` reads under `grammars/<dir>` matches the recipe,
/// catching unlisted or changed `scanner.json` / `*.scm` files and I/O errors.
fn check_checkout_grammar_inputs(manifest: &Path, name: &str, loaded: &LoadedRecipe) {
    let gdir = manifest.join("../../grammars").join(loaded.grammar_dir);
    println!("cargo:rerun-if-changed={}", gdir.display());
    let mut actual: BTreeMap<String, [u8; 32]> = BTreeMap::new();
    let grammar_path = gdir.join("grammar.json");
    println!("cargo:rerun-if-changed={}", grammar_path.display());
    let grammar_bytes = fs::read(&grammar_path)
        .unwrap_or_else(|error| fail(&format!("{}: {error}", grammar_path.display())));
    actual.insert("grammar".to_owned(), tensor_digest::sha256(&grammar_bytes));

    let scanner_path = gdir.join("scanner.json");
    match fs::read(&scanner_path) {
        Ok(bytes) => {
            println!("cargo:rerun-if-changed={}", scanner_path.display());
            actual.insert("scanner".to_owned(), tensor_digest::sha256(&bytes));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => fail(&format!("{}: {error}", scanner_path.display())),
    }

    let pdir = pack_dir(&gdir).unwrap_or_else(|error| fail(&error));
    if let Some(pdir) = pdir {
        println!("cargo:rerun-if-changed={}", pdir.display());
        let entries = fs::read_dir(&pdir)
            .unwrap_or_else(|error| fail(&format!("{}: {error}", pdir.display())));
        for entry in entries {
            let file = entry
                .unwrap_or_else(|error| fail(&format!("{}: {error}", pdir.display())))
                .path();
            if file.extension().is_some_and(|e| e == "scm") {
                println!("cargo:rerun-if-changed={}", file.display());
                let stem = file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_else(|| fail(&format!("{}: query pack name is not UTF-8", file.display())));
                let bytes = fs::read(&file)
                    .unwrap_or_else(|error| fail(&format!("{}: {error}", file.display())));
                actual.insert(format!("query {stem}"), tensor_digest::sha256(&bytes));
            }
        }
    }

    let expected: BTreeMap<String, [u8; 32]> = loaded
        .parsed
        .key_files()
        .into_iter()
        .map(|file| (file.role.to_string(), file.sha256))
        .collect();
    if actual != expected {
        let mut diffs = Vec::new();
        for (role, got) in &actual {
            match expected.get(role) {
                Some(want) if want == got => {}
                Some(_) => diffs.push(format!("modified {role}")),
                None => diffs.push(format!("unlisted {role}")),
            }
        }
        for role in expected.keys() {
            if !actual.contains_key(role) {
                diffs.push(format!("missing {role}"));
            }
        }
        fail(&format!(
            "grammars/{} does not match recipes/{name}.recipe ({}): rerun scripts/generate-recipes.py {name} and scripts/regenerate-language-files.sh {name}",
            loaded.grammar_dir,
            diffs.join(", ")
        ));
    }
}

fn license(
    name: &str,
    recipe: &recipe::Recipe,
    hex: &str,
    lang_dir: Option<&Path>,
    store: Option<&Path>,
    out_dir: &Path,
) -> Option<PathBuf> {
    let pinned = recipe.file(&recipe::Role::License)?;
    let mut candidates = Vec::new();
    if let Some(dir) = lang_dir {
        candidates.push(dir.join(format!("{hex}.LICENSE")));
        candidates.push(dir.join(format!("{name}.LICENSE")));
    }
    if let Some(store) = store {
        candidates.push(root::license_file(store, hex));
    }
    candidates.into_iter().find_map(|path| {
        let bytes = fs::read(&path).ok()?;
        (tensor_digest::sha256(&bytes) == pinned.sha256 && String::from_utf8(bytes.clone()).is_ok())
            .then(|| {
                let out_path = out_dir.join(format!("{name}.LICENSE"));
                write_bytes_if_changed(&out_path, &bytes);
                out_path
            })
    })
}

fn bootstrap(manifest: &Path, out_dir: &Path, store: &Path, names: &[&str]) -> Result<(), String> {
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let key = format!("{version}\0{}\0{}", root::LANGFILE_VERSION, manifest.display());
    let identity = &recipe::hex(&tensor_digest::sha256(key.as_bytes()))[..16];
    let dir = store.join("tools").join(format!("{version}-{identity}"));
    let tool = dir
        .join("bin")
        .join(if cfg!(windows) { "tensorast.exe" } else { "tensorast" });
    if !tool.is_file() {
        let target = out_dir.join("installer-target");
        let cargo = var("CARGO").unwrap_or_else(|| OsString::from("cargo"));
        let mut last = String::new();
        for offline in [true, false] {
            let mut command = Command::new(&cargo);
            command
                .args(["install", "--path"])
                .arg(manifest)
                .args(["--bin", "tensorast", "--features", "cli", "--root"])
                .arg(&dir)
                .arg("--target-dir")
                .arg(&target)
                .env("TENSORAST_BOOTSTRAP", "1");
            if offline {
                command.arg("--offline");
            }
            for name in ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET", "CARGO_ENCODED_RUSTFLAGS"] {
                command.env_remove(name);
            }
            match command.output() {
                Ok(output) if output.status.success() => break,
                Ok(output) => last = tail(&output.stderr),
                Err(error) => last = error.to_string(),
            }
        }
        let _ = fs::remove_dir_all(&target);
        if !tool.is_file() {
            return Err(format!("building the installer with `cargo install` failed: {last}"));
        }
    }
    let output = Command::new(&tool)
        .arg("add")
        .args(names)
        .env("TENSORAST_STORE", store)
        .output()
        .map_err(|error| format!("{}: {error}", tool.display()))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("`tensorast add` failed: {}", tail(&output.stderr)))
    }
}

fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(6)..].join(" | ")
}

fn failure(names: &[&str], store: Option<&Path>, reason: &str) -> String {
    let list = names.join(" ");
    let store = store.map_or_else(
        || "(none: set TENSORAST_STORE)".to_owned(),
        |s| s.display().to_string(),
    );
    format!(
        "tensor-syntax has no compiled language file for: {list}. Each enabled `lang-<name>` \
         feature embeds one, looked up in TENSORAST_LANG_DIR (`<name>.tlang[.gz]` or \
         `<key>.tlang`), then in the store {store}, then installed automatically by \
         `tensorast add`, which did not complete: {reason}. Fix: run `tensorast add {list}` \
         where downloads work (`cargo install tensor-syntax --features cli --bin tensorast`) \
         and point TENSORAST_STORE at that store, or set TENSORAST_LANG_DIR to a directory \
         holding these files, or turn the features off."
    )
}

fn write_languages(out_dir: &Path, found: &[Found], embed_compressed: bool) {
    let mut out = String::from(concat!(
        "#[allow(unused_macros)]\n",
        "macro_rules! aligned_bytes {\n",
        "    ($path:expr) => {{\n",
        "        #[repr(C, align(8))]\n",
        "        struct Aligned<T: ?Sized>(T);\n",
        "        const DATA: &Aligned<[u8]> = &Aligned(*include_bytes!($path));\n",
        "        &DATA.0\n",
        "    }};\n",
        "}\n",
        "pub(super) static BUILTIN_LANGUAGES: &[(&str, &[u8])] = &[\n",
    ));
    for file in found {
        let path = file.path.to_string_lossy();
        if embed_compressed {
            writeln!(out, "    ({:?}, include_bytes!({path:?})),", file.name).ok();
        } else {
            writeln!(out, "    ({:?}, aligned_bytes!({path:?})),", file.name).ok();
        }
    }
    out.push_str("];\npub(super) static BUILTIN_DIGESTS: [[u8; 32]; BUILTIN_COUNT] = [\n");
    for file in found {
        writeln!(out, "    {:?},", file.digest).ok();
    }
    writeln!(out, "];\npub(super) const BUILTIN_COUNT: usize = {};", found.len()).ok();
    out.push_str("pub(super) static NOTICES: &[(&str, &str)] = &[\n");
    for file in found {
        if let Some(license) = &file.license {
            writeln!(
                out,
                "    ({:?}, include_str!({:?})),",
                file.name,
                license.to_string_lossy()
            )
            .ok();
        }
    }
    out.push_str("];\n");
    write_if_changed(&out_dir.join("builtin_languages.rs"), &out);
}

fn write_recipes(
    out_dir: &Path,
    recipes: &BTreeMap<&'static str, LoadedRecipe>,
    bundle: bool,
) {
    let mut out = String::from("static RECIPES: &[(&str, &str)] = &[\n");
    for (name, loaded) in recipes {
        writeln!(
            out,
            "    ({name:?}, include_str!({:?})),",
            loaded.recipe_path.to_string_lossy()
        )
        .ok();
    }
    out.push_str("];\nstatic KEYS: &[(&str, [u8; 32])] = &[\n");
    for (name, loaded) in recipes {
        writeln!(out, "    ({name:?}, {:?}),", loaded.key).ok();
    }
    out.push_str("];\n#[cfg(feature = \"add\")]\nstatic BUNDLED: &[(&str, &str, &[u8])] = &[\n");
    if bundle {
        for (name, loaded) in recipes {
            for (path, resolved) in &loaded.bundled {
                writeln!(
                    out,
                    "    ({name:?}, {path:?}, include_bytes!({:?})),",
                    resolved.to_string_lossy()
                )
                .ok();
            }
        }
    }
    out.push_str("];\n");
    write_if_changed(&out_dir.join("recipes.rs"), &out);
}

fn write_if_changed(path: &Path, text: &str) {
    if fs::read_to_string(path).is_ok_and(|old| old == text) {
        return;
    }
    fs::write(path, text).unwrap_or_else(|error| fail(&format!("{}: {error}", path.display())));
}

fn write_bytes_if_changed(path: &Path, bytes: &[u8]) {
    if fs::read(path).is_ok_and(|old| old == bytes) {
        return;
    }
    fs::write(path, bytes).unwrap_or_else(|error| fail(&format!("{}: {error}", path.display())));
}
