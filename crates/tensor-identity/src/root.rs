//! Content-addressed immutable roots for identity snapshots.
//!
//! A snapshot is written to a unique temporary file, synced, then renamed to
//! its digest name. Readers only ever open a completed root and verify the
//! digest before decoding. A failed write leaves the temporary file invisible
//! and every previously committed root untouched; corrupt bytes fail closed.

use crate::Index;
use crate::sha256;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A committed snapshot's digest and path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRoot {
    digest: [u8; 32],
    path: PathBuf,
}

impl SavedRoot {
    /// Digest naming the root.
    #[must_use]
    pub const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// File that stores the snapshot.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Why a root could not be opened.
#[derive(Debug)]
pub enum RootError {
    /// Filesystem failure.
    Io(io::Error),
    /// The bytes on disk do not match the requested digest.
    DigestMismatch,
    /// The bytes are not a valid identity snapshot.
    Corrupt(crate::DecodeError),
}

impl fmt::Display for RootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "root io: {error}"),
            Self::DigestMismatch => f.write_str("root digest does not match its bytes"),
            Self::Corrupt(error) => write!(f, "root is corrupt: {error}"),
        }
    }
}

impl std::error::Error for RootError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Corrupt(error) => Some(error),
            Self::DigestMismatch => None,
        }
    }
}

impl From<io::Error> for RootError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<crate::DecodeError> for RootError {
    fn from(error: crate::DecodeError) -> Self {
        Self::Corrupt(error)
    }
}

impl Index {
    /// Canonical bytes for this snapshot. Equal indexes encode identically.
    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        self.encode()
    }

    /// Digest of the canonical bytes.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        sha256(&self.encode())
    }

    /// Write the canonical snapshot through the shared immutable byte vault.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if creating or writing to the backing vault fails.
    pub fn save(&self, directory: impl AsRef<Path>) -> io::Result<SavedRoot> {
        let vault = tensor_vault::Vault::new(directory)?;
        let id = vault.put(&self.encode())?;
        Ok(SavedRoot {
            digest: id.bytes(),
            path: vault.root().join(id.hex()),
        })
    }

    /// Open and verify a committed root. The digest is checked before decode.
    ///
    /// # Errors
    ///
    /// Returns [`RootError`] if reading fails, the digest mismatches, or snapshot bytes are corrupt.
    pub fn open(directory: impl AsRef<Path>, digest: [u8; 32]) -> Result<Self, RootError> {
        let path = directory
            .as_ref()
            .join(tensor_vault::BlobId::from_bytes(digest).hex());
        let bytes = fs::read(path)?;
        if sha256(&bytes) != digest {
            return Err(RootError::DigestMismatch);
        }
        Ok(Self::decode(&bytes)?)
    }
}
