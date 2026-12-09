//! Canonical workspace snapshots: source text plus every file index, written to
//! a content-addressed root exactly like a single index root.

use crate::model::{File, Workspace};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tensor_identity::wire::{
    Cursor, count, put_bytes, put_span, put_str, put_u8, put_u16, put_u32, put_u128,
};
use tensor_identity::{CorroboratedField, Corroboration, Family, Index, Relation, sha256};

const MAGIC: &[u8; 4] = b"TAWS";
const VERSION: u16 = 4;

/// A committed workspace root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedWorkspace {
    digest: [u8; 32],
    path: PathBuf,
}

impl SavedWorkspace {
    /// Digest naming the root.
    #[must_use]
    pub const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// File storing the snapshot.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Why a workspace root could not be opened.
#[derive(Debug)]
pub enum OpenError {
    /// Filesystem failure.
    Io(io::Error),
    /// Bytes do not match the requested digest.
    DigestMismatch,
    /// Bytes are not a valid workspace snapshot.
    Decode(&'static str),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "workspace io: {error}"),
            Self::DigestMismatch => f.write_str("workspace digest does not match its bytes"),
            Self::Decode(reason) => write!(f, "workspace is corrupt: {reason}"),
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::DigestMismatch | Self::Decode(_) => None,
        }
    }
}

impl From<io::Error> for OpenError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl File {
    /// Canonical bytes of this file without its path.
    #[must_use]
    pub fn content_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        put_str(&mut out, &self.language);
        put_bytes(&mut out, &self.index.encode());
        put_u32(&mut out, count(self.bindings.len()));
        for binding in &self.bindings {
            put_str(&mut out, binding.adapter());
            put_str(&mut out, binding.name());
            put_span(&mut out, &binding.span());
            put_u128(&mut out, binding.target().bits());
            put_u8(
                &mut out,
                match binding.family() {
                    None => 0,
                    Some(Family::Bind) => 1,
                    Some(Family::Invoke) => 2,
                },
            );
        }
        put_u32(&mut out, count(self.fields.len()));
        for field in &self.fields {
            put_str(&mut out, field.adapter());
            put_str(&mut out, field.name());
            put_span(&mut out, &field.span());
            put_u128(&mut out, field.target().bits());
            put_str(&mut out, field.key());
            put_str(&mut out, field.value());
        }
        out
    }

    /// Content digest of [`Self::content_bytes`], cached after first use.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        *self.digest.get_or_init(|| sha256(&self.content_bytes()))
    }
}

impl Workspace {
    /// Canonical workspace bytes.
    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        put_u16(&mut out, VERSION);
        put_u16(&mut out, 0);
        put_u32(&mut out, count(self.files.len()));
        for (path, file) in &self.files {
            put_str(&mut out, path);
            out.extend_from_slice(&file.content_bytes());
        }
        out
    }

    /// Digest of the canonical bytes, computed once per mutation.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        *self.digest.get_or_init(|| sha256(&self.bytes()))
    }

    /// Write the canonical snapshot through the shared immutable byte vault.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if creating or writing to the backing vault fails.
    pub fn save(&self, directory: impl AsRef<Path>) -> io::Result<SavedWorkspace> {
        let vault = tensor_vault::Vault::new(directory)?;
        let id = vault.put(&self.bytes())?;
        Ok(SavedWorkspace {
            digest: id.bytes(),
            path: vault.root().join(id.hex()),
        })
    }

    /// Open and verify a committed workspace root.
    ///
    /// # Errors
    ///
    /// Returns [`OpenError`] if reading fails, the digest mismatches, or workspace bytes are corrupt.
    pub fn open(directory: impl AsRef<Path>, digest: [u8; 32]) -> Result<Self, OpenError> {
        let path = directory
            .as_ref()
            .join(tensor_vault::BlobId::from_bytes(digest).hex());
        let bytes = fs::read(path)?;
        if sha256(&bytes) != digest {
            return Err(OpenError::DigestMismatch);
        }
        let workspace = Self::decode(&bytes)?;
        let _ = workspace.digest.set(digest);
        Ok(workspace)
    }

    /// Decode canonical workspace bytes.
    ///
    /// # Errors
    ///
    /// Returns [`OpenError::Decode`] if `bytes` are truncated, malformed, or out of canonical order.
    pub fn decode(bytes: &[u8]) -> Result<Self, OpenError> {
        Self::decode_inner(bytes).map_err(OpenError::Decode)
    }

    fn decode_inner(bytes: &[u8]) -> Result<Self, &'static str> {
        let mut r = Cursor::new(bytes, "truncated workspace");
        if r.take(4)? != MAGIC {
            return Err("not a workspace snapshot");
        }
        if r.u16()? != VERSION {
            return Err("unsupported workspace version");
        }
        if r.u16()? != 0 {
            return Err("unsupported workspace flags");
        }
        let file_count = r.count(16)?;
        let mut files = BTreeMap::new();
        for _ in 0..file_count {
            let path = r.string()?;
            if files
                .keys()
                .next_back()
                .map(AsRef::as_ref)
                .is_some_and(|previous: &str| previous >= path.as_ref())
            {
                return Err("files are not in canonical path order");
            }
            let language = r.string()?;
            let index = Index::decode(r.bytes()?).map_err(|_| "file index is invalid")?;
            let source =
                core::str::from_utf8(index.source()).map_err(|_| "file source is not utf-8")?;
            let bindings = decode_file_bindings(&mut r, &index, source)?;
            let fields = decode_file_fields(&mut r, &index)?;
            if index.file() != path.as_ref()
                || index.language() != language.as_ref()
                || index.source_digest() != sha256(index.source())
                || index.source_len() != count(index.source().len())
            {
                return Err("file provenance does not match its index");
            }
            if files.contains_key(&path) {
                return Err("duplicate workspace path");
            }
            files.insert(
                path,
                File {
                    language,
                    index,
                    bindings,
                    fields,
                    digest: OnceLock::new(),
                },
            );
        }
        if r.remaining() != 0 {
            return Err("trailing bytes");
        }
        validate_cross_file_bindings(&files)?;
        Ok(Self {
            files,
            digest: OnceLock::new(),
            fingerprint: OnceLock::new(),
        })
    }
}

