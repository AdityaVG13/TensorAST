//! Immutable epoch manifests over a content-addressed vault.
//!
//! A root names its parent, the exact vault root, two independently
//! checksummed catalogs (segments and packs), and a receipt root. A catalog is
//! one vault blob holding a member count, ordered member ids and an integrity
//! trailer, so it is consumed all-or-nothing: loading a root verifies every
//! catalog and confirms every catalog member is present. Member bytes are
//! verified by the vault when read.
//!
//! Publication is explicit: [`EpochStore::root`] stores the catalogs,
//! [`EpochStore::stage`] stores the manifest, and [`EpochStore::publish`]
//! replaces `CURRENT`; [`EpochStore::commit`] runs all three. `publish` takes
//! an exclusive advisory file lock on `LEASE` (the OS releases it on process
//! exit, so there is no TTL and no stale-steal window), re-checks the expected
//! parent, then replaces the pointer with one atomic rename. A process crash
//! before that rename leaves the prior pointer. Directory sync is best effort,
//! so a power loss can undo an acknowledged rename.
//!
//! `JOURNAL` is an append-only list of published root ids written after the
//! pointer rename on a best-effort basis; appends happen under the lease, so
//! line order is publication order. A failed journal append does not undo a
//! published pointer, and [`EpochStore::audit`] reports the degraded journal
//! through `current_journaled`. `CURRENT` records the journal length at its
//! publication (where its own line begins), so every journal line from there
//! on, apart from that own line, was published later. A power loss can undo
//! the rename while the synced journal line survives; [`EpochStore::recover`]
//! then returns the newest readable root published after `CURRENT`, else
//! `CURRENT`, else the root a corrupt pointer still names or the newest
//! readable journal entry. A root published again later is ordered by its new
//! line, never by its first one. A journal whose length cannot be read refuses
//! publication. [`EpochStore::repair`] republishes the recovered root under the
//! lease.
//!
//! No daemon, watcher or background thread is involved.

#![forbid(unsafe_code)]

use std::fmt;
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use tensor_digest::{hex, sha256};
use tensor_vault::{BlobId, Vault};

const MAGIC: &[u8; 4] = b"TEER";
const VERSION: u16 = 2;
const CATALOG_MAGIC: &[u8; 4] = b"TCAT";
const CATALOG_VERSION: u16 = 1;
const CURRENT: &str = "CURRENT";
/// Hex digits in a full root id.
const ID_DIGITS: usize = 64;
/// Leading digits of a corrupt `CURRENT` that identify a root by themselves:
/// 64 bits, so another manifest sharing them by chance is negligible.
const IDENTIFYING_DIGITS: usize = 16;
/// Encoded length of a first root: header, parent flag, four ids and the
/// integrity trailer. A root with a parent carries one more id.
const FIRST_ROOT_LEN: usize = 8 + 1 + 32 * 4 + 32;
const MANIFEST_LENGTHS: [usize; 2] = [FIRST_ROOT_LEN, FIRST_ROOT_LEN + 32];
/// Append-only record of published root ids, written after the pointer rename.
pub const JOURNAL_FILE: &str = "JOURNAL";
/// Hex digits of the pointer check: the leading bytes of the SHA-256 of the
/// pointer's id and journal position.
const CHECK_DIGITS: usize = 8;
/// Lease marker file inside the epoch directory. Publication holds an
/// exclusive advisory lock on it; the OS releases the lock on process exit.
pub const LEASE_FILE: &str = "LEASE";
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A root manifest's content address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EpochId([u8; 32]);

impl EpochId {
    /// Raw digest.
    #[must_use]
    pub const fn bytes(self) -> [u8; 32] {
        self.0
    }

    /// Rebuild a root id from its raw digest.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Lowercase hexadecimal spelling of this root address.
    #[must_use]
    pub fn hex(self) -> String {
        hex(&self.0)
    }
}

impl fmt::Display for EpochId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex())
    }
}

/// An ordered, duplicate-free catalog of blob members.
///
/// The catalog is itself content-addressed: [`Self::encode`] ends with a
/// SHA-256 trailer, and [`Self::digest`] names the bytes in the vault. Member
/// order is the caller's declared order; a duplicate member is refused at
/// construction and at decode, so a catalog never has a partial meaning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    members: Vec<BlobId>,
}

impl Catalog {
    /// Build a catalog, rejecting duplicate members.
    ///
    /// # Errors
    ///
    /// Returns [`RootError::DuplicateMember`] if `members` repeats an address.
    pub fn new(members: Vec<BlobId>) -> Result<Self, RootError> {
        let mut seen = std::collections::BTreeSet::new();
        for member in &members {
            if !seen.insert(*member) {
                return Err(RootError::DuplicateMember(*member));
            }
        }
        Ok(Self { members })
    }

    /// Declared members in order.
    #[must_use]
    pub fn members(&self) -> &[BlobId] {
        &self.members
    }

    /// Number of members.
    #[must_use]
    pub fn len(&self) -> usize {
        self.members.len()
    }

