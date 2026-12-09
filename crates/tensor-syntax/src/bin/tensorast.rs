//! `tensorast`: install and locate `TensorAST` language files.
//!
//! ```text
//! tensorast add <name>... | --all  [--from <dir|url>]...
//! tensorast path [<name>...]
//! tensorast list
//! ```
//!
//! `add` installs each language into the store (`TENSORAST_STORE`, else the OS
//! cache directory) and prints one installed path per line. `path` prints the
//! store's version directory, or each named language's file path. `list` prints
//! `<name> <installed|missing> <sha256>` per recipe, sorted by name. Errors go
//! to stderr; exit status 1 is a failed operation, 2 a usage error.
#![deny(unsafe_code)]

use std::process::ExitCode;
use tensor_syntax::store;

const USAGE: &str = "usage: tensorast add <name>...|--all [--from <dir|url>]... | path [<name>...] | list";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = args.split_first() else {
        return usage("no command");
    };
    let result = match command.as_str() {
        "add" => add(rest),
        "path" => path(rest),
        "list" if rest.is_empty() => Ok(list()),
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        other => return usage(&format!("unknown command or arguments: {other}")),
    };
    match result {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Err(Failure::Usage(message)) => usage(&message),
        Err(Failure::Store(error)) => {
            eprintln!("tensorast: {error}");
            ExitCode::from(1)
        }
    }
}

enum Failure {
    Usage(String),
    Store(store::StoreError),
}

impl From<store::StoreError> for Failure {
    fn from(error: store::StoreError) -> Self {
        Self::Store(error)
    }
}

fn usage(message: &str) -> ExitCode {
    eprintln!("tensorast: {message}\n{USAGE}");
    ExitCode::from(2)
}

fn root() -> Result<std::path::PathBuf, Failure> {
    store::root().ok_or_else(|| {
        Failure::Usage("no store directory is known: set TENSORAST_STORE".to_owned())
    })
}

fn add(args: &[String]) -> Result<Vec<String>, Failure> {
    let mut options = store::AddOptions::from_env();
    let mut names: Vec<&str> = Vec::new();
    let mut all = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--all" => all = true,
            "--from" => {
                let location = args
                    .next()
                    .ok_or_else(|| Failure::Usage("--from needs a directory or URL".to_owned()))?;
                options.from.push(location.clone());
            }
            flag if flag.starts_with('-') => {
                return Err(Failure::Usage(format!("unknown flag {flag}")));
            }
            name => names.push(name),
        }
    }
    if all {
        if !names.is_empty() {
            return Err(Failure::Usage("give language names or --all, not both".to_owned()));
        }
        names = store::recipes().iter().map(|recipe| recipe.name.as_str()).collect();
    }
    if names.is_empty() {
        return Err(Failure::Usage("add needs language names or --all".to_owned()));
    }
    let paths = store::add_with(&names, &options)?;
    Ok(paths.iter().map(|path| path.display().to_string()).collect())
}

fn path(names: &[String]) -> Result<Vec<String>, Failure> {
    let root = root()?;
    if names.is_empty() {
        return Ok(vec![store::version_dir(&root).display().to_string()]);
    }
    names
        .iter()
        .map(|name| Ok(store::language_path(&root, name)?.display().to_string()))
        .collect()
}

fn list() -> Vec<String> {
    let root = store::root();
    store::recipes()
        .iter()
        .map(|recipe| {
            let installed = root
                .as_deref()
                .and_then(|root| store::language_path(root, &recipe.name).ok())
                .is_some_and(|path| path.is_file());
            let state = if installed { "installed" } else { "missing" };
            format!(
                "{} {state} {}",
                recipe.name,
                store::recipe::hex(&store::cache_key(recipe))
            )
        })
        .collect()
}
