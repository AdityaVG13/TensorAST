//! Resolve and embed the language files selected by `lang-<name>` features or
//! `TENSORAST_EMBED_LANGUAGES` from `catalog.tsv`.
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
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::{env, fs};

#[path = "src/facade/gzip.rs"]
mod gzip;

#[allow(dead_code)]
#[path = "src/store/recipe.rs"]
mod recipe;

#[allow(dead_code)]
#[path = "src/store/root.rs"]
mod root;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tier {
    Core,
    Compat,
    Extended,
}

impl Tier {
    fn has_cargo_feature(self) -> bool {
        matches!(self, Self::Core | Self::Compat)
    }
}

struct CatalogRow {
    name: String,
    tier: Tier,
    grammar_dir: String,
    extensions: Vec<String>,
    filenames: Vec<String>,
    interpreters: Vec<String>,
    openers: Vec<String>,
}

const ENV: &[&str] = &[
    "TENSORAST_LANG_DIR",
    "TENSORAST_NO_FETCH",
    "TENSORAST_BOOTSTRAP",
    "TENSORAST_EMBED_LANGUAGES",
    "DOCS_RS",
];

struct LoadedRecipe {
    grammar_dir: String,
    recipe_path: PathBuf,
    parsed: recipe::Recipe,
    key: [u8; 32],
    receipt_key: [u8; 32],
    bundled: Vec<(String, PathBuf)>,
}

struct Found<'a> {
    name: &'a str,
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
    println!("cargo:rerun-if-changed=catalog.tsv");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed={}", dir.display());
    for name in ENV.iter().chain(root::ROOT_VARS) {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let catalog = load_catalog(&manifest);
    write_catalog(&out_dir, &catalog);
    let recipes = load_recipes(&manifest, &dir, &catalog);
    check_features(&manifest, &catalog);
    let embed = var("DOCS_RS").is_none() && var("TENSORAST_BOOTSTRAP").is_none();
    let embed_compressed = env::var_os("CARGO_FEATURE_EMBED_COMPRESSED").is_some();
    let found = if embed {
        let enabled = enabled_languages(&catalog);
        if enabled.is_empty() {
            Vec::new()
        } else {
            resolve(&manifest, &out_dir, &enabled, &recipes, embed_compressed)
        }
    } else {
        Vec::new()
    };
    write_languages(&out_dir, &found, embed_compressed);
    write_recipes(&out_dir, &recipes, env::var_os("CARGO_FEATURE_ADD").is_some());
}

fn load_catalog(manifest: &Path) -> Vec<CatalogRow> {
    let path = manifest.join("catalog.tsv");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| fail(&format!("{}: {error}", path.display())));
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, raw) in text.lines().enumerate() {
        let line_no = index + 1;
        let line = raw.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != 7 {
            fail(&format!(
                "catalog.tsv:{line_no}: expected 7 tab-separated columns (name, tier, grammar_dir, extensions, filenames, interpreters, openers), found {}",
                fields.len()
            ));
        }
        let name = fields[0];
        let mut chars = name.bytes();
        let valid_name = chars.next().is_some_and(|b| b.is_ascii_lowercase())
            && chars.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !valid_name {
            fail(&format!(
                "catalog.tsv:{line_no}: invalid language name {name:?}: use lowercase ASCII letters, digits, and '_'"
            ));
        }
        if matches!(name, "all" | "core" | "compat" | "extended") {
            fail(&format!(
                "catalog.tsv:{line_no}: language name {name:?} is reserved for TENSORAST_EMBED_LANGUAGES"
            ));
        }
        if !seen.insert(name.to_owned()) {
            fail(&format!("catalog.tsv:{line_no}: duplicate language name {name:?}"));
        }
        let tier = match fields[1] {
            "core" => Tier::Core,
            "compat" => Tier::Compat,
            "extended" => Tier::Extended,
            other => fail(&format!(
                "catalog.tsv:{line_no}: unknown tier {other:?}: expected core, compat, or extended"
            )),
        };
        let grammar_dir = fields[2];
        let bad_dir = grammar_dir.is_empty()
            || grammar_dir.starts_with('/')
            || grammar_dir.ends_with('/')
            || grammar_dir.contains("//")
            || grammar_dir.contains('\\')
            || grammar_dir.chars().any(char::is_whitespace)
            || Path::new(grammar_dir).components().any(|c| {
                matches!(
                    c,
                    Component::CurDir | Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            });
        if bad_dir {
            fail(&format!(
                "catalog.tsv:{line_no}: invalid grammar_dir {grammar_dir:?}"
            ));
        }
        rows.push(CatalogRow {
            name: name.to_owned(),
            tier,
            grammar_dir: grammar_dir.to_owned(),
            extensions: parse_list(fields[3], line_no, "extensions"),
            filenames: parse_list(fields[4], line_no, "filenames"),
            interpreters: parse_list(fields[5], line_no, "interpreters"),
            openers: parse_list(fields[6], line_no, "openers"),
        });
    }
    if rows.is_empty() {
        fail("catalog.tsv contains no language rows");
    }
    rows
}