    /// Whether the catalog is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    /// Canonical catalog bytes, including the integrity trailer.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = begin_envelope(*CATALOG_MAGIC, CATALOG_VERSION);
        put_count(&mut out, self.members.len());
        for member in &self.members {
            out.extend_from_slice(&member.bytes());
        }
        finish_envelope(out)
    }

    /// Decode and integrity-check catalog bytes.
    ///
    /// # Errors
    ///
    /// Returns [`RootError`] if `bytes` are truncated, malformed, or fail integrity verification.
    pub fn decode(bytes: &[u8]) -> Result<Self, RootError> {
        let body = decode_envelope(
            bytes,
            8 + 4 + 32,
            *CATALOG_MAGIC,
            CATALOG_VERSION,
            &CATALOG_ERRORS,
        )?;
        let mut cursor = 0_usize;
        let count_bytes = body
            .get(..4)
            .ok_or(RootError::Decode("truncated member count"))?;
        cursor += 4;
        let count =
            u32::from_le_bytes([count_bytes[0], count_bytes[1], count_bytes[2], count_bytes[3]])
                as usize;
        if count > body.len().saturating_sub(cursor) / 32 {
            return Err(RootError::Decode("member count exceeds bytes"));
        }
        let mut members = Vec::with_capacity(count);
        for _ in 0..count {
            members.push(blob(body, &mut cursor)?);
        }
        if cursor != body.len() {
            return Err(RootError::Decode("trailing catalog payload"));
        }
        Self::new(members)
    }

    /// Content address of [`Self::encode`].
    #[must_use]
    pub fn digest(&self) -> BlobId {
        BlobId::from_bytes(sha256(&self.encode()))
    }
}

/// An immutable epoch root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EpochRoot {
    parent: Option<EpochId>,
    vault_root: BlobId,
    segment_catalog: BlobId,
    pack_catalog: BlobId,
    receipts: BlobId,
}

impl EpochRoot {
    /// Build a root from catalog addresses. The publisher validates both
    /// catalogs and their members before anything becomes current.
    #[must_use]
    pub const fn new(
        parent: Option<EpochId>,
        vault_root: BlobId,
        segment_catalog: BlobId,
        pack_catalog: BlobId,
        receipts: BlobId,
    ) -> Self {
        Self {
            parent,
            vault_root,
            segment_catalog,
            pack_catalog,
            receipts,
        }
    }

    /// Parent root, when this is not the first epoch.
    #[must_use]
    pub const fn parent(&self) -> Option<EpochId> {
        self.parent
    }

    /// Vault root this epoch reads.
    #[must_use]
    pub const fn vault_root(&self) -> BlobId {
        self.vault_root
    }

    /// Content address of the segment catalog.
    #[must_use]
    pub const fn segment_catalog(&self) -> BlobId {
        self.segment_catalog
    }

    /// Content address of the pack catalog.
    #[must_use]
    pub const fn pack_catalog(&self) -> BlobId {
        self.pack_catalog
    }

    /// Receipt root.
    #[must_use]
    pub const fn receipts(&self) -> BlobId {
        self.receipts
    }

    /// Canonical manifest bytes.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        finish_envelope(self.payload())
    }

    /// Decode and integrity-check canonical manifest bytes.
    ///
    /// # Errors
    ///
    /// Returns [`RootError::Decode`] if `bytes` are truncated, malformed, or fail integrity verification.
    pub fn decode(bytes: &[u8]) -> Result<Self, RootError> {
        let body = decode_envelope(bytes, FIRST_ROOT_LEN, *MAGIC, VERSION, &ROOT_ERRORS)?;
        let mut cursor = 0_usize;
        let parent = match body.get(cursor).copied() {
            Some(0) => {
                cursor += 1;
                None
            }
            Some(1) => {
                cursor += 1;
                Some(EpochId(blob(body, &mut cursor)?.bytes()))
            }
            _ => return Err(RootError::Decode("bad parent flag")),
        };
        let vault_root = blob(body, &mut cursor)?;
        let segment_catalog = blob(body, &mut cursor)?;
        let pack_catalog = blob(body, &mut cursor)?;
        let receipts = blob(body, &mut cursor)?;
        if cursor != body.len() {
            return Err(RootError::Decode("trailing epoch payload"));
        }
        Ok(Self {
            parent,
            vault_root,
            segment_catalog,
            pack_catalog,
            receipts,
        })
    }

    /// Content address of [`Self::encode`].
    #[must_use]
    pub fn digest(&self) -> EpochId {
        EpochId(sha256(&self.encode()))
    }

    fn payload(&self) -> Vec<u8> {
        let mut out = begin_envelope(*MAGIC, VERSION);
        match self.parent {
            Some(parent) => {
                out.push(1);
                out.extend_from_slice(&parent.bytes());
            }
            None => out.push(0),
        }
        out.extend_from_slice(&self.vault_root.bytes());
        out.extend_from_slice(&self.segment_catalog.bytes());
        out.extend_from_slice(&self.pack_catalog.bytes());
        out.extend_from_slice(&self.receipts.bytes());
        out
    }
}

impl From<BlobId> for EpochId {
    fn from(id: BlobId) -> Self {
        Self(id.bytes())
    }
}

impl From<EpochId> for BlobId {
    fn from(id: EpochId) -> Self {
        Self::from_bytes(id.0)
    }
}

/// Why an epoch root could not be opened or published.
#[derive(Debug)]
pub enum RootError {
    /// Filesystem or vault failure.
    Io(io::Error),
    /// The manifest bytes are malformed.
    Decode(&'static str),
    /// A catalog member is not present in the vault.
    MissingMember(BlobId),
    /// A catalog repeats a member.
    DuplicateMember(BlobId),
    /// The caller's expected parent does not match the pointer, or, from
    /// [`EpochStore::repair`], `CURRENT` or the recovered root changed before
    /// the repair took the lease.
    Conflict,
    /// Another publisher holds the epoch lease.
    Busy,
}

impl fmt::Display for RootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "epoch io: {error}"),
            Self::Decode(reason) => write!(f, "epoch root is corrupt: {reason}"),
            Self::MissingMember(id) => write!(f, "epoch member {id} is missing"),
            Self::DuplicateMember(id) => write!(f, "epoch catalog repeats member {id}"),
            Self::Conflict => f.write_str("epoch parent mismatch or recovery state changed"),
            Self::Busy => f.write_str("another publisher holds the epoch lease"),
        }
    }
}

