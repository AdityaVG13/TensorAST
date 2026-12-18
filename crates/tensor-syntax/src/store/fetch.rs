//! Fetching recipe inputs: mirror locations first (`--from`), then the
//! recipe's pinned git commit sources via `curl --compressed`. No HTTP or TLS
//! crate is linked, and no tarballs or package registries are used. Every byte
//! returned has been checked against the recipe's digest; a source that serves
//! other bytes is skipped.
use super::recipe::{File, Recipe, Source, hex};
use super::{StoreError, StoreErrorKind, sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

const USER_AGENT: &str = "TensorAST";
const CONNECT_TIMEOUT: &str = "30";
const MAX_TIME: &str = "120";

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

fn is_allowed_url(url: &str) -> bool {
    let valid_scheme = url.starts_with("http://")
        || url.starts_with("https://")
        || url.starts_with("file://");
    valid_scheme && url.bytes().all(|b| b > 0x20 && b != 0x7f)
}

fn raw_url(source: &Source, path: &str) -> String {
    let Source::Git { repo, reference } = source;
    format!("https://raw.githubusercontent.com/{repo}/{reference}/{path}")
}

fn build_batch_args(dir: &Path, items: &[(usize, String)]) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("-sSL"),
        OsString::from("-g"),
        OsString::from("--compressed"),
        OsString::from("--connect-timeout"),
        OsString::from(CONNECT_TIMEOUT),
        OsString::from("--max-time"),
        OsString::from(MAX_TIME),
        OsString::from("--retry"),
        OsString::from("2"),
        OsString::from("-A"),
        OsString::from(USER_AGENT),
    ];
    for (idx, url) in items {
        if !url.starts_with("https://") || url.bytes().any(|b| b <= 0x20 || b == 0x7f) {
            continue;
        }
        args.push(OsString::from("-o"));
        args.push(dir.join(idx.to_string()).into_os_string());
        args.push(OsString::from(url));
    }
    args
}

/// One add call's fetch state: the mirrors, whether listed sources may be
/// downloaded, and per-recipe bytes prefetched in a single batched `curl`
/// connection.
pub(super) struct Fetcher<'a> {
    from: &'a [String],
    network: bool,
    prefetched: HashMap<[u8; 32], Vec<u8>>,
    failed_urls: HashMap<String, String>,
    failed_mirrors: HashMap<(String, String, [u8; 32]), Option<String>>,
    curl_missing: Option<String>,
    tried: Vec<String>,
}

impl<'a> Fetcher<'a> {
    pub(super) fn new(from: &'a [String], network: bool) -> Self {
        Self {
            from,
            network,
            prefetched: HashMap::new(),
            failed_urls: HashMap::new(),
            failed_mirrors: HashMap::new(),
            curl_missing: None,
            tried: Vec::new(),
        }
    }

    /// Release per-recipe cached bytes and failure records so memory stays
    /// bounded across large `--all` installs.
    pub(super) fn clear_recipe_cache(&mut self) {
        self.prefetched.clear();
        self.failed_urls.clear();
        self.failed_mirrors.clear();
    }

    /// Verified bytes cached for `digest` during the current recipe. Does not
    /// remove the entry so distinct roles sharing one digest both hit it.
    pub(super) fn prefetched(&self, digest: &[u8; 32]) -> Option<Vec<u8>> {
        self.prefetched
            .get(digest)
            .filter(|bytes| &sha256(bytes) == digest)
            .cloned()
    }

