//! Fetching recipe inputs: mirror locations first (`--from`), then the
//! recipe's own sources. Network access goes through the `curl` program, so no
//! HTTP or TLS crate is linked. Every byte returned has been checked against
//! the recipe's digest; a source that serves other bytes is skipped.
use super::recipe::{File, Recipe, Source, hex};
use super::{StoreError, StoreErrorKind, sha256};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

/// A tarball member: package-relative path and bytes.
type Member = (String, Vec<u8>);

const USER_AGENT: &str = "TensorAST";

/// One add call's fetch state: the mirrors, whether listed sources may be
/// downloaded, and the tarballs already unpacked.
pub(super) struct Fetcher<'a> {
    from: &'a [String],
    network: bool,
    tarballs: HashMap<[u8; 32], Option<Vec<Member>>>,
    tried: Vec<String>,
}

impl<'a> Fetcher<'a> {
    pub(super) fn new(from: &'a [String], network: bool) -> Self {
        Self {
            from,
            network,
            tarballs: HashMap::new(),
            tried: Vec::new(),
        }
    }

    pub(super) fn mirrored(&mut self, digest: &[u8; 32], alternates: &[String]) -> Option<Vec<u8>> {
        let names: Vec<String> = std::iter::once(hex(digest)).chain(alternates.iter().cloned()).collect();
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

    /// The upstream `file` of `recipe`, verified.
    pub(super) fn upstream(&mut self, recipe: &Recipe, file: &File) -> Result<Vec<u8>, StoreError> {
        self.tried.clear();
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
            format!("{name}: no source served {path} with SHA-256 {} (tried {tried})", hex(digest)),
            fix,
        )
    }

    fn source_file(&mut self, source: &Source, path: &str) -> Option<Vec<u8>> {
        match source {
            Source::Crate { name, version, sha256: digest } => {
                let url = format!("https://static.crates.io/crates/{name}/{name}-{version}.crate");
                self.member(&url, digest, path)
            }
            Source::Npm { package, version, sha256: digest } => {
                let base = package.rsplit('/').next().unwrap_or(package);
                let url = format!("https://registry.npmjs.org/{package}/-/{base}-{version}.tgz");
                self.member(&url, digest, path)
            }
            Source::Git { repo, reference } => {
                if !self.network {
                    return None;
                }
                let url = format!("https://raw.githubusercontent.com/{repo}/{reference}/{path}");
                let bytes = self.download(&url);
                if bytes.is_none() {
                    self.tried.push(format!("{url}: unavailable"));
                }
                bytes
            }
        }
    }

    /// Member `path` (relative to the package root) of the tarball at `url`.
    fn member(&mut self, url: &str, digest: &[u8; 32], path: &str) -> Option<Vec<u8>> {
        if !self.tarballs.contains_key(digest) {
            let unpacked = self.tarball(url, digest);
            self.tarballs.insert(*digest, unpacked);
        }
        let members = self.tarballs.get(digest)?.as_ref()?;
        let found = members.iter().find(|(name, _)| name == path).map(|(_, bytes)| bytes.clone());
        if found.is_none() {
            self.tried.push(format!("{url}: no member {path}"));
        }
        found
    }

    fn tarball(&mut self, url: &str, digest: &[u8; 32]) -> Option<Vec<Member>> {
        let packed = if let Some(bytes) = self.mirrored(digest, &[]) {
            bytes
        } else {
            if !self.network {
                return None;
            }
            let Some(bytes) = self.download(url) else {
                self.tried.push(format!("{url}: unavailable"));
                return None;
            };
            if &sha256(&bytes) != digest {
                self.tried.push(format!("{url}: tarball differs from its pinned SHA-256"));
                return None;
            }
            bytes
        };
        let Some(archive) = crate::gzip::inflate_gzip(&packed) else {
            self.tried.push(format!("{url}: not a gzip tarball"));
            return None;
        };
        match super::tar::members(&archive) {
            Ok(members) => Some(
                members
                    .into_iter()
                    .filter_map(|(name, bytes)| {
                        let (_, inner) = name.split_once('/')?;
                        Some((inner.to_owned(), bytes.to_vec()))
                    })
                    .collect(),
            ),
            Err(reason) => {
                self.tried.push(format!("{url}: {reason}"));
                None
            }
        }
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
            .args(["-fsSL", "--retry", "2", "-A", USER_AGENT, url])
            .output();
        match output {
            Ok(output) if output.status.success() => Some(output.stdout),
            Ok(_) => None,
            Err(error) => {
                self.tried.push(format!("curl could not run ({error}): install curl"));
                None
            }
        }
    }
}
