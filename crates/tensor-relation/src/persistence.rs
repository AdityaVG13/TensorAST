//! Canonical relation-store snapshots, bound to the frozen schema digest and
//! stored under content-addressed roots. Decode validates every field and
//! fails closed on truncation, schema drift or digest mismatch.

use crate::model::{
    Absence, Edge, FieldValue, RelationStore, SCHEMA_DIGEST, SCHEMA_VERSION, Scope, intern_family,
    intern_field_key, intern_value, target_index,
};
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tensor_digest::Hasher;
use tensor_identity::wire::{
    Cursor, count, put_evidence, put_str, put_u8, put_u16, put_u32, put_u128,
};
use tensor_identity::{OrbitId, sha256};

const MAGIC: &[u8; 4] = b"TARL";
const VERSION: u16 = 2;

/// A committed relation root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRelation {
    digest: [u8; 32],
    path: PathBuf,
}

impl SavedRelation {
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

/// Why a relation root could not be opened.
#[derive(Debug)]
pub enum RelationRootError {
    /// Filesystem failure.
    Io(io::Error),
    /// Bytes do not match the requested digest.
    DigestMismatch,
    /// Bytes are not a valid relation snapshot.
    Decode(&'static str),
}

impl fmt::Display for RelationRootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "relation root io: {error}"),
            Self::DigestMismatch => f.write_str("relation digest does not match its bytes"),
            Self::Decode(reason) => write!(f, "relation snapshot is corrupt: {reason}"),
        }
    }
}

impl std::error::Error for RelationRootError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::DigestMismatch | Self::Decode(_) => None,
        }
    }
}

impl From<io::Error> for RelationRootError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl RelationStore {
    fn encoded_len(&self) -> usize {
        let mut len = 4 + 2 + 2 + 4 + 32 + 4;
        for edge in &self.edges {
            len += if edge.has_source() { 17 } else { 1 }
                + 16
                + 4
                + edge.family().len()
                + 18
                + if edge.group().is_some() { 5 } else { 1 }
                + 1;
        }
        len += 4;
        for field in &self.fields {
            len += 16 + 4 + field.key().len() + 4 + field.value().len() + 18;
        }
        len += 4;
        for absence in &self.absences {
            len += 4
                + absence.family().len()
                + match absence.denied() {
                    Some(denied) => 1 + 4 + denied.len(),
                    None => 1,
                }
                + 4
                + absence.scope().name().len()
                + 1
                + 4
                + absence.scope().covered().len() * 16
                + 18;
        }
        len
    }