fn parse_list(field: &str, line_no: usize, column: &str) -> Vec<String> {
    if field == "-" {
        return Vec::new();
    }
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for item in field.split(',') {
        if item.is_empty() || item.trim() != item {
            fail(&format!(
                "catalog.tsv:{line_no}: invalid {column} entry {item:?} (use '-' for empty list and ',' with no empty or padded entries)"
            ));
        }
        if !seen.insert(item) {
            fail(&format!(
                "catalog.tsv:{line_no}: duplicate {column} entry {item:?}"
            ));
        }
        items.push(item.to_owned());
    }
    items
}

fn format_list(items: &[String]) -> String {
    let mut out = String::from("&[");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write!(out, "{item:?}").ok();
    }
    out.push(']');
    out
}

fn write_spec(out: &mut String, prefix: &str, indent: &str, static_name: &str, row: &CatalogRow) {
    writeln!(out, "{indent}{prefix}{static_name}: LanguageSpec = LanguageSpec {{").ok();
    writeln!(out, "{indent}    name: {:?},", row.name).ok();
    writeln!(out, "{indent}    grammar: {:?},", row.grammar_dir).ok();
    writeln!(out, "{indent}    extensions: {},", format_list(&row.extensions)).ok();
    writeln!(out, "{indent}    filenames: {},", format_list(&row.filenames)).ok();
    writeln!(
        out,
        "{indent}    interpreters: {},",
        format_list(&row.interpreters)
    )
    .ok();
    writeln!(out, "{indent}    openers: {},", format_list(&row.openers)).ok();
    writeln!(out, "{indent}}};").ok();
}

