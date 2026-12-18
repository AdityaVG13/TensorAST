//! Fetching recipe inputs: mirror locations first (`--from`), then the
//! recipe's pinned git commit sources via `curl --compressed`. No HTTP or TLS
//! crate is linked, and no tarballs or package registries are used. Every byte
//! returned has been checked against the recipe's digest; a source that serves
//! other bytes is skipped.
use super::recipe::{File, Recipe, Source, hex};
use super::{StoreError, StoreErrorKind, sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

const USER_AGENT: &str = "TensorAST";

/// Private RAII directory for batched multi-file `curl` downloads.
struct TempDir(PathBuf);

impl TempDir {
    fn create() -> std::io::Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let base = std::env::temp_dir();
        loop {
            let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!(
                "tensorast-fetch-{}-{nanos}-{sequence}",
                std::process::id()
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn raw_url(source: &Source, path: &str) -> String {
    let Source::Git { repo, reference } = source;
    format!("https://raw.githubusercontent.com/{repo}/{reference}/{path}")
}

fn build_batch_args(dir: &Path, items: &[(usize, String)]) -> Vec<String> {
    let mut args = vec![
        "-sSL".to_owned(),
        "--compressed".to_owned(),
        "--retry".to_owned(),
        "2".to_owned(),
        "-A".to_owned(),
        USER_AGENT.to_owned(),
    ];
    for (idx, url) in items {
        args.push("-o".to_owned());
        args.push(dir.join(idx.to_string()).display().to_string());
        args.push(url.clone());
    }
    args
}

/// One add call's fetch state: the mirrors, whether listed sources may be
/// downloaded, and bytes prefetched in a single batched `curl` connection.
pub(super) struct Fetcher<'a> {
    from: &'a [String],
    network: bool,
    prefetched: HashMap<[u8; 32], Vec<u8>>,
    tried: Vec<String>,
}

impl<'a> Fetcher<'a> {
    pub(super) fn new(from: &'a [String], network: bool) -> Self {
        Self {
            from,
            network,
            prefetched: HashMap::new(),
            tried: Vec::new(),
        }
    }

    pub(super) fn mirrored(&mut self, digest: &[u8; 32], alternates: &[String]) -> Option<Vec<u8>> {
        let names: Vec<String> = std::iter::once(hex(digest))
            .chain(alternates.iter().cloned())
            .collect();
        for location in self.from {
            for name in &names {
                let Some(bytes) = self.read_location(location, name) else {
                    continue;
                };
                if &sha256(&bytes) == digest {
                    return Some(bytes);
                }
                self.tried.push(format!("{location}/{name}: other bytes"));
            }
        }
        None
    }

    pub(super) fn mirrored_language(&mut self, recipe: &Recipe, key_hex: &str) -> Option<Vec<u8>> {
        let names = [format!("{key_hex}.tlang"), key_hex.to_owned()];
        for location in self.from {
            for name in &names {
                let Some(bytes) = self.read_location(location, name) else {
                    continue;
                };
                match super::validate_language_bytes(recipe, &bytes) {
                    Ok(()) => return Some(bytes),
                    Err((_, reason)) => self.tried.push(format!("{location}/{name}: {reason}")),
                }
            }
        }
        None
    }

    /// Prefetch multiple missing non-bundled files for `recipe` over one
    /// reused `curl` invocation per source. Files satisfied by mirrors or
    /// already prefetched are skipped; SHA-256 verification gates every entry.
    pub(super) fn prefetch(&mut self, recipe: &Recipe, files: &[&File]) {
        if !self.network || files.is_empty() {
            return;
        }
        let mut seen = HashSet::new();
        let mut missing: Vec<&File> = Vec::new();
        for &file in files {
            if self.prefetched.contains_key(&file.sha256) || !seen.insert(file.sha256) {
                continue;
            }
            if let Some(bytes) = self.mirrored(&file.sha256, &[]) {
                self.prefetched.insert(file.sha256, bytes);
                continue;
            }
            missing.push(file);
        }
        if missing.len() <= 1 {
            return;
        }
        for source in &recipe.sources {
            let remaining: Vec<&File> = missing
                .iter()
                .copied()
                .filter(|file| !self.prefetched.contains_key(&file.sha256))
                .collect();
            if remaining.is_empty() {
                break;
            }
            if remaining.len() == 1 {
                let file = remaining[0];
                if let Some(bytes) = self.download(&raw_url(source, &file.path))
                    && sha256(&bytes) == file.sha256
                {
                    self.prefetched.insert(file.sha256, bytes);
                }
                continue;
            }
            let Ok(temp_dir) = TempDir::create() else {
                return;
            };
            let items: Vec<(usize, String)> = remaining
                .iter()
                .enumerate()
                .map(|(idx, file)| (idx, raw_url(source, &file.path)))
                .collect();
            let args = build_batch_args(temp_dir.path(), &items);
            if let Err(error) = Command::new("curl").args(&args).output() {
                self.tried
                    .push(format!("curl could not run ({error}): install curl"));
                return;
            }
            for (idx, file) in remaining.iter().enumerate() {
                let out_path = temp_dir.path().join(idx.to_string());
                if let Ok(bytes) = std::fs::read(&out_path)
                    && sha256(&bytes) == file.sha256
                {
                    self.prefetched.insert(file.sha256, bytes);
                }
            }
        }
    }

    /// The upstream `file` of `recipe`, verified.
    pub(super) fn upstream(&mut self, recipe: &Recipe, file: &File) -> Result<Vec<u8>, StoreError> {
        self.tried.clear();
        if let Some(bytes) = self.prefetched.remove(&file.sha256)
            && sha256(&bytes) == file.sha256
        {
            return Ok(bytes);
        }
        if let Some(bytes) = self.mirrored(&file.sha256, &[]) {
            return Ok(bytes);
        }
        for source in &recipe.sources {
            if let Some(bytes) = self.source_file(source, &file.path)
                && sha256(&bytes) == file.sha256
            {
                return Ok(bytes);
            }
        }
        Err(self.failure(&recipe.name, &file.path, &file.sha256))
    }

    fn failure(&self, name: &str, path: &str, digest: &[u8; 32]) -> StoreError {
        let tried = if self.tried.is_empty() {
            "nothing".to_owned()
        } else {
            self.tried.join("; ")
        };
        let fix = if self.network {
            "check network access to the recipe sources, or pass --from <dir|url> holding \
             files named by their SHA-256"
        } else {
            "downloads are off (TENSORAST_NO_FETCH): unset it, or pass --from <dir> holding \
             files named by their SHA-256"
        };
        StoreError::new(
            StoreErrorKind::Fetch,
            format!(
                "{name}: no source served {path} with SHA-256 {} (tried {tried})",
                hex(digest)
            ),
            fix,
        )
    }

    fn source_file(&mut self, source: &Source, path: &str) -> Option<Vec<u8>> {
        if !self.network {
            return None;
        }
        let url = raw_url(source, path);
        let bytes = self.download(&url);
        if bytes.is_none() {
            self.tried.push(format!("{url}: unavailable"));
        }
        bytes
    }

    fn read_location(&mut self, location: &str, name: &str) -> Option<Vec<u8>> {
        if location.contains("://") {
            let local = location.starts_with("file://");
            if !local && !self.network {
                return None;
            }
            return self.download(&format!("{}/{name}", location.trim_end_matches('/')));
        }
        std::fs::read(Path::new(location).join(name)).ok()
    }

    fn download(&mut self, url: &str) -> Option<Vec<u8>> {
        let output = Command::new("curl")
            .args(["-fsSL", "--compressed", "--retry", "2", "-A", USER_AGENT, url])
            .output();
        match output {
            Ok(output) if output.status.success() => Some(output.stdout),
            Ok(_) => None,
            Err(error) => {
                self.tried
                    .push(format!("curl could not run ({error}): install curl"));
                None
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::store::recipe::Role;

    #[test]
    fn raw_url_uses_pinned_commit_sha() {
        let source = Source::Git {
            repo: "owner/repo".to_owned(),
            reference: "0123456789abcdef0123456789abcdef01234567".to_owned(),
        };
        assert_eq!(
            raw_url(&source, "src/grammar.json"),
            "https://raw.githubusercontent.com/owner/repo/0123456789abcdef0123456789abcdef01234567/src/grammar.json"
        );
    }

    #[test]
    fn batch_args_omit_fail_flag_and_write_per_index() {
        let dir = Path::new("/tmp/batch-check");
        let items = vec![
            (0, "https://example.invalid/a".to_owned()),
            (1, "https://example.invalid/b".to_owned()),
        ];
        let args = build_batch_args(dir, &items);
        assert!(args.contains(&"-sSL".to_owned()));
        assert!(!args.contains(&"-fsSL".to_owned()));
        assert!(args.contains(&"--compressed".to_owned()));
        assert_eq!(
            &args[6..],
            &[
                "-o",
                "/tmp/batch-check/0",
                "https://example.invalid/a",
                "-o",
                "/tmp/batch-check/1",
                "https://example.invalid/b",
            ]
        );
    }

    #[test]
    fn temp_dir_cleans_up_on_drop() {
        let path = {
            let temp = TempDir::create().expect("create temp dir");
            let p = temp.path().to_path_buf();
            assert!(p.is_dir());
            p
        };
        assert!(!path.exists());
    }

    #[test]
    fn upstream_returns_verified_prefetched_bytes() {
        let bytes = b"{\"name\":\"demo\"}".to_vec();
        let digest = sha256(&bytes);
        let file = File {
            role: Role::Grammar,
            path: "src/grammar.json".to_owned(),
            bundled: false,
            sha256: digest,
        };
        let recipe = Recipe {
            name: "demo".to_owned(),
            abi: None,
            version: None,
            sources: vec![Source::Git {
                repo: "owner/repo".to_owned(),
                reference: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            }],
            files: vec![file.clone()],
        };
        let mut fetcher = Fetcher::new(&[], false);
        fetcher.prefetched.insert(digest, bytes.clone());
        assert_eq!(fetcher.upstream(&recipe, &file).expect("prefetched"), bytes);
        assert!(!fetcher.prefetched.contains_key(&digest));
    }
}