    /// Canonical bytes, including the frozen schema identity.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.encoded_len());
        out.extend_from_slice(MAGIC);
        put_u16(&mut out, VERSION);
        put_u16(&mut out, 0);
        put_u32(&mut out, SCHEMA_VERSION);
        out.extend_from_slice(&SCHEMA_DIGEST);
        put_u32(&mut out, count(self.edges.len()));
        for edge in &self.edges {
            match edge.source() {
                Some(source) => {
                    put_u8(&mut out, 1);
                    put_u128(&mut out, source.bits());
                }
                None => put_u8(&mut out, 0),
            }
            put_u128(&mut out, edge.target().bits());
            put_str(&mut out, edge.family());
            put_evidence(&mut out, edge.evidence());
            match edge.group() {
                Some(group) => {
                    put_u8(&mut out, 1);
                    put_u32(&mut out, group);
                }
                None => put_u8(&mut out, 0),
            }
            put_u8(&mut out, u8::from(edge.uncertain()));
        }
        put_u32(&mut out, count(self.fields.len()));
        for field in &self.fields {
            put_u128(&mut out, field.orbit().bits());
            put_str(&mut out, field.key());
            put_str(&mut out, field.value());
            put_evidence(&mut out, field.evidence());
        }
        put_u32(&mut out, count(self.absences.len()));
        for absence in &self.absences {
            put_str(&mut out, absence.family());
            match absence.denied() {
                Some(denied) => {
                    put_u8(&mut out, 1);
                    put_str(&mut out, denied);
                }
                None => put_u8(&mut out, 0),
            }
            put_str(&mut out, absence.scope().name());
            put_u8(&mut out, u8::from(absence.scope().complete()));
            put_u32(&mut out, count(absence.scope().covered().len()));
            for id in absence.scope().covered() {
                put_u128(&mut out, id.bits());
            }
            put_evidence(&mut out, absence.evidence());
        }
        out
    }

    /// Digest of the canonical bytes.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        let mut h = Hasher::new();
        h.update(MAGIC);
        h.update(&VERSION.to_le_bytes());
        h.update(&0_u16.to_le_bytes());
        h.update(&SCHEMA_VERSION.to_le_bytes());
        h.update(&SCHEMA_DIGEST);
        h.update(&count(self.edges.len()).to_le_bytes());
        for edge in &self.edges {
            match edge.source() {
                Some(source) => {
                    h.update(&[1]);
                    h.update(&source.bits().to_le_bytes());
                }
                None => h.update(&[0]),
            }
            h.update(&edge.target().bits().to_le_bytes());
            hash_str(&mut h, edge.family());
            hash_evidence(&mut h, edge.evidence());
            match edge.group() {
                Some(group) => {
                    h.update(&[1]);
                    h.update(&group.to_le_bytes());
                }
                None => h.update(&[0]),
            }
            h.update(&[u8::from(edge.uncertain())]);
        }
        h.update(&count(self.fields.len()).to_le_bytes());
        for field in &self.fields {
            h.update(&field.orbit().bits().to_le_bytes());
            hash_str(&mut h, field.key());
            hash_str(&mut h, field.value());
            hash_evidence(&mut h, field.evidence());
        }
        h.update(&count(self.absences.len()).to_le_bytes());
        for absence in &self.absences {
            hash_str(&mut h, absence.family());
            match absence.denied() {
                Some(denied) => {
                    h.update(&[1]);
                    hash_str(&mut h, denied);
                }
                None => h.update(&[0]),
            }
            hash_str(&mut h, absence.scope().name());
            h.update(&[u8::from(absence.scope().complete())]);
            h.update(&count(absence.scope().covered().len()).to_le_bytes());
            for id in absence.scope().covered() {
                h.update(&id.bits().to_le_bytes());
            }
            hash_evidence(&mut h, absence.evidence());
        }
        h.finish()
    }

    /// Decode canonical bytes. Schema drift, truncation, unknown enums and
    /// trailing bytes are refused.
    ///
    /// # Errors
    ///
    /// Returns [`RelationRootError::Decode`] if `bytes` fail schema, bounds, or ordering validation.
    pub fn decode(bytes: &[u8]) -> Result<Self, RelationRootError> {
        Self::decode_inner(bytes).map_err(RelationRootError::Decode)
    }

    fn decode_inner(bytes: &[u8]) -> Result<Self, &'static str> {
        let mut r = Cursor::new(bytes, "truncated relation snapshot");
        if r.take(4)? != MAGIC {
            return Err("not a relation snapshot");
        }
        if r.u16()? != VERSION {
            return Err("unsupported relation version");
        }
        if r.u16()? != 0 {
            return Err("unsupported relation flags");
        }
        if r.u32()? != SCHEMA_VERSION {
            return Err("relation schema version drifted");
        }
        if r.take(32)? != SCHEMA_DIGEST {
            return Err("relation schema digest drifted");
        }
        let edges = decode_edges(&mut r)?;
        let fields = decode_fields(&mut r)?;
        let absences = decode_absences(&mut r)?;
        if r.remaining() != 0 {
            return Err("trailing bytes");
        }
        let by_target = target_index(&edges);
        let store = Self {
            edges,
            fields,
            absences,
            by_target,
        };
        store.validate()?;
        Ok(store)
    }

    fn validate(&self) -> Result<(), &'static str> {
        for pair in self.edges.windows(2) {
            if edge_order(&pair[0]) >= edge_order(&pair[1]) {
                return Err("edges are not in canonical order");
            }
        }
        for pair in self.fields.windows(2) {
            if field_order(&pair[0]) >= field_order(&pair[1]) {
                return Err("fields are not in canonical order");
            }
            if pair[0].orbit() == pair[1].orbit() && pair[0].key() == pair[1].key() {
                return Err("duplicate field key");
            }
        }
        for pair in self.absences.windows(2) {
            if absence_order(&pair[0]) > absence_order(&pair[1]) {
                return Err("absences are not in canonical order");
            }
        }
        Ok(())
    }

    /// Write the canonical snapshot through the shared immutable byte vault.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if creating or writing to the backing vault fails.
    pub fn save(&self, directory: impl AsRef<Path>) -> io::Result<SavedRelation> {
        let vault = tensor_vault::Vault::new(directory)?;
        let id = vault.put(&self.encode())?;
        Ok(SavedRelation {
            digest: id.bytes(),
            path: vault.root().join(id.hex()),
        })
    }

    /// Open and verify a committed relation root.
    ///
    /// # Errors
    ///
    /// Returns [`RelationRootError`] if reading fails, the digest mismatches, or snapshot bytes are corrupt.
    pub fn open(directory: impl AsRef<Path>, digest: [u8; 32]) -> Result<Self, RelationRootError> {
        let path = directory
            .as_ref()
            .join(tensor_vault::BlobId::from_bytes(digest).hex());
        let bytes = fs::read(path)?;
        if sha256(&bytes) != digest {
            return Err(RelationRootError::DigestMismatch);
        }
        Self::decode(&bytes)
    }
}