fn write_catalog(out_dir: &Path, catalog: &[CatalogRow]) {
    let mut roster = String::new();
    let mut extended = String::new();
    let mut specs = String::from(
        "/// Every shipped language in `catalog.tsv` order.\npub static SPECS: &[&LanguageSpec] = &[\n",
    );
    let mut constants = String::from("impl Language {\n");
    let mut sorted: Vec<(&str, usize, bool)> = Vec::with_capacity(catalog.len());

    for (index, row) in catalog.iter().enumerate() {
        let upper = row.name.to_ascii_uppercase();
        let has_feature = row.tier.has_cargo_feature();
        sorted.push((row.name.as_str(), index, has_feature));
        if has_feature {
            writeln!(roster, "#[doc = \"Roster entry `{}`.\"]", row.name).ok();
            writeln!(
                constants,
                "    #[doc = \"Roster handle `{}`; activates the shipped language file of the same name.\"]",
                row.name
            )
            .ok();
            writeln!(
                constants,
                "    pub const {upper}: Self = Self::from_spec(&spec::{upper});"
            )
            .ok();
            write_spec(&mut roster, "pub static ", "", &upper, row);
            writeln!(specs, "    &{upper},").ok();
        } else {
            let ident = format!("SPEC_{index}");
            write_spec(&mut extended, "pub(super) static ", "    ", &ident, row);
            writeln!(specs, "    &extended_specs::{ident},").ok();
        }
    }
    if !extended.is_empty() {
        roster.push_str("mod extended_specs {\n    use super::LanguageSpec;\n");
        roster.push_str(&extended);
        roster.push_str("}\n");
    }
    specs.push_str("];\n");
    roster.push_str(&specs);
    constants.push_str("}\n");

    sorted.sort_by_key(|&(name, _, _)| name);
    let mut index_rs = String::from("static SPECS_BY_NAME: &[(&str, usize, bool)] = &[\n");
    for (name, idx, has_feature) in sorted {
        writeln!(index_rs, "    ({name:?}, {idx}, {has_feature}),").ok();
    }
    index_rs.push_str(concat!(
        "];\n",
        "\n",
        "pub(super) fn spec_by_name(name: &str) -> Option<&'static super::roster::LanguageSpec> {\n",
        "    let pos = SPECS_BY_NAME\n",
        "        .binary_search_by(|(entry, _, _)| (*entry).cmp(name))\n",
        "        .ok()?;\n",
        "    Some(super::roster::SPECS[SPECS_BY_NAME[pos].1])\n",
        "}\n",
        "\n",
        "pub(super) fn has_cargo_feature(name: &str) -> bool {\n",
        "    SPECS_BY_NAME\n",
        "        .binary_search_by(|(entry, _, _)| (*entry).cmp(name))\n",
        "        .is_ok_and(|pos| SPECS_BY_NAME[pos].2)\n",
        "}\n",
    ));

    write_if_changed(&out_dir.join("catalog_roster.rs"), &roster);
    write_if_changed(&out_dir.join("catalog_index.rs"), &index_rs);
    write_if_changed(&out_dir.join("catalog_constants.rs"), &constants);
}

fn enabled_languages(catalog: &[CatalogRow]) -> Vec<&str> {
    let mut selected: BTreeSet<&str> = BTreeSet::new();
    for row in catalog {
        if row.tier.has_cargo_feature()
            && env::var_os(format!("CARGO_FEATURE_LANG_{}", row.name.to_ascii_uppercase()))
                .is_some()
        {
            selected.insert(row.name.as_str());
        }
    }
    if let Some(raw) = var("TENSORAST_EMBED_LANGUAGES") {
        let Some(text) = raw.to_str() else {
            fail("TENSORAST_EMBED_LANGUAGES must be valid UTF-8");
        };
        for part in text.split(',') {
            let token = part.trim();
            if token.is_empty() {
                fail("TENSORAST_EMBED_LANGUAGES contains an empty entry");
            }
            match token {
                "all" => {
                    for row in catalog {
                        selected.insert(row.name.as_str());
                    }
                }
                "core" => {
                    for row in catalog {
                        if row.tier == Tier::Core {
                            selected.insert(row.name.as_str());
                        }
                    }
                }
                "compat" => {
                    for row in catalog {
                        if row.tier == Tier::Compat {
                            selected.insert(row.name.as_str());
                        }
                    }
                }
                "extended" => {
                    for row in catalog {
                        if row.tier == Tier::Extended {
                            selected.insert(row.name.as_str());
                        }
                    }
                }
                name => {
                    let Some(row) = catalog.iter().find(|row| row.name == name) else {
                        fail(&format!(
                            "TENSORAST_EMBED_LANGUAGES names unknown language {name:?}: add it to catalog.tsv first"
                        ));
                    };
                    selected.insert(row.name.as_str());
                }
            }
        }
    }
    catalog
        .iter()
        .map(|row| row.name.as_str())
        .filter(|name| selected.contains(name))
        .collect()
}