impl std::error::Error for RootError {}

impl RootError {
    /// Whether the error shows stored bytes missing or corrupt, as opposed to
    /// an I/O failure that says nothing about them.
    fn is_damage(&self) -> bool {
        match self {
            Self::Decode(_) | Self::MissingMember(_) | Self::DuplicateMember(_) => true,
            Self::Io(error) => error.kind() == io::ErrorKind::InvalidData,
            Self::Conflict | Self::Busy => false,
        }
    }
}

impl From<io::Error> for RootError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// The newest readable root and where it came from.
#[derive(Clone, Debug)]
pub struct Recovery {
    /// Root id that was chosen.
    pub id: EpochId,
    /// Decoded and verified root.
    pub root: EpochRoot,
    /// Whether `CURRENT` already names [`Self::id`].
    pub current: bool,
    /// Pointer value that was unreadable, named a damaged root, or was older
    /// than a journaled publication, when a fallback happened.
    pub superseded: Option<EpochId>,
}

/// A proof-oriented view of the root set recorded in `JOURNAL`.
///
/// The journal is not authoritative, so the audit reports what it can prove:
/// which roots still load, whether every parent is present, whether any parent
/// has more than one child (a forked history that lease-protected publication
/// cannot produce), and whether `CURRENT` is both journaled and the last
/// distinct journaled root. [`Audit::is_chain`] requires all of those.
#[derive(Clone, Debug, Default)]
pub struct Audit {
    /// Distinct roots in journal order.
    pub roots: Vec<EpochId>,
    /// Journal entries that no longer load.
    pub unreadable: Vec<EpochId>,
    /// Parents with more than one child.
    pub forks: Vec<(EpochId, Vec<EpochId>)>,
    /// Roots whose parent is not in the recorded set.
    pub dangling: Vec<EpochId>,
    /// Roots whose parent differs from their predecessor in first-seen order.
    pub discontinuities: Vec<EpochId>,
    /// Pointer value, when one exists.
    pub current: Option<EpochId>,
    /// Whether the journal holds `CURRENT`'s own publication line.
    pub current_journaled: bool,
    /// Roots journaled after `CURRENT`'s own line, in journal order: later
    /// publications the pointer does not reflect.
    pub later: Vec<EpochId>,
}

impl Audit {
    /// Whether the recorded roots form one unbroken chain ending at `CURRENT`.
    ///
    /// The proof requires that `CURRENT`'s own publication is journaled with
    /// nothing after it, and that it is the last distinct journaled root; a
    /// journal tail past the pointer is as much a divergence as a fork.
    #[must_use]
    pub fn is_chain(&self) -> bool {
        self.unreadable.is_empty()
            && self.forks.is_empty()
            && self.dangling.is_empty()
            && self.discontinuities.is_empty()
            && self.current_journaled
            && self.later.is_empty()
            && self.current.is_some()
            && self.roots.last() == self.current.as_ref()
    }
}

/// A single-root epoch publisher over a vault.
#[derive(Clone, Debug)]
pub struct EpochStore {
    directory: PathBuf,
    vault: Vault,
}

impl EpochStore {
    /// Open or create an epoch store.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if `directory` or its backing vault cannot be created.
    pub fn new(directory: impl AsRef<Path>) -> io::Result<Self> {
        let directory = directory.as_ref().to_path_buf();
        fs::create_dir_all(&directory)?;
        let vault = Vault::new(directory.join("vault"))?;
        Ok(Self { directory, vault })
    }

    /// Vault backing this store.
    #[must_use]
    pub fn vault(&self) -> &Vault {
        &self.vault
    }

    /// Current published root pointer, when one exists.
    ///
    /// # Errors
    ///
    /// Returns [`RootError`] if `CURRENT` cannot be read or contains invalid hex.
    pub fn current(&self) -> Result<Option<EpochId>, RootError> {
        self.pointer().map(|pointer| pointer.map(|(id, _)| id))
    }

    /// `CURRENT`'s root and the journal position it was published at.
    fn pointer(&self) -> Result<Option<(EpochId, u64)>, RootError> {
        match self.read_pointer() {
            ReadPointer::Missing => Ok(None),
            ReadPointer::Valid(id, position) => Ok(Some((id, position))),
            ReadPointer::Corrupt { error, .. } => Err(error),
            ReadPointer::IoError(error) => Err(error.into()),
        }
    }

    /// Store both catalogs and build a root that names them.
    ///
    /// # Errors
    ///
    /// Returns [`RootError::Io`] if writing either catalog to the vault fails.
    pub fn root(
        &self,
        parent: Option<EpochId>,
        vault_root: BlobId,
        segments: &Catalog,
        packs: &Catalog,
        receipts: BlobId,
    ) -> Result<EpochRoot, RootError> {
        let segment_catalog = self.vault.put(&segments.encode())?;
        let pack_catalog = self.vault.put(&packs.encode())?;
        Ok(EpochRoot::new(
            parent,
            vault_root,
            segment_catalog,
            pack_catalog,
            receipts,
        ))
    }

    /// Verify the root's catalogs and the content addresses of every member,
    /// including the vault and receipt roots.
    ///
    /// # Errors
    ///
    /// Returns [`RootError`] if any referenced blob or catalog member is missing or corrupt.
    pub fn verify(&self, root: &EpochRoot) -> Result<(), RootError> {
        self.member(root.vault_root)?;
        self.member(root.receipts)?;
        for catalog in [root.segment_catalog, root.pack_catalog] {
            let decoded = Catalog::decode(&self.read_blob(catalog)?)?;
            for member in decoded.members() {
                self.member(*member)?;
            }
        }
        Ok(())
    }

