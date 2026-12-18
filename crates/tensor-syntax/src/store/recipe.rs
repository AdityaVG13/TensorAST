//! The recipe line format: how one language file is rebuilt from upstream bytes.
//!
//! Std-only: `build.rs` includes this file through `#[path]` and the library
//! parses the same text with it.
//!
//! ```text
//! name rust
//! abi 15
//! version 0.24.2
//! source crate tree-sitter-rust 0.24.2 <sha256 of the .crate tarball>
//! source npm tree-sitter-rust 0.24.2 <sha256 of the .tgz tarball>
//! source git tree-sitter/tree-sitter-rust v0.24.2
//! file grammar src/grammar.json <sha256>
//! file license LICENSE <sha256>
//! file query highlights queries/highlights.scm <sha256>
//! file scanner @scanner.json <sha256>
//! ```
//!
//! Upstream paths are relative to the package root. `@name` names a
//! `TensorAST`-authored file resolved from `grammars/<dir>/` in a checkout or
//! `recipes/<language>/<name>` in a packaged crate.

use std::fmt;

/// A parsed recipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    /// Catalog name.
    pub name: String,
    /// Declared source grammar ABI.
    pub abi: Option<u16>,
    /// Source grammar version.
    pub version: Option<[u8; 3]>,
    /// Upstream locations, in preference order.
    pub sources: Vec<Source>,
    /// Pinned inputs, in recipe order.
    pub files: Vec<File>,
}

/// One place upstream bytes may come from; every byte is checked against the
/// recipe's input digests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A crates.io `.crate` tarball.
    Crate {
        /// Crate name.
        name: String,
        /// Crate version.
        version: String,
        /// SHA-256 of the tarball.
        sha256: [u8; 32],
    },
    /// An npm registry `.tgz` tarball.
    Npm {
        /// Package name, possibly scoped (`@scope/name`).
        package: String,
        /// Package version.
        version: String,
        /// SHA-256 of the tarball.
        sha256: [u8; 32],
    },
    /// Raw files of a GitHub repository at a ref.
    Git {
        /// `owner/repository`.
        repo: String,
        /// Tag or commit.
        reference: String,
    },
}

/// What an input is for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// The `grammar.json`.
    Grammar,
    /// The declarative scanner configuration.
    Scanner,
    /// The upstream licence text.
    License,
    /// A query pack, by pack name.
    Query(String),
}

/// One input file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// Its role.
    pub role: Role,
    /// Package-relative path, or plain file name when [`Self::bundled`].
    pub path: String,
    /// Authored by `TensorAST` (`@name` in recipe text).
    pub bundled: bool,
    /// SHA-256 of the exact bytes.
    pub sha256: [u8; 32],
}

/// A refused recipe line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeError {
    /// One-based line; 0 for a missing required line.
    pub line: usize,
    /// The broken rule and its fix.
    pub reason: String,
}

impl fmt::Display for RecipeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "recipe: {}", self.reason)
        } else {
            write!(f, "recipe line {}: {}", self.line, self.reason)
        }
    }
}

impl std::error::Error for RecipeError {}

impl Recipe {
    /// The file playing `role`, if listed.
    #[must_use]
    pub fn file(&self, role: &Role) -> Option<&File> {
        self.files.iter().find(|file| &file.role == role)
    }

    /// Canonical byte preimage for the store key of this recipe's compiled
    /// language file under `pkg_version` and `langfile_version`.
    #[must_use]
    pub fn key_input(&self, pkg_version: &str, langfile_version: u32) -> Vec<u8> {
        let mut out = Vec::from(&b"tensorast-recipe-store-v1\0"[..]);
        out.extend_from_slice(&langfile_version.to_le_bytes());
        put_str(&mut out, pkg_version);
        self.write_common_key_fields(&mut out);
        out
    }

    /// Canonical byte preimage for a checked-in language file's receipt key
    /// under `langfile_version`, independent of the crate version so version
    /// bumps do not invalidate unchanged shipped images.
    #[must_use]
    pub fn receipt_key_input(&self, langfile_version: u32) -> Vec<u8> {
        let mut out = Vec::from(&b"tensorast-language-receipt-v1\0"[..]);
        out.extend_from_slice(&langfile_version.to_le_bytes());
        self.write_common_key_fields(&mut out);
        out
    }