fn decode_edges(r: &mut Cursor<'_>) -> Result<Vec<Edge>, &'static str> {
    let edges = r.count(41)?;
    let mut edge_out = Vec::with_capacity(edges);
    for _ in 0..edges {
        let source = match r.u8()? {
            0 => None,
            1 => Some(r.orbit_id()?),
            _ => return Err("invalid edge source flag"),
        };
        let target = r.orbit_id()?;
        let family = intern_family(r.text()?);
        let evidence = r.evidence_unbounded()?;
        let group = match r.u8()? {
            0 => None,
            1 => Some(r.u32()?),
            _ => return Err("invalid edge group flag"),
        };
        let uncertain = match r.u8()? {
            0 => false,
            1 => true,
            _ => return Err("invalid edge uncertainty flag"),
        };
        edge_out.push(Edge::new(
            source,
            target,
            family,
            evidence,
            group,
            uncertain,
        ));
    }
    Ok(edge_out)
}

fn decode_fields(r: &mut Cursor<'_>) -> Result<Vec<FieldValue>, &'static str> {
    let fields = r.count(42)?;
    let mut field_out = Vec::with_capacity(fields);
    let mut field_values: HashMap<&str, Arc<str>> = HashMap::with_capacity(fields / 4);
    for _ in 0..fields {
        field_out.push(FieldValue {
            orbit: r.orbit_id()?,
            key: intern_field_key(r.text()?),
            value: intern_value(&mut field_values, r.text()?),
            evidence: r.evidence_unbounded()?,
        });
    }
    Ok(field_out)
}

fn decode_absences(r: &mut Cursor<'_>) -> Result<Vec<Absence>, &'static str> {
    let absences = r.count(32)?;
    let mut absence_out = Vec::with_capacity(absences);
    for _ in 0..absences {
        let family = intern_family(r.text()?);
        let denied = match r.u8()? {
            0 => None,
            1 => Some(intern_family(r.text()?)),
            _ => return Err("invalid denied-family flag"),
        };
        let name = r.string()?;
        let complete = match r.u8()? {
            0 => false,
            1 => true,
            _ => return Err("invalid scope completeness flag"),
        };
        let covered = r.count(16)?;
        let mut ids = BTreeSet::new();
        for _ in 0..covered {
            if !ids.insert(r.orbit_id()?) {
                return Err("duplicate covered identity");
            }
        }
        absence_out.push(Absence {
            family,
            denied,
            scope: Scope {
                name,
                covered: ids,
                complete,
            },
            evidence: r.evidence_unbounded()?,
        });
    }
    Ok(absence_out)
}

fn edge_order(edge: &Edge) -> (Option<OrbitId>, OrbitId, &str, Option<u32>, bool) {
    (
        edge.source(),
        edge.target(),
        edge.family(),
        edge.group(),
        edge.uncertain(),
    )
}

fn field_order(field: &FieldValue) -> (OrbitId, &str, &str) {
    (field.orbit(), field.key(), field.value())
}

fn absence_order(absence: &Absence) -> (&str, &str) {
    (absence.family(), absence.scope().name())
}

fn hash_str(h: &mut Hasher, value: &str) {
    h.update(&count(value.len()).to_le_bytes());
    h.update(value.as_bytes());
}

fn hash_evidence(h: &mut Hasher, evidence: &tensor_identity::Evidence) {
    let span = evidence.span();
    h.update(&[evidence.grade().to_byte(), evidence.channel().to_byte()]);
    h.update(&(span.start as u64).to_le_bytes());
    h.update(&(span.end as u64).to_le_bytes());
}