    /// Load and verify a committed root.
    ///
    /// # Errors
    ///
    /// Returns [`RootError`] if the manifest or any referenced catalog member is missing or corrupt.
    pub fn load(&self, id: EpochId) -> Result<EpochRoot, RootError> {
        let root = self.manifest(id)?;
        self.verify(&root)?;
        Ok(root)
    }

    fn manifest(&self, id: EpochId) -> Result<EpochRoot, RootError> {
        EpochRoot::decode(&self.read_blob(BlobId::from(id))?)
    }

    /// Write the manifest to the vault without advancing `CURRENT`.
    ///
    /// This is the crash window between staged bytes and publication: a
    /// process killed here leaves an unreferenced manifest and the prior
    /// pointer intact.
    ///
    /// # Errors
    ///
    /// Returns [`RootError`] if `root` fails verification or cannot be written to the vault.
    pub fn stage(&self, root: &EpochRoot) -> Result<EpochId, RootError> {
        self.verify(root)?;
        let bytes = root.encode();
        Ok(EpochId::from(self.vault.put(&bytes)?))
    }

    /// Make a staged manifest current when the parent still matches.
    ///
    /// Holds the exclusive lease across the parent check and the pointer
    /// rename, so concurrent publishers fail with [`RootError::Busy`] instead
    /// of racing. The pointer replacement is one atomic rename and is the
    /// publication decision; the journal entry is appended afterwards on a
    /// best-effort basis. A journal write failure therefore does not turn a
    /// published pointer into a reported failure: [`Self::audit`] reports the
    /// degraded journal through `current_journaled`.
    ///
    /// # Errors
    ///
    /// Returns [`RootError`] if the lease is busy, `id` cannot be verified,
    /// `expected` disagrees with `CURRENT`, or the pointer cannot be updated.
    pub fn publish(&self, id: EpochId, expected: Option<EpochId>) -> Result<(), RootError> {
        self.publish_against(id, expected, Self::current)
    }

    fn publish_against(
        &self,
        id: EpochId,
        expected: Option<EpochId>,
        head: impl FnOnce(&Self) -> Result<Option<EpochId>, RootError>,
    ) -> Result<(), RootError> {
        let _lease = Lease::acquire(&self.directory)?;
        let root = self.load(id)?;
        if root.parent != expected || head(self)? != expected {
            return Err(RootError::Conflict);
        }
        self.advance(id)
    }