    fn write_common_key_fields(&self, out: &mut Vec<u8>) {
        put_str(out, &self.name);
        out.extend_from_slice(&self.abi.unwrap_or(0).to_le_bytes());
        match self.version {
            Some(version) => {
                out.push(1);
                out.extend_from_slice(&version);
            }
            None => out.extend_from_slice(&[0; 4]),
        }
        let inputs = self.key_files();
        let count = u32::try_from(inputs.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&count.to_le_bytes());
        for file in inputs {
            match &file.role {
                Role::Grammar => put_str(out, "grammar"),
                Role::Scanner => put_str(out, "scanner"),
                Role::Query(pack) => {
                    put_str(out, "query");
                    put_str(out, pack);
                }
                Role::License => {}
            }
            out.extend_from_slice(&file.sha256);
        }
    }

    /// The inputs [`Self::key_input`] binds, sorted by role: every file but
    /// the licence.
    #[must_use]
    pub fn key_files(&self) -> Vec<&File> {
        let mut files: Vec<&File> = self
            .files
            .iter()
            .filter(|file| file.role != Role::License)
            .collect();
        files.sort_by(|a, b| a.role.cmp(&b.role));
        files
    }

    /// Parse recipe text.
    ///
    /// # Errors
    /// The first refused line, or the first missing required line.
    #[allow(clippy::too_many_lines)]
    pub fn parse(text: &str) -> Result<Self, RecipeError> {
        let mut name = None;
        let mut abi = None;
        let mut version = None;
        let mut sources = Vec::new();
        let mut files: Vec<File> = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let line = index + 1;
            let fail = |reason: String| RecipeError { line, reason };
            let content = raw.trim();
            if content.is_empty() || content.starts_with('#') {
                continue;
            }
            let words: Vec<&str> = content.split_whitespace().collect();
            let once = |slot: bool, key: &str| {
                if slot {
                    Err(fail(format!("`{key}` appears twice; keep one")))
                } else {
                    Ok(())
                }
            };
            match words.as_slice() {
                ["name", value] => {
                    once(name.is_some(), "name")?;
                    if !is_name(value) {
                        return Err(fail(format!(
                            "name {value:?} must be lowercase ASCII letters, digits and `_`"
                        )));
                    }
                    name = Some((*value).to_owned());
                }
                ["abi", value] => {
                    once(abi.is_some(), "abi")?;
                    let parsed = value.parse::<u16>().ok().filter(|abi| *abi > 0);
                    abi = Some(parsed.ok_or_else(|| {
                        fail(format!("abi {value:?} must be a positive integer"))
                    })?);
                }
                ["version", value] => {
                    once(version.is_some(), "version")?;
                    version = Some(parse_version(value).ok_or_else(|| {
                        fail(format!("version {value:?} must be MAJOR.MINOR.PATCH, each 0-255"))
                    })?);
                }
                ["source", "crate", crate_name, crate_version, digest] => {
                    sources.push(Source::Crate {
                        name: (*crate_name).to_owned(),
                        version: (*crate_version).to_owned(),
                        sha256: digest_of(digest).map_err(fail)?,
                    });
                }
                ["source", "npm", package, package_version, digest] => {
                    sources.push(Source::Npm {
                        package: (*package).to_owned(),
                        version: (*package_version).to_owned(),
                        sha256: digest_of(digest).map_err(fail)?,
                    });
                }
                ["source", "git", repo, reference] => {
                    if repo.split('/').count() != 2 || !safe_segments(repo) {
                        return Err(fail(format!("git repository {repo:?} must be owner/name")));
                    }
                    sources.push(Source::Git {
                        repo: (*repo).to_owned(),
                        reference: (*reference).to_owned(),
                    });
                }
                ["source", kind, ..] => {
                    return Err(fail(format!(
                        "unknown source {kind:?}: use `crate NAME VERSION SHA256`, \
                         `npm PACKAGE VERSION SHA256` or `git OWNER/REPO REF`"
                    )));
                }
                ["file", "query", pack, path, digest] => {
                    if !is_pack(pack) {
                        return Err(fail(format!("query pack name {pack:?} is not a plain name")));
                    }
                    let file = file(Role::Query((*pack).to_owned()), path, digest).map_err(fail)?;
                    files.push(file);
                }
                ["file", role, path, digest] => {
                    let role = match *role {
                        "grammar" => Role::Grammar,
                        "scanner" => Role::Scanner,
                        "license" => Role::License,
                        other => {
                            return Err(fail(format!(
                                "unknown file role {other:?}: use grammar, scanner, license or \
                                 `query PACK`"
                            )));
                        }
                    };
                    files.push(file(role, path, digest).map_err(fail)?);
                }
                [key, ..] => {
                    return Err(fail(format!(
                        "unknown or malformed line {key:?}: expected name, abi, version, \
                         source or file with its fields"
                    )));
                }
                [] => {}
            }
            if let Some(last) = files.last()
                && files[..files.len() - 1].iter().any(|f| f.role == last.role)
            {
                return Err(fail(format!("file role {:?} appears twice", last.role)));
            }
        }
        let missing = |key: &str| RecipeError {
            line: 0,
            reason: format!("missing `{key}` line"),
        };
        let recipe = Self {
            name: name.ok_or_else(|| missing("name"))?,
            abi,
            version,
            sources,
            files,
        };
        if recipe.file(&Role::Grammar).is_none() {
            return Err(missing("file grammar"));
        }
        if recipe.sources.is_empty() && recipe.files.iter().any(|file| !file.bundled) {
            return Err(missing("source"));
        }
        Ok(recipe)
    }
}