fn load_recipes<'a>(
    manifest: &Path,
    dir: &Path,
    catalog: &'a [CatalogRow],
) -> BTreeMap<&'a str, LoadedRecipe> {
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
        let Some(row) = catalog.iter().find(|row| row.name == stem) else {
            fail(&format!(
                "recipes/{stem}.recipe has no row in catalog.tsv: add the row or remove the recipe"
            ));
        };
        let name = row.name.as_str();
        let grammar_dir = row.grammar_dir.as_str();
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
                grammar_dir: grammar_dir.to_owned(),
                recipe_path: path,
                parsed,
                key,
                receipt_key,
                bundled,
            },
        );
    }
    for row in catalog {
        let name = row.name.as_str();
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

fn check_features(manifest: &Path, catalog: &[CatalogRow]) {
    let path = manifest.join("Cargo.toml");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| fail(&format!("{}: {error}", path.display())));
    let mut in_features = false;
    let mut in_all_array = false;
    let mut declared = BTreeSet::new();
    let mut in_all = BTreeSet::new();
    let collect_all = |slice: &str, out: &mut BTreeSet<String>| {
        for entry in slice.split('"').skip(1).step_by(2) {
            if let Some(name) = entry.strip_prefix("lang-") {
                out.insert(name.to_owned());
            }
        }
    };
    for line in text.lines() {
        let code = line.split('#').next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        if in_all_array {
            if let Some((before, _)) = code.split_once(']') {
                collect_all(before, &mut in_all);
                in_all_array = false;
            } else {
                collect_all(code, &mut in_all);
            }
            continue;
        }
        if code.starts_with('[') && code.ends_with(']') {
            in_features = code == "[features]";
            continue;
        }
        if !in_features {
            continue;
        }
        if let Some(rest) = code.strip_prefix("all-languages")
            && let Some(rhs) = rest.trim_start().strip_prefix('=')
            && let Some(after_open) = rhs.trim_start().strip_prefix('[')
        {
            if let Some((before, _)) = after_open.split_once(']') {
                collect_all(before, &mut in_all);
            } else {
                collect_all(after_open, &mut in_all);
                in_all_array = true;
            }
            continue;
        }
        if let Some(rest) = code.strip_prefix("lang-")
            && let Some((name, _)) = rest.split_once('=')
        {
            declared.insert(name.trim().to_owned());
        }
    }
    for row in catalog {
        let name = row.name.as_str();
        let feature = format!("lang-{name}");
        if row.tier.has_cargo_feature() {
            if !declared.contains(name) || !in_all.contains(name) {
                fail(&format!(
                    "catalog row {name:?} (tier {:?}) needs `{feature} = []` in Cargo.toml [features] and in `all-languages`",
                    row.tier
                ));
            }
        } else if declared.contains(name) || in_all.contains(name) {
            fail(&format!(
                "catalog row {name:?} is tier extended and must not declare `{feature}` in Cargo.toml (use TENSORAST_EMBED_LANGUAGES or the store instead)"
            ));
        }
    }
    let feature_rows: BTreeSet<&str> = catalog
        .iter()
        .filter(|row| row.tier.has_cargo_feature())
        .map(|row| row.name.as_str())
        .collect();
    for name in declared.union(&in_all) {
        if !feature_rows.contains(name.as_str()) {
            fail(&format!(
                "Cargo.toml declares `lang-{name}`, which is not a core or compat row in catalog.tsv"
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

fn resolve<'a>(
    manifest: &Path,
    out_dir: &Path,
    enabled: &[&'a str],
    recipes: &BTreeMap<&'a str, LoadedRecipe>,
    embed_compressed: bool,
) -> Vec<Found<'a>> {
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
    let locate = |name: &'a str| locate(&ctx, name, &recipes[name]);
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

fn locate<'a>(ctx: &ResolveCtx<'_>, name: &'a str, loaded: &LoadedRecipe) -> Option<Found<'a>> {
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
    let gdir = manifest.join("../../grammars").join(&loaded.grammar_dir);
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
         feature or `TENSORAST_EMBED_LANGUAGES` entry embeds one, looked up in TENSORAST_LANG_DIR \
         (`<name>.tlang[.gz]` or `<key>.tlang`), then in the store {store}, then installed \
         automatically by `tensorast add`, which did not complete: {reason}. Fix: run \
         `tensorast add {list}` where downloads work (`cargo install tensor-syntax --features cli \
         --bin tensorast`) and point TENSORAST_STORE at that store, or set TENSORAST_LANG_DIR to a \
         directory holding these files, or remove them from the features / TENSORAST_EMBED_LANGUAGES."
    )
}

fn write_languages(out_dir: &Path, found: &[Found<'_>], embed_compressed: bool) {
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
    recipes: &BTreeMap<&str, LoadedRecipe>,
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