fn decode_file_bindings(
    r: &mut Cursor<'_>,
    index: &Index,
    source: &str,
) -> Result<Vec<Corroboration>, &'static str> {
    let bindings = r.count(16)?;
    let mut binding_out = Vec::with_capacity(bindings);
    for _ in 0..bindings {
        let adapter = r.string()?;
        let name = r.string()?;
        let span = r.span(index.source_len())?;
        let target = r.orbit_id()?;
        let family = match r.u8()? {
            0 => None,
            1 => Some(Family::Bind),
            2 => Some(Family::Invoke),
            _ => return Err("unknown binding family"),
        };
        let spelling = source
            .as_bytes()
            .get(span.start..span.end)
            .and_then(|bytes| core::str::from_utf8(bytes).ok());
        if spelling != Some(name.as_ref()) {
            return Err("binding name does not match the source span");
        }
        let reference = index
            .references()
            .iter()
            .find(|reference| reference.name_span() == span)
            .ok_or("binding span is not a structural reference")?;
        let local: Vec<&Relation> = index
            .relations()
            .iter()
            .filter(|relation| relation.name_span() == span)
            .collect();
        let expected = match local.iter().find(|relation| relation.target() == target) {
            Some(relation) => Some(relation.family()),
            None if local.is_empty() => Some(if reference.kind() == "call" {
                Family::Invoke
            } else {
                Family::Bind
            }),
            None => return Err("binding conflicts with a local structural relation"),
        };
        if family != expected {
            return Err("binding family disagrees with its structural reference");
        }
        binding_out.push(Corroboration::new(&adapter, &name, span, target, family));
    }
    Ok(binding_out)
}

fn decode_file_fields(
    r: &mut Cursor<'_>,
    index: &Index,
) -> Result<Vec<CorroboratedField>, &'static str> {
    let fields = r.count(32)?;
    let mut field_out = Vec::with_capacity(fields);
    for _ in 0..fields {
        let adapter = r.string()?;
        let name = r.string()?;
        let span = r.span(index.source_len())?;
        let target = r.orbit_id()?;
        let key = r.string()?;
        let value = r.string()?;
        if key.is_empty() || value.is_empty() || key.len() > 64 || value.len() > 256 {
            return Err("field key or value is out of bounds");
        }
        let spelling = index
            .source()
            .get(span.start..span.end)
            .and_then(|bytes| core::str::from_utf8(bytes).ok());
        if spelling != Some(name.as_ref()) {
            return Err("field name does not match the source span");
        }
        let Some(orbit) = index
            .orbits()
            .iter()
            .find(|orbit| orbit.id() == target && orbit.name() == name.as_ref())
        else {
            return Err("field target is not a matching orbit");
        };
        if orbit.span().start > span.start || span.end > orbit.span().end {
            return Err("field span is outside its orbit");
        }
        let expected = match key.as_ref() {
            "name" => Some(orbit.name()),
            "kind" => Some(orbit.kind()),
            "scope" => Some(orbit.scope()),
            "file" => Some(index.file()),
            _ => None,
        };
        if expected.is_some_and(|expected| expected != value.as_ref()) {
            return Err("field conflicts with its structural value");
        }
        field_out.push(CorroboratedField::new(
            &adapter, &name, span, target, &key, &value,
        ));
    }
    Ok(field_out)
}

fn validate_cross_file_bindings(files: &BTreeMap<Box<str>, File>) -> Result<(), &'static str> {
    let mut known = BTreeMap::new();
    for file in files.values() {
        for orbit in file.index.orbits() {
            if known.insert(orbit.id(), orbit.name()).is_some() {
                return Err("duplicate orbit identity across files");
            }
        }
    }
    for file in files.values() {
        for binding in &file.bindings {
            match known.get(&binding.target()) {
                Some(name) if *name == binding.name() => {}
                Some(_) => return Err("binding name disagrees with its target orbit"),
                None => return Err("binding target is not in the workspace"),
            }
        }
    }
    Ok(())
}