/// The canonical text [`Recipe::parse`] reads back to an equal recipe.
impl fmt::Display for Recipe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "name {}", self.name)?;
        if let Some(abi) = self.abi {
            writeln!(f, "abi {abi}")?;
        }
        if let Some([major, minor, patch]) = self.version {
            writeln!(f, "version {major}.{minor}.{patch}")?;
        }
        for source in &self.sources {
            match source {
                Source::Crate {
                    name,
                    version,
                    sha256,
                } => writeln!(f, "source crate {name} {version} {}", hex(sha256))?,
                Source::Npm {
                    package,
                    version,
                    sha256,
                } => writeln!(f, "source npm {package} {version} {}", hex(sha256))?,
                Source::Git { repo, reference } => writeln!(f, "source git {repo} {reference}")?,
            }
        }
        for file in &self.files {
            writeln!(f, "file {} {file} {}", file.role, hex(&file.sha256))?;
        }
        Ok(())
    }
}

/// The recipe spelling of a role: `grammar`, `scanner`, `license` or
/// `query <pack>`.
impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Grammar => f.write_str("grammar"),
            Self::Scanner => f.write_str("scanner"),
            Self::License => f.write_str("license"),
            Self::Query(pack) => write!(f, "query {pack}"),
        }
    }
}

/// The recipe spelling of a file's path: `@name` when bundled.
impl fmt::Display for File {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.bundled {
            f.write_str("@")?;
        }
        f.write_str(&self.path)
    }
}

fn file(role: Role, path: &str, digest: &str) -> Result<File, String> {
    let sha256 = digest_of(digest)?;
    if let Some(bundled) = path.strip_prefix('@') {
        if bundled.is_empty() || bundled.contains(['/', '\\']) || bundled.starts_with('.') {
            return Err(format!(
                "bundled file {path:?} must be a plain file name"
            ));
        }
        return Ok(File {
            role,
            path: bundled.to_owned(),
            bundled: true,
            sha256,
        });
    }
    if path.starts_with('/') || path.contains('\\') || !safe_segments(path) {
        return Err(format!(
            "upstream path {path:?} must be relative to the package root without `..`"
        ));
    }
    Ok(File {
        role,
        path: path.to_owned(),
        bundled: false,
        sha256,
    })
}

fn put_str(buf: &mut Vec<u8>, text: &str) {
    let len = u32::try_from(text.len()).unwrap_or(u32::MAX);
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(text.as_bytes());
}

fn safe_segments(path: &str) -> bool {
    path.split('/')
        .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn is_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn is_pack(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn parse_version(value: &str) -> Option<[u8; 3]> {
    let mut parts = value.split('.');
    let version = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(version)
}

fn digest_of(text: &str) -> Result<[u8; 32], String> {
    parse_sha256(text).ok_or_else(|| {
        format!("{text:?} is not a SHA-256: write 64 lowercase hexadecimal digits")
    })
}

/// A SHA-256 written as 64 lowercase hexadecimal digits.
#[must_use]
pub fn parse_sha256(text: &str) -> Option<[u8; 32]> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let nibble = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let mut out = [0; 32];
    for (slot, pair) in out.iter_mut().zip(bytes.as_chunks::<2>().0) {
        *slot = nibble(pair[0])? << 4 | nibble(pair[1])?;
    }
    Some(out)
}

/// Lowercase hexadecimal of a digest.
#[must_use]
pub fn hex(digest: &[u8; 32]) -> String {
    tensor_digest::hex(digest)
}