    /// Point `CURRENT` at `id` together with the journal length, then journal
    /// it. The caller holds the lease, so no other line can land in between
    /// and every later line belongs to a later publication. A journal whose
    /// length cannot be read refuses the publication: the pointer could not be
    /// ordered against lines appended later.
    fn advance(&self, id: EpochId) -> Result<(), RootError> {
        let position = match fs::metadata(self.directory.join(JOURNAL_FILE)) {
            Ok(metadata) if metadata.is_file() => metadata.len(),
            Ok(_) => {
                return Err(RootError::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "JOURNAL is not a regular file",
                )));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error.into()),
        };
        self.write_pointer(id, position)?;
        let _ = self.append_journal(id);
        Ok(())
    }

    /// Stage and publish in one call.
    ///
    /// # Errors
    ///
    /// Returns [`RootError`] if staging or publishing `root` fails.
    pub fn commit(
        &self,
        root: &EpochRoot,
        expected: Option<EpochId>,
    ) -> Result<EpochId, RootError> {
        let id = self.stage(root)?;
        self.publish(id, expected)?;
        Ok(id)
    }

    /// Commit against [`Self::head`], not the raw pointer. The lease spans the
    /// lookup and publication. A successful commit advances directly to the
    /// child without first republishing its parent. A damaged parent does not
    /// refuse the commit: `root` names complete, verified blobs of its own.
    ///
    /// # Errors
    ///
    /// Returns [`RootError::Conflict`] on a parent mismatch, or the underlying
    /// error if staging, finding the head, or publication fails.
    pub fn commit_recovered(
        &self,
        root: &EpochRoot,
        expected: Option<EpochId>,
    ) -> Result<EpochId, RootError> {
        let id = self.stage(root)?;
        self.publish_against(id, expected, Self::head)?;
        Ok(id)
    }

    /// Id of the newest publication, whether or not its stored bytes still load.
    ///
    /// This is `CURRENT`, or a root journaled after it when a power loss undid
    /// the later rename. Unlike [`Self::recover`] it never steps back past a
    /// damaged root, so a caller that loads the head learns about the damage
    /// instead of silently continuing from an older epoch. [`Self::repair`] is
    /// the explicit way to go back.
    ///
    /// With an intact `CURRENT`, a later journal line that names no stored
    /// manifest is skipped: one damaged line must not hide the pointer.
    ///
    /// # Errors
    ///
    /// Returns [`RootError`] if `CURRENT` or `JOURNAL` cannot be read, or if
    /// `CURRENT` is corrupt and what remains of it does not settle which root
    /// is the newest intact one.
    pub fn head(&self) -> Result<Option<EpochId>, RootError> {
        match self.read_pointer() {
            ReadPointer::Missing => Ok(self.journal()?.last().map(|entry| entry.id)),
            ReadPointer::Valid(current, position) => {
                let tail = self.journal_from(position)?;
                for entry in from_position(&tail, position).iter().rev() {
                    // Publication stores the manifest before its journal line,
                    // so a line without one is itself damaged. An intact
                    // pointer outranks it.
                    if !matches!(self.manifest(entry.id), Err(RootError::MissingMember(_))) {
                        return Ok(Some(entry.id));
                    }
                }
                Ok(Some(current))
            }
            ReadPointer::Corrupt { bytes, .. } => {
                // Read before recovering, so a root journaled in between is
                // newer than this list rather than missing from its end.
                let journal = self.journal()?;
                let Some(found) = self.recover()? else {
                    return Ok(None);
                };
                let digits = leading_hex_digits(&bytes);
                let begins = |id: EpochId| id.hex().starts_with(&digits);
                let named = begins(found.id)
                    || digits.len() < IDENTIFYING_DIGITS
                        && journal.iter().any(|entry| begins(entry.id));
                let newest = journal.last().is_none_or(|entry| entry.id == found.id)
                    || journal.iter().all(|entry| entry.id != found.id);
                if named && newest {
                    Ok(Some(found.id))
                } else {
                    Err(RootError::Decode(
                        "corrupt pointer and a damaged root leave the newest epoch unknown",
                    ))
                }
            }
            ReadPointer::IoError(error) => Err(error.into()),
        }
    }

    /// Newest readable root, falling back through the journal.
    ///
    /// Returns `None` when nothing was ever published or the journal holds no
    /// readable root. When `CURRENT` is missing, corrupt, or names a damaged
    /// manifest, the newest journal entry that still loads is returned with
    /// `current: false`; `CURRENT` itself is not rewritten.
    ///
    /// A corrupt `CURRENT` keeps evidence in its leading hex digits. Sixteen
    /// or more identify the root they begin: the one intact root that matches
    /// is recovered even ahead of the journal, which can lag behind the newest
    /// publish. Fewer digits could match by chance, so they only guard the
    /// fallback: if they match an intact root the journal does not record,
    /// recovery fails rather than roll that root back.
    ///
    /// # Errors
    ///
    /// Returns [`RootError`] if `CURRENT`, `JOURNAL` or a candidate root cannot
    /// be read for a reason other than damage, if `CURRENT` is corrupt or names
    /// a damaged manifest and no fallback qualifies, or if a corrupt `CURRENT`
    /// could name more than one root.
    pub fn recover(&self) -> Result<Option<Recovery>, RootError> {
        self.recover_observed()
            .map(|found| found.map(|(recovery, _)| recovery))
    }

    fn recover_observed(&self) -> Result<Option<(Recovery, PointerSnapshot)>, RootError> {
        match self.read_pointer() {
            ReadPointer::Missing => Ok(self
                .recover_from_journal(&self.journal()?, None)?
                .map(|recovery| (recovery, PointerSnapshot::Missing))),
            ReadPointer::Valid(current, position) => {
                let tail = self.journal_from(position)?;
                let recovery =
                    match self.newest_readable(from_position(&tail, position), current)? {
                        Some(newest) => newest,
                        None => match self.load(current) {
                            Ok(root) => Recovery {
                                id: current,
                                root,
                                current: true,
                                superseded: None,
                            },
                            Err(error) if !error.is_damage() => return Err(error),
                            Err(error) => self
                                .recover_from_journal(&self.journal()?, Some(current))?
                                .ok_or(error)?,
                        },
                    };
                Ok(Some((recovery, PointerSnapshot::Valid(current, position))))
            }
            ReadPointer::Corrupt { bytes, error } => {
                let journal = self.journal()?;
                let ids: Vec<EpochId> = journal.iter().map(|entry| entry.id).collect();
                let fallback = self.recover_from_journal(&journal, None)?;
                let recovery = match self.root_named_by_corrupt_pointer(&bytes, &ids)? {
                    Some(named)
                        if ids.contains(&named.id)
                            && fallback.as_ref().is_some_and(|newest| newest.id != named.id) =>
                    {
                        // The named root was journaled before the newest line: the
                        // pointer may predate that publication or republish it,
                        // and its order is lost, so neither is chosen.
                        return Err(RootError::Decode(
                            "corrupt pointer names a root older than the journal's newest",
                        ));
                    }
                    Some(named) => named,
                    None => fallback.ok_or(error)?,
                };
                Ok(Some((recovery, PointerSnapshot::Corrupt(bytes))))
            }
            ReadPointer::IoError(error) => Err(error.into()),
        }
    }

    /// The root a corrupt `CURRENT` still names, or `None` to leave the choice
    /// to the journal fallback.
    fn root_named_by_corrupt_pointer(
        &self,
        bytes: &[u8],
        journal: &[EpochId],
    ) -> Result<Option<Recovery>, RootError> {
        let digits = leading_hex_digits(bytes);
        if digits.len() >= IDENTIFYING_DIGITS {
            self.root_identified_by(&digits)
        } else if digits.is_empty() {
            Ok(None)
        } else {
            self.refuse_unjournaled_match(&digits, journal)
                .map(|()| None)
        }
    }

    /// The single intact root whose id starts with `digits`.
    fn root_identified_by(&self, digits: &str) -> Result<Option<Recovery>, RootError> {
        let mut identified = None;
        for (id, root) in self.manifests_starting_with(digits)? {
            if unless_damaged(self.verify(&root))?.is_none() {
                continue;
            }
            if identified.is_some() {
                return Err(RootError::Decode("corrupt pointer matches several roots"));
            }
            identified = Some(Recovery {
                id,
                root,
                current: false,
                superseded: None,
            });
        }
        Ok(identified)
    }

    /// Fails when `digits` match an intact root the journal does not record.
    /// That root may be the publish the journal missed, which the journal
    /// fallback would roll back, and short digits cannot tell it apart from a
    /// staged root that was never published, so neither is chosen.
    fn refuse_unjournaled_match(&self, digits: &str, journal: &[EpochId]) -> Result<(), RootError> {
        if journal.is_empty() {
            // Without a journal there is no fallback that could roll a root back.
            return Ok(());
        }
        let journaled: std::collections::BTreeSet<EpochId> = journal.iter().copied().collect();
        for (id, root) in self.manifests_starting_with(digits)? {
            if !journaled.contains(&id) && unless_damaged(self.verify(&root))?.is_some() {
                return Err(RootError::Decode(
                    "corrupt pointer may name a root the journal lacks",
                ));
            }
        }
        Ok(())
    }

    /// Manifests in the vault whose id starts with `digits`, decoded but not
    /// verified. Only files of a manifest's length are read, so the scan never
    /// loads the member blobs that share the vault.
    fn manifests_starting_with(
        &self,
        digits: &str,
    ) -> Result<Vec<(EpochId, EpochRoot)>, RootError> {
        let mut manifests = Vec::new();
        for entry in fs::read_dir(self.vault.root())? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(Ok(bytes)) = name
                .to_str()
                .filter(|name| name.starts_with(digits))
                .map(parse_hex)
            else {
                continue;
            };
            let length = usize::try_from(entry.metadata()?.len());
            if !length.is_ok_and(|length| MANIFEST_LENGTHS.contains(&length)) {
                continue;
            }
            let id = EpochId(bytes);
            if let Some(root) = unless_damaged(self.manifest(id))? {
                manifests.push((id, root));
            }
        }
        Ok(manifests)
    }

    /// Newest journal entry other than `superseded` that still loads.
    fn recover_from_journal(
        &self,
        journal: &[JournalEntry],
        superseded: Option<EpochId>,
    ) -> Result<Option<Recovery>, RootError> {
        for entry in journal.iter().rev() {
            if Some(entry.id) == superseded {
                continue;
            }
            if let Some(root) = unless_damaged(self.load(entry.id))? {
                return Ok(Some(Recovery {
                    id: entry.id,
                    root,
                    current: false,
                    superseded,
                }));
            }
        }
        Ok(None)
    }

    /// The last of `entries` that still loads, in journal order.
    fn newest_readable(
        &self,
        entries: &[JournalEntry],
        current: EpochId,
    ) -> Result<Option<Recovery>, RootError> {
        for entry in entries.iter().rev() {
            if let Some(root) = unless_damaged(self.load(entry.id))? {
                return Ok(Some(Recovery {
                    id: entry.id,
                    root,
                    current: entry.id == current,
                    superseded: (entry.id != current).then_some(current),
                }));
            }
        }
        Ok(None)
    }

    /// Republish the root [`Self::recover`] chose when `CURRENT` is missing,
    /// corrupt, names a damaged manifest, or predates a journaled publication.
    ///
    /// The repair is guarded by the lease and by recovering again under it:
    /// when `CURRENT` or the recovered root changed since the first look, as
    /// when a concurrent publish renamed or journaled a root, it yields
    /// [`RootError::Conflict`].
    ///
    /// # Errors
    ///
    /// Returns [`RootError`] if [`Self::recover`] fails, the lease is busy, a
    /// concurrent publish changed `CURRENT` or the recovered root, or
    /// rewriting the pointer fails.
    pub fn repair(&self) -> Result<Option<Recovery>, RootError> {
        let Some((mut recovery, observed)) = self.recover_observed()? else {
            return Ok(None);
        };
        if recovery.current {
            return Ok(Some(recovery));
        }
        let _lease = Lease::acquire(&self.directory)?;
        let again = self.recover_observed()?.map(|(fresh, now)| (fresh.id, now));
        if again != Some((recovery.id, observed)) {
            return Err(RootError::Conflict);
        }
        self.advance(recovery.id)?;
        recovery.current = true;
        recovery.superseded = None;
        Ok(Some(recovery))
    }

    /// Audit the recorded root set: chain, forks, dangling parents, damage.
    ///
    /// # Errors
    ///
    /// Returns [`RootError`] if reading `CURRENT` fails.
    pub fn audit(&self) -> Result<Audit, RootError> {
        let pointer = self.pointer()?;
        let mut audit = Audit {
            current: pointer.map(|(id, _)| id),
            ..Audit::default()
        };
        // An unreadable journal proves no root; the audit reports that through
        // `current_journaled` instead of failing.
        let journal = self.journal().unwrap_or_default();
        if let Some((current, position)) = pointer {
            let from = from_position(&journal, position);
            let own = from.first().is_some_and(|own| own.id == current);
            audit.current_journaled = own;
            audit.later = from[usize::from(own)..].iter().map(|entry| entry.id).collect();
        }
        for entry in &journal {
            if !audit.roots.contains(&entry.id) {
                audit.roots.push(entry.id);
            }
        }
        let mut children: Vec<(EpochId, Vec<EpochId>)> = Vec::new();
        let mut previous = None;
        for id in &audit.roots {
            let expected = previous.replace(*id);
            let Ok(root) = self.load(*id) else {
                audit.unreadable.push(*id);
                continue;
            };
            if root.parent != expected {
                audit.discontinuities.push(*id);
            }
            let Some(parent) = root.parent else {
                continue;
            };
            if !audit.roots.contains(&parent) {
                audit.dangling.push(*id);
            }
            match children.iter_mut().find(|(known, _)| *known == parent) {
                Some((_, ids)) => ids.push(*id),
                None => children.push((parent, vec![*id])),
            }
        }
        audit.forks = children
            .into_iter()
            .filter(|(_, ids)| ids.len() > 1)
            .collect();
        Ok(audit)
    }

    fn member(&self, id: BlobId) -> Result<(), RootError> {
        self.read_blob(id).map(drop)
    }

    fn read_blob(&self, id: BlobId) -> Result<Vec<u8>, RootError> {
        match self.vault.get(id) {
            Ok(bytes) => Ok(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Err(RootError::MissingMember(id))
            }
            Err(error) => Err(error.into()),
        }
    }

    fn read_pointer(&self) -> ReadPointer {
        let path = self.directory.join(CURRENT);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return ReadPointer::Missing,
            Err(error) => return ReadPointer::IoError(error),
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return ReadPointer::Corrupt {
                bytes,
                error: RootError::Decode("pointer is not valid UTF-8"),
            };
        };
        match parse_pointer(text) {
            Ok((id, position)) => ReadPointer::Valid(id, position),
            Err(error) => ReadPointer::Corrupt { bytes, error },
        }
    }

    fn write_pointer(&self, id: EpochId, position: u64) -> Result<(), RootError> {
        // A concurrent put may have renamed a blob that we reused before
        // syncing its name. Sync the directory containing those names first.
        #[cfg(unix)]
        fs::File::open(self.vault.root())?.sync_all()?;
        let temporary = self.directory.join(format!(
            ".tmp-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        {
            let mut file = fs::File::create(&temporary)?;
            file.write_all(pointer_line(id, position).as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&temporary, self.directory.join(CURRENT))?;
        sync_directory(&self.directory);
        Ok(())
    }

    /// Submit one line to `write_all`, which may retry short writes. End an
    /// unterminated line first: a complete id remains readable and a partial
    /// id cannot hide this one.
    fn append_journal(&self, id: EpochId) -> Result<(), RootError> {
        let path = self.directory.join(JOURNAL_FILE);
        let mut options = fs::OpenOptions::new();
        options.create(true).append(true);
        let (mut file, readable) = match options.read(true).open(&path) {
            Ok(file) => (file, true),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                // An append-only publisher cannot inspect the last byte. A
                // spare blank line is ignored by journal(), a joined id is not.
                (options.read(false).open(&path)?, false)
            }
            Err(error) => return Err(error.into()),
        };
        let mut line = Vec::with_capacity(ID_DIGITS + 2);
        if file.metadata()?.len() > 0 {
            let mut last = [0_u8];
            if readable {
                file.seek(io::SeekFrom::End(-1))?;
                file.read_exact(&mut last)?;
            }
            if !readable || last != *b"\n" {
                line.push(b'\n');
            }
        }
        line.extend_from_slice(id.hex().as_bytes());
        line.push(b'\n');
        file.write_all(&line)?;
        file.sync_all()?;
        Ok(())
    }

    /// Entries in `JOURNAL`, oldest first, with the byte offset each line
    /// starts at. A missing journal is empty, and a line that does not parse,
    /// such as a torn append, is skipped.
    fn journal(&self) -> io::Result<Vec<JournalEntry>> {
        self.journal_from(0)
    }

    fn journal_from(&self, position: u64) -> io::Result<Vec<JournalEntry>> {
        let mut file = match fs::File::open(self.directory.join(JOURNAL_FILE)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        // Include one byte of context so a torn line's suffix cannot look
        // like a publication starting exactly at the pointer's position.
        let mut offset = position.saturating_sub(1);
        if offset != 0 {
            file.seek(io::SeekFrom::Start(offset))?;
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let mut entries = Vec::new();
        for line in bytes.split(|&byte| byte == b'\n') {
            let id = std::str::from_utf8(line)
                .ok()
                .and_then(|line| parse_hex(line.trim()).ok());
            if let Some(id) = id {
                entries.push(JournalEntry {
                    offset,
                    id: EpochId(id),
                });
            }
            offset += line.len() as u64 + 1;
        }
        Ok(entries)
    }
}

/// One readable `JOURNAL` line and the byte offset it starts at.
struct JournalEntry {
    offset: u64,
    id: EpochId,
}

/// Lines from a pointer's journal `position` on: its own line, when the
/// append succeeded, and every later publication.
fn from_position(journal: &[JournalEntry], position: u64) -> &[JournalEntry] {
    &journal[journal.partition_point(|entry| entry.offset < position)..]
}

/// `CURRENT`'s text: `<id> <position> <check>` and a newline. The position is
/// the journal length at publication. The check is the leading bytes of the
/// SHA-256 of `<id> <position>`, so a damaged id or position cannot pass for
/// another one. The id comes first so a damaged pointer still begins with its
/// evidence.
fn pointer_line(id: EpochId, position: u64) -> String {
    let body = format!("{} {position}", id.hex());
    let check = pointer_check(&body);
    format!("{body} {check}\n")
}

fn pointer_check(body: &str) -> String {
    hex(&sha256(body.as_bytes()))[..CHECK_DIGITS].to_owned()
}

/// The check, not the newline, proves the pointer whole, so a pointer that
/// lost only its newline still orders against the journal.
fn parse_pointer(text: &str) -> Result<(EpochId, u64), RootError> {
    let line = text.strip_suffix('\n').unwrap_or(text);
    let mut fields = line.split(' ');
    let (Some(id), Some(position), Some(check), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return Err(RootError::Decode("pointer is not `<id> <position> <check>`"));
    };
    let id = EpochId(parse_hex(id)?);
    if position.is_empty() || !position.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(RootError::Decode("pointer position is not a number"));
    }
    let position = position
        .parse()
        .map_err(|_| RootError::Decode("pointer position overflows"))?;
    let body = &line[..line.len() - check.len() - 1];
    if !check.eq_ignore_ascii_case(&pointer_check(&body.to_ascii_lowercase())) {
        return Err(RootError::Decode("pointer check does not match"));
    }
    Ok((id, position))
}

/// Hex digits at the start of a corrupt `CURRENT`, lowercased: what remains of
/// the published id when the pointer is cut short or its tail overwritten.
fn leading_hex_digits(bytes: &[u8]) -> String {
    bytes
        .trim_ascii_start()
        .iter()
        .take_while(|byte| byte.is_ascii_hexdigit())
        .take(ID_DIGITS)
        .map(|byte| char::from(byte.to_ascii_lowercase()))
        .collect()
}

/// `Ok(None)` when `result` failed because stored bytes are missing or
/// corrupt; any other error propagates, since it says nothing about them.
fn unless_damaged<T>(result: Result<T, RootError>) -> Result<Option<T>, RootError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is_damage() => Ok(None),
        Err(error) => Err(error),
    }
}

