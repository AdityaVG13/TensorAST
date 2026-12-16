//! Receipt rows for freshly built language files:
//! `cargo run -p tensor-syntax --example language_receipts -- DIR RECIPE...`
//! reads each recipe file and the raw `DIR/<name>.tlang` built from it, and
//! prints, sorted and tab-separated, `<name> key <recipe key>`,
//! `<name> image <raw SHA-256>` and one `<name> <role> <SHA-256>` row per input
//! the key binds (`grammar`, `scanner`, `query <pack>`). Recipes are read from
//! disk, so an already built printer never records a stale recipe.
//! `scripts/regenerate-language-files.sh` writes the rows to
//! `src/languages/receipts.tsv`, and the build script refuses a
//! `<name>.tlang(.gz)` whose receipt no longer matches its recipe.
use std::path::Path;
use std::process::ExitCode;
use tensor_syntax::store::{self, Recipe};

fn receipt(dir: &Path, path: &str) -> Result<Vec<String>, String> {
    let text =
        String::from_utf8(read(Path::new(path))?).map_err(|error| format!("{path}: {error}"))?;
    let recipe = Recipe::parse(&text).map_err(|error| format!("{path}: {error}"))?;
    let name = &recipe.name;
    let image = read(&dir.join(format!("{name}.tlang")))?;
    let hex = store::recipe::hex;
    let mut rows = vec![
        format!("{name}\tkey\t{}", hex(&store::cache_key(&recipe))),
        format!("{name}\timage\t{}", hex(&tensor_digest::sha256(&image))),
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
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((dir, recipes)) = args.split_first().filter(|(_, rest)| !rest.is_empty()) else {
        eprintln!("usage: language_receipts DIR RECIPE...");
        return ExitCode::from(2);
    };
    let mut rows = Vec::new();
    for path in recipes {
        match receipt(Path::new(dir), path) {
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
