//! Canonical workspace snapshots: source text plus every file index, written to
//! a content-addressed root exactly like a single index root.

use crate::model::{File, Workspace};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tensor_digest::Hasher;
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

struct BufferedHasher {
    hasher: Hasher,
    buf: [u8; 512],
    used: usize,
}

impl BufferedHasher {
    const fn new() -> Self {
        Self {
            hasher: Hasher::new(),
            buf: [0; 512],
            used: 0,
        }
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        if bytes.len() <= self.buf.len() - self.used {
            self.buf[self.used..self.used + bytes.len()].copy_from_slice(bytes);
            self.used += bytes.len();
            return;
        }
        if self.used > 0 {
            self.hasher.update(&self.buf[..self.used]);
            self.used = 0;
        }
        if bytes.len() >= self.buf.len() {
            self.hasher.update(bytes);
        } else {
            self.buf[..bytes.len()].copy_from_slice(bytes);
            self.used = bytes.len();
        }
    }

    fn flush(&mut self) {
        if self.used > 0 {
            self.hasher.update(&self.buf[..self.used]);
            self.used = 0;
        }
    }

    fn finish(mut self) -> [u8; 32] {
        self.flush();
        self.hasher.finish()
    }
}

#[inline]
fn hash_u8(h: &mut BufferedHasher, value: u8) {
    h.write(&[value]);
}

#[inline]
fn hash_u16(h: &mut BufferedHasher, value: u16) {
    h.write(&value.to_le_bytes());
}

#[inline]
fn hash_u32(h: &mut BufferedHasher, value: u32) {
    h.write(&value.to_le_bytes());
}

#[inline]
fn hash_u128(h: &mut BufferedHasher, value: u128) {
    h.write(&value.to_le_bytes());
}

#[inline]
fn hash_bytes(h: &mut BufferedHasher, value: &[u8]) {
    hash_u32(h, count(value.len()));
    h.write(value);
}

#[inline]
fn hash_str(h: &mut BufferedHasher, value: &str) {
    hash_bytes(h, value.as_bytes());
}

#[inline]
fn hash_span(h: &mut BufferedHasher, span: &core::ops::Range<usize>) {
    let mut tmp = [0u8; 16];
    tmp[..8].copy_from_slice(&(span.start as u64).to_le_bytes());
    tmp[8..].copy_from_slice(&(span.end as u64).to_le_bytes());
    h.write(&tmp);
}

impl File {
    fn hash_content(&self, h: &mut BufferedHasher) {
        hash_str(h, &self.language);
        let index_len = self.index.encoded_len();
        hash_u32(h, count(index_len));
        h.flush();
        self.index.hash_canonical(&mut h.hasher);
        hash_u32(h, count(self.bindings.len()));
        for binding in &self.bindings {
            hash_str(h, binding.adapter());
            hash_str(h, binding.name());
            hash_span(h, &binding.span());
            hash_u128(h, binding.target().bits());
            hash_u8(
                h,
                match binding.family() {
                    None => 0,
                    Some(Family::Bind) => 1,
                    Some(Family::Invoke) => 2,
                },
            );
        }
        hash_u32(h, count(self.fields.len()));
        for field in &self.fields {
            hash_str(h, field.adapter());
            hash_str(h, field.name());
            hash_span(h, &field.span());
            hash_u128(h, field.target().bits());
            hash_str(h, field.key());
            hash_str(h, field.value());
        }
    }

    fn append_content_bytes(&self, out: &mut Vec<u8>) {
        put_str(out, &self.language);
        put_bytes(out, &self.index.encode());
        put_u32(out, count(self.bindings.len()));
        for binding in &self.bindings {
            put_str(out, binding.adapter());
            put_str(out, binding.name());
            put_span(out, &binding.span());
            put_u128(out, binding.target().bits());
            put_u8(
                out,
                match binding.family() {
                    None => 0,
                    Some(Family::Bind) => 1,
                    Some(Family::Invoke) => 2,
                },
            );
        }
        put_u32(out, count(self.fields.len()));
        for field in &self.fields {
            put_str(out, field.adapter());
            put_str(out, field.name());
            put_span(out, &field.span());
            put_u128(out, field.target().bits());
            put_str(out, field.key());
            put_str(out, field.value());
        }
    }

    /// Canonical bytes of this file without its path.
    #[must_use]
    pub fn content_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(
            4 + self.language.len()
                + 4
                + self.index.encoded_len()
                + 8
                + self.bindings.len() * 48
                + self.fields.len() * 64,
        );
        self.append_content_bytes(&mut out);
        out
    }

    /// Content digest of [`Self::content_bytes`], cached after first use.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        *self.digest.get_or_init(|| {
            let mut hasher = BufferedHasher::new();
            self.hash_content(&mut hasher);
            hasher.finish()
        })
    }
}

impl Workspace {
    /// Canonical workspace bytes.
    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        let estimated: usize = 12
            + self
                .files
                .iter()
                .map(|(path, file)| {
                    4 + path.len()
                        + 4
                        + file.language.len()
                        + 4
                        + file.index.encoded_len()
                        + 8
                        + file.bindings.len() * 48
                        + file.fields.len() * 64
                })
                .sum::<usize>();
        let mut out = Vec::with_capacity(estimated);
        out.extend_from_slice(MAGIC);
        put_u16(&mut out, VERSION);
        put_u16(&mut out, 0);
        put_u32(&mut out, count(self.files.len()));
        for (path, file) in &self.files {
            put_str(&mut out, path);
            file.append_content_bytes(&mut out);
        }
        out
    }

    /// Digest of the canonical bytes, computed once per mutation.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        *self.digest.get_or_init(|| {
            let mut hasher = BufferedHasher::new();
            hasher.write(MAGIC);
            hash_u16(&mut hasher, VERSION);
            hash_u16(&mut hasher, 0);
            hash_u32(&mut hasher, count(self.files.len()));
            for (path, file) in &self.files {
                hash_str(&mut hasher, path);
                file.hash_content(&mut hasher);
            }
            hasher.finish()
        })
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