    pub(super) fn mirrored(&mut self, digest: &[u8; 32], alternates: &[String]) -> Option<Vec<u8>> {
        let names: Vec<String> = std::iter::once(hex(digest))
            .chain(alternates.iter().cloned())
            .collect();
        for location in self.from {
            for name in &names {
                let key = (location.clone(), name.clone(), *digest);
                if let Some(prev) = self.failed_mirrors.get(&key) {
                    if let Some(reason) = prev {
                        self.tried.push(format!("{location}/{name}: {reason}"));
                    }
                    continue;
                }
                let Some(bytes) = self.read_location(location, name) else {
                    self.failed_mirrors.insert(key, None);
                    continue;
                };
                if &sha256(&bytes) == digest {
                    return Some(bytes);
                }
                self.failed_mirrors.insert(key, Some("other bytes".to_owned()));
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
        if !self.network || files.is_empty() || self.curl_missing.is_some() {
            return;
        }
        let mut seen = HashSet::new();
        let mut missing: Vec<&File> = Vec::new();
        for &file in files {
            if self.prefetched(&file.sha256).is_some()
                || !seen.insert((file.sha256, file.path.as_str()))
            {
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
            let remaining: Vec<(&File, String)> = missing
                .iter()
                .copied()
                .filter(|file| self.prefetched(&file.sha256).is_none())
                .map(|file| (file, raw_url(source, &file.path)))
                .filter(|(_, url)| !self.failed_urls.contains_key(url))
                .collect();
            if remaining.is_empty() {
                break;
            }
            if remaining.len() == 1 {
                let (file, url) = &remaining[0];
                match self.download(url) {
                    Some(bytes) if sha256(&bytes) == file.sha256 => {
                        self.prefetched.insert(file.sha256, bytes);
                    }
                    Some(_) => {
                        self.failed_urls.insert(url.clone(), "other bytes".to_owned());
                    }
                    None => {
                        if self.curl_missing.is_some() {
                            return;
                        }
                        self.failed_urls.insert(url.clone(), "unavailable".to_owned());
                    }
                }
                continue;
            }
            let Ok(temp_dir) = TempDir::create() else {
                return;
            };
            let items: Vec<(usize, String)> = remaining
                .iter()
                .enumerate()
                .map(|(idx, (_, url))| (idx, url.clone()))
                .collect();
            let args = build_batch_args(temp_dir.path(), &items);
            if let Err(error) = Command::new("curl").args(&args).output() {
                self.curl_missing = Some(format!("curl could not run ({error}): install curl"));
                return;
            }
            for (idx, (file, url)) in remaining.iter().enumerate() {
                let out_path = temp_dir.path().join(idx.to_string());
                match std::fs::read(&out_path) {
                    Ok(bytes) if sha256(&bytes) == file.sha256 => {
                        self.prefetched.insert(file.sha256, bytes);
                    }
                    Ok(_) => {
                        self.failed_urls.insert(url.clone(), "other bytes".to_owned());
                    }
                    Err(_) => {
                        self.failed_urls.insert(url.clone(), "unavailable".to_owned());
                    }
                }
            }
        }
    }

    /// Fetch `file` of `recipe`, checking the per-recipe cache, then mirrors
    /// (with `alternates`), then pinned git sources, verifying SHA-256.
    pub(super) fn fetch(
        &mut self,
        recipe: &Recipe,
        file: &File,
        alternates: &[String],
    ) -> Result<Vec<u8>, StoreError> {
        if let Some(bytes) = self.prefetched(&file.sha256) {
            return Ok(bytes);
        }
        self.tried.clear();
        if let Some(bytes) = self.mirrored(&file.sha256, alternates) {
            self.prefetched.insert(file.sha256, bytes.clone());
            return Ok(bytes);
        }
        if self.curl_missing.is_none() {
            for source in &recipe.sources {
                if !self.network {
                    continue;
                }
                let url = raw_url(source, &file.path);
                if let Some(reason) = self.failed_urls.get(&url) {
                    self.tried.push(format!("{url}: {reason}"));
                    continue;
                }
                match self.download(&url) {
                    Some(bytes) if sha256(&bytes) == file.sha256 => {
                        self.prefetched.insert(file.sha256, bytes.clone());
                        return Ok(bytes);
                    }
                    Some(_) => {
                        self.failed_urls.insert(url.clone(), "other bytes".to_owned());
                        self.tried.push(format!("{url}: other bytes"));
                    }
                    None => {
                        if self.curl_missing.is_some() {
                            break;
                        }
                        self.failed_urls.insert(url.clone(), "unavailable".to_owned());
                        self.tried.push(format!("{url}: unavailable"));
                    }
                }
            }
        }
        if let Some(message) = &self.curl_missing {
            self.tried.push(message.clone());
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

    fn read_location(&mut self, location: &str, name: &str) -> Option<Vec<u8>> {
        if is_allowed_url(location) {
            let local = location.starts_with("file://");
            if !local && !self.network {
                return None;
            }
            return self.download(&format!("{}/{name}", location.trim_end_matches('/')));
        }
        std::fs::read(Path::new(location).join(name)).ok()
    }

    fn download(&mut self, url: &str) -> Option<Vec<u8>> {
        if !is_allowed_url(url) || self.curl_missing.is_some() {
            return None;
        }
        let output = Command::new("curl")
            .args([
                "-fsSL",
                "-g",
                "--compressed",
                "--connect-timeout",
                CONNECT_TIMEOUT,
                "--max-time",
                MAX_TIME,
                "--retry",
                "2",
                "-A",
                USER_AGENT,
                "--",
                url,
            ])
            .output();
        match output {
            Ok(output) if output.status.success() => Some(output.stdout),
            Ok(_) => None,
            Err(error) => {
                self.curl_missing = Some(format!("curl could not run ({error}): install curl"));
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

    fn sample_recipe(file: File) -> Recipe {
        Recipe {
            name: "demo".to_owned(),
            abi: None,
            version: None,
            sources: vec![Source::Git {
                repo: "owner/repo".to_owned(),
                reference: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            }],
            files: vec![file],
        }
    }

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
    fn batch_args_harden_curl_and_write_per_index() {
        let dir = Path::new("batch-check");
        let items = vec![
            (0, "https://example.invalid/a".to_owned()),
            (1, "https://example.invalid/b".to_owned()),
        ];
        let args = build_batch_args(dir, &items);
        let expected = vec![
            OsString::from("-sSL"),
            OsString::from("-g"),
            OsString::from("--compressed"),
            OsString::from("--connect-timeout"),
            OsString::from(CONNECT_TIMEOUT),
            OsString::from("--max-time"),
            OsString::from(MAX_TIME),
            OsString::from("--retry"),
            OsString::from("2"),
            OsString::from("-A"),
            OsString::from(USER_AGENT),
            OsString::from("-o"),
            dir.join("0").into_os_string(),
            OsString::from("https://example.invalid/a"),
            OsString::from("-o"),
            dir.join("1").into_os_string(),
            OsString::from("https://example.invalid/b"),
        ];
        assert!(!args.contains(&OsString::from("-fsSL")));
        assert_eq!(args, expected);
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
    fn read_location_rejects_non_http_file_schemes_and_flag_like_urls() {
        let mut fetcher = Fetcher::new(&[], true);
        assert_eq!(fetcher.read_location("-K://foo", "x"), None);
        assert_eq!(fetcher.read_location("ftp://example.invalid", "x"), None);
        assert!(fetcher.curl_missing.is_none());
        assert!(!is_allowed_url("https://example.invalid/a\nb"));
        assert!(is_allowed_url("https://example.invalid/a"));
        assert!(is_allowed_url("file:///tmp/mirror"));
    }

    #[test]
    fn fetch_uses_prefetched_without_removing_and_rejects_tampered_cache() {
        let bytes = b"{\"name\":\"demo\"}".to_vec();
        let digest = sha256(&bytes);
        let file = File {
            role: Role::Grammar,
            path: "src/grammar.json".to_owned(),
            bundled: false,
            sha256: digest,
        };
        let recipe = sample_recipe(file.clone());
        let mut fetcher = Fetcher::new(&[], false);
        fetcher.prefetched.insert(digest, bytes.clone());
        assert_eq!(fetcher.fetch(&recipe, &file, &[]).expect("first"), bytes);
        assert_eq!(fetcher.fetch(&recipe, &file, &[]).expect("second"), bytes);

        fetcher.prefetched.insert(digest, b"tampered".to_vec());
        let error = fetcher.fetch(&recipe, &file, &[]).expect_err("tampered rejected");
        assert_eq!(error.kind, StoreErrorKind::Fetch);

        fetcher.clear_recipe_cache();
        assert!(fetcher.prefetched.is_empty());
        assert!(fetcher.failed_urls.is_empty());
        assert!(fetcher.failed_mirrors.is_empty());
    }

    #[test]
    fn fetch_skips_failed_batch_url_and_reports_diagnostic() {
        let bytes = b"{\"name\":\"demo\"}".to_vec();
        let digest = sha256(&bytes);
        let file = File {
            role: Role::Grammar,
            path: "src/grammar.json".to_owned(),
            bundled: false,
            sha256: digest,
        };
        let recipe = sample_recipe(file.clone());
        let url = raw_url(&recipe.sources[0], &file.path);
        let mut fetcher = Fetcher::new(&[], true);
        fetcher.failed_urls.insert(url.clone(), "other bytes".to_owned());
        let error = fetcher.fetch(&recipe, &file, &[]).expect_err("recorded failure");
        assert_eq!(error.kind, StoreErrorKind::Fetch);
        assert!(error.detail.contains(&url), "{error}");
        assert!(error.detail.contains("other bytes"), "{error}");
    }

    #[test]
    fn fetch_preserves_mirror_alternate_diagnostic_and_avoids_reread() {
        let mirror = TempDir::create().expect("create mirror dir");
        let good = b"MIT".to_vec();
        let digest = sha256(&good);
        let alt = "demo.LICENSE".to_owned();
        let alt_path = mirror.path().join(&alt);
        std::fs::write(&alt_path, b"corrupt").expect("write corrupt license");
        let file = File {
            role: Role::License,
            path: "LICENSE".to_owned(),
            bundled: false,
            sha256: digest,
        };
        let recipe = sample_recipe(file.clone());
        let locations = vec![mirror.path().display().to_string()];
        let mut fetcher = Fetcher::new(&locations, false);
        fetcher.prefetch(&recipe, &[&file]);
        let error = fetcher
            .fetch(&recipe, &file, std::slice::from_ref(&alt))
            .expect_err("corrupt alternate rejected");
        assert_eq!(error.kind, StoreErrorKind::Fetch);
        assert!(error.detail.contains("demo.LICENSE: other bytes"), "{error}");

        std::fs::write(&alt_path, &good).expect("replace with valid license");
        let cached = fetcher
            .fetch(&recipe, &file, std::slice::from_ref(&alt))
            .expect_err("cached mirror failure prevents reread");
        assert!(cached.detail.contains("demo.LICENSE: other bytes"), "{cached}");

        fetcher.clear_recipe_cache();
        assert_eq!(
            fetcher
                .fetch(&recipe, &file, std::slice::from_ref(&alt))
                .expect("after cache clear reads valid license"),
            good
        );
    }

    #[test]
    fn prefetch_with_network_off_does_not_fetch() {
        let bytes = b"{\"name\":\"demo\"}".to_vec();
        let digest = sha256(&bytes);
        let file_a = File {
            role: Role::Grammar,
            path: "src/grammar.json".to_owned(),
            bundled: false,
            sha256: digest,
        };
        let file_b = File {
            role: Role::License,
            path: "LICENSE".to_owned(),
            bundled: false,
            sha256: sha256(b"MIT"),
        };
        let recipe = sample_recipe(file_a.clone());
        let mut fetcher = Fetcher::new(&[], false);
        fetcher.prefetch(&recipe, &[&file_a, &file_b]);
        assert!(fetcher.prefetched.is_empty());
        assert!(fetcher.failed_urls.is_empty());
    }

    #[test]
    fn fetch_reports_curl_missing_once_without_spawning() {
        let bytes = b"{\"name\":\"demo\"}".to_vec();
        let digest = sha256(&bytes);
        let file = File {
            role: Role::Grammar,
            path: "src/grammar.json".to_owned(),
            bundled: false,
            sha256: digest,
        };
        let recipe = sample_recipe(file.clone());
        let mut fetcher = Fetcher::new(&[], true);
        fetcher.curl_missing = Some("curl could not run (missing): install curl".to_owned());
        let error = fetcher.fetch(&recipe, &file, &[]).expect_err("curl missing");
        assert_eq!(error.kind, StoreErrorKind::Fetch);
        assert_eq!(error.detail.matches("curl could not run").count(), 1, "{error}");
    }
}
