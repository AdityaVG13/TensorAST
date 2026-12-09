//! Text in, text out: `cargo run -p tensor-syntax --example sexp -- FILE`
//! prints FILE's syntax tree as one S-expression line, choosing the grammar
//! from the file name (exact name, then extension). No language fallback is
//! invented when nothing selects the name.
//!
//! Exit status is the caller's only signal, so each status keeps exactly one
//! meaning: `0` a tree without ERROR/MISSING, `1` a tree that contains
//! ERROR/MISSING, `2` nothing was parsed (usage, unsupported selection or an
//! unreadable file). A missing file is a selection/read failure, never a
//! damaged-buffer result.
use std::process::ExitCode;
use tensor_syntax::Language;

fn main() -> ExitCode {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: sexp FILE");
        return ExitCode::from(2);
    };
    let tree = match Language::parse_path(&path) {
        Ok(Some(tree)) => tree,
        Ok(None) => {
            // `Language::parse_path` reports "no shipped grammar" and
            // "ambiguous selection" the same way, so the message names only
            // what is observable here.
            eprintln!("no shipped grammar selects {path}");
            return ExitCode::from(2);
        }
        Err(error) => {
            eprintln!("cannot read {path}: {error}");
            return ExitCode::from(2);
        }
    };
    println!("{}", tree.root_node().to_sexp());
    if tree.has_error() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