#[derive(PartialEq, Eq)]
enum PointerSnapshot {
    Missing,
    Valid(EpochId, u64),
    Corrupt(Vec<u8>),
}

enum ReadPointer {
    Missing,
    Valid(EpochId, u64),
    Corrupt { bytes: Vec<u8>, error: RootError },
    IoError(io::Error),
}

/// An exclusive publication lease: an OS advisory lock on `LEASE`.
///
/// The lock is released when this guard is dropped or the process exits, so a
/// crashed publisher never leaves a lease that must be stolen after a TTL.
struct Lease {
    file: fs::File,
}

impl Lease {
    fn acquire(directory: &Path) -> Result<Self, RootError> {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join(LEASE_FILE))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { file }),
            Err(fs::TryLockError::WouldBlock) => Err(RootError::Busy),
            Err(fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // Explicitly unlock the open file description before closing the fd so
        // a concurrent fork() in another thread cannot keep the flock alive in
        // a child process between fork() and execve().
        let _ = self.file.unlock();
    }
}

fn sync_directory(directory: &Path) {
    // Best-effort fsync: some filesystems refuse opening a directory for sync.
    if let Ok(handle) = fs::File::open(directory) {
        let _ = handle.sync_all();
    }
}

struct EnvelopeErrors {
    truncated: &'static str,
    wrong_magic: &'static str,
    bad_version: &'static str,
    bad_flags: &'static str,
    bad_integrity: &'static str,
}

