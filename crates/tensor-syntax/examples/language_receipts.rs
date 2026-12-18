//! Receipt rows for freshly built language files:
//! `language_receipts [--compiled-inputs FILE] DIR RECIPE...`
//! reads each recipe file and the raw `DIR/<name>.tlang` built from it, and
//! prints, sorted and tab-separated, `<name> key <receipt key>`,
//! `<name> image <raw SHA-256>` and one `<name> <role> <SHA-256>` row per input
//! the key binds (`grammar`, `scanner`, `query <pack>`). The receipt key omits
//! the crate version so version bumps do not refuse unchanged shipped images.
//! When `--compiled-inputs FILE` is given (single recipe), the printer refuses
//! unless the compiled image hash, `abi`, `version` and every input role digest
//! match the recipe exactly.
//!
//! `--store-key RECIPE` prints the crate-versioned store key (`<key>.tlang`).
use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;
use tensor_syntax::store::{self, Recipe};

fn read_recipe(path: &str) -> Result<Recipe, String> {
    let text =
        String::from_utf8(read(Path::new(path))?).map_err(|error| format!("{path}: {error}"))?;
    Recipe::parse(&text).map_err(|error| format!("{path}: {error}"))
}

fn verify_compiled_inputs(
    inputs_path: &Path,
    recipe: &Recipe,
    image_hex: &str,
) -> Result<(), String> {
    let text = String::from_utf8(read(inputs_path)?)
        .map_err(|error| format!("{}: {error}", inputs_path.display()))?;
    let mut entries: BTreeMap<String, String> = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        let mut fields = line.split('\t');
        let (Some(field), Some(value), None) = (fields.next(), fields.next(), fields.next()) else {
            return Err(format!(
                "{}:{}: expected `<field>\\t<value>`",
                inputs_path.display(),
                index + 1
            ));
        };
        if entries.insert(field.to_owned(), value.to_owned()).is_some() {
            return Err(format!(
                "{}:{}: duplicate field `{field}`",
                inputs_path.display(),
                index + 1
            ));
        }
    }
    let got_image = entries.remove("image").unwrap_or_default();
    if got_image != image_hex {
        return Err(format!(
            "{}: compiled image SHA-256 {got_image} differs from {} ({image_hex})",
            inputs_path.display(),
            recipe.name
        ));
    }
    let want_abi = recipe.abi.map_or_else(|| "none".to_owned(), |v| v.to_string());
    let got_abi = entries.remove("abi").unwrap_or_default();
    if got_abi != want_abi {
        return Err(format!(
            "{}: compiled abi `{got_abi}` differs from recipes/{}.recipe (`{want_abi}`)",
            inputs_path.display(),
            recipe.name
        ));
    }
    let want_version = recipe
        .version
        .map_or_else(|| "none".to_owned(), |[a, b, c]| format!("{a}.{b}.{c}"));
    let got_version = entries.remove("version").unwrap_or_default();
    if got_version != want_version {
        return Err(format!(
            "{}: compiled version `{got_version}` differs from recipes/{}.recipe (`{want_version}`)",
            inputs_path.display(),
            recipe.name
        ));
    }
    let hex = store::recipe::hex;
    let expected: BTreeMap<String, String> = recipe
        .key_files()
        .into_iter()
        .map(|file| (file.role.to_string(), hex(&file.sha256)))
        .collect();
    if entries != expected {
        let mut diffs = Vec::new();
        for (role, want) in &expected {
            match entries.get(role) {
                Some(got) if got == want => {}
                Some(got) => diffs.push(format!("{role}: compiled {got}, recipe {want}")),
                None => diffs.push(format!("{role}: missing from compiled inputs")),
            }
        }
        for role in entries.keys() {
            if !expected.contains_key(role) {
                diffs.push(format!("{role}: compiled but absent from recipe"));
            }
        }
        return Err(format!(
            "{}: compiled inputs differ from recipes/{}.recipe ({})",
            inputs_path.display(),
            recipe.name,
            diffs.join("; ")
        ));
    }
    Ok(())
}

fn receipt(dir: &Path, path: &str, compiled_inputs: Option<&Path>) -> Result<Vec<String>, String> {
    let recipe = read_recipe(path)?;
    let name = &recipe.name;
    let image = read(&dir.join(format!("{name}.tlang")))?;
    let hex = store::recipe::hex;
    let image_hex = hex(&tensor_digest::sha256(&image));
    if let Some(inputs_path) = compiled_inputs {
        verify_compiled_inputs(inputs_path, &recipe, &image_hex)?;
    }
    let mut rows = vec![
        format!("{name}\tkey\t{}", hex(&store::receipt_key(&recipe))),
        format!("{name}\timage\t{image_hex}"),
    ];
    for file in recipe.key_files() {
        rows.push(format!("{name}\t{}\t{}", file.role, hex(&file.sha256)));
    }
    Ok(rows)
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(first) = args.next() else {
        eprintln!("usage: language_receipts [--compiled-inputs FILE] DIR RECIPE... | --store-key RECIPE");
        return ExitCode::from(2);
    };
    if first == "--store-key" {
        let (Some(recipe_path), None) = (args.next(), args.next()) else {
            eprintln!("usage: language_receipts --store-key RECIPE");
            return ExitCode::from(2);
        };
        return match read_recipe(&recipe_path) {
            Ok(recipe) => {
                println!("{}", store::recipe::hex(&store::cache_key(&recipe)));
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
    }
    let (compiled_inputs, dir) = if first == "--compiled-inputs" {
        let (Some(inputs), Some(dir)) = (args.next(), args.next()) else {
            eprintln!("usage: language_receipts --compiled-inputs FILE DIR RECIPE");
            return ExitCode::from(2);
        };
        (Some(inputs), dir)
    } else {
        (None, first)
    };
    let recipes: Vec<String> = args.collect();
    if recipes.is_empty() || (compiled_inputs.is_some() && recipes.len() != 1) {
        eprintln!("usage: language_receipts [--compiled-inputs FILE] DIR RECIPE...");
        return ExitCode::from(2);
    }
    let mut rows = Vec::new();
    for path in &recipes {
        match receipt(Path::new(&dir), path, compiled_inputs.as_deref().map(Path::new)) {
            Ok(more) => rows.extend(more),
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
        }
    }
    rows.sort();
    for row in rows {
        println!("{row}");
    }
    ExitCode::SUCCESS
}
