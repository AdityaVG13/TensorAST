//! Shipped artifacts resolve from the checkout first, then the SDK store.
use std::path::{Path, PathBuf};

pub(super) fn languages_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/languages")
}

pub(super) fn shipped_file_bytes(name: &str, exact_path: Option<&Path>) -> Vec<u8> {
    if let Some(path) = exact_path {
        return std::fs::read(path).expect("read shipped language file");
    }
    let dir = languages_dir();
    std::fs::read(dir.join(format!("{name}.tlang.gz")))
        .or_else(|_| std::fs::read(dir.join(format!("{name}.tlang"))))
        .or_else(|_| {
            let root = tensor_syntax::store::root().expect("store root");
            std::fs::read(tensor_syntax::store::language_path(&root, name).expect("recipe"))
        })
        .expect("shipped language file")
}