const CATALOG_ERRORS: EnvelopeErrors = EnvelopeErrors {
    truncated: "truncated catalog",
    wrong_magic: "not a catalog",
    bad_version: "unsupported catalog version",
    bad_flags: "unsupported catalog flags",
    bad_integrity: "catalog integrity mismatch",
};

const ROOT_ERRORS: EnvelopeErrors = EnvelopeErrors {
    truncated: "truncated epoch root",
    wrong_magic: "not an epoch root",
    bad_version: "unsupported epoch version",
    bad_flags: "unsupported epoch flags",
    bad_integrity: "epoch integrity mismatch",
};

fn begin_envelope(magic: [u8; 4], version: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&magic);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out
}

fn finish_envelope(mut out: Vec<u8>) -> Vec<u8> {
    let integrity = sha256(&out);
    out.extend_from_slice(&integrity);
    out
}

fn decode_envelope<'a>(
    bytes: &'a [u8],
    min_len: usize,
    magic: [u8; 4],
    version: u16,
    errors: &EnvelopeErrors,
) -> Result<&'a [u8], RootError> {
    if bytes.len() < min_len {
        return Err(RootError::Decode(errors.truncated));
    }
    let Some(payload_len) = bytes.len().checked_sub(32) else {
        return Err(RootError::Decode(errors.truncated));
    };
    let (payload, trailer) = bytes.split_at(payload_len);
    let Some((header, body)) = payload.split_first_chunk::<8>() else {
        return Err(RootError::Decode(errors.truncated));
    };
    let &[m0, m1, m2, m3, v0, v1, f0, f1] = header;
    if [m0, m1, m2, m3] != magic {
        return Err(RootError::Decode(errors.wrong_magic));
    }
    if u16::from_le_bytes([v0, v1]) != version {
        return Err(RootError::Decode(errors.bad_version));
    }
    if u16::from_le_bytes([f0, f1]) != 0 {
        return Err(RootError::Decode(errors.bad_flags));
    }
    if sha256(payload) != trailer {
        return Err(RootError::Decode(errors.bad_integrity));
    }
    Ok(body)
}

fn put_count(out: &mut Vec<u8>, count: usize) {
    out.extend_from_slice(&u32::try_from(count).unwrap_or(u32::MAX).to_le_bytes());
}

fn blob(bytes: &[u8], cursor: &mut usize) -> Result<BlobId, RootError> {
    let end = cursor
        .checked_add(32)
        .ok_or(RootError::Decode("length overflow"))?;
    let slice = bytes
        .get(*cursor..end)
        .ok_or(RootError::Decode("truncated blob id"))?;
    let mut id = [0_u8; 32];
    id.copy_from_slice(slice);
    *cursor = end;
    Ok(BlobId::from_bytes(id))
}

fn parse_hex(text: &str) -> Result<[u8; 32], RootError> {
    if text.len() != ID_DIGITS || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(RootError::Decode("pointer is not 64 hex digits"));
    }
    let mut out = [0_u8; 32];
    for (index, slot) in out.iter_mut().enumerate() {
        let pair = &text[index * 2..index * 2 + 2];
        *slot = u8::from_str_radix(pair, 16).map_err(|_| RootError::Decode("bad hex"))?;
    }
    Ok(out)
}
