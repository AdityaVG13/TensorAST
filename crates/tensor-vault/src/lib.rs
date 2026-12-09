//! Immutable content-addressed byte chunks.
//!
//! A blob is named by the SHA-256 of its exact bytes. Writes use a private
//! temporary, `sync_all`, then an atomic rename; readers verify the digest
//! before returning bytes. A corrupt or replaced blob is never accepted. No
//! daemon, watcher or background thread is involved.

#![forbid(unsafe_code)]

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use tensor_digest::{hex, sha256};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A SHA-256 content address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlobId([u8; 32]);

impl BlobId {
    /// Raw digest bytes.
    #[must_use]
    pub const fn bytes(self) -> [u8; 32] {
        self.0
    }

    /// Lowercase hexadecimal spelling of this content address.
    #[must_use]
    pub fn hex(self) -> String {
        hex(&self.0)
    }

    /// Build from raw digest bytes after the caller has verified the digest.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

impl fmt::Display for BlobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex())
    }
}

/// A local immutable blob store.
#[derive(Clone, Debug)]
pub struct Vault {
    root: PathBuf,
}

impl Vault {
    /// Open or create a vault rooted at `directory`.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if `directory` cannot be created.
    pub fn new(directory: impl AsRef<Path>) -> io::Result<Self> {
        let root = directory.as_ref().to_path_buf();
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    /// Root directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Store exact bytes and return their content address.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if writing, syncing, or renaming the blob fails, or
    /// [`io::ErrorKind::AlreadyExists`] if a corrupt file occupies the address.
    pub fn put(&self, bytes: &[u8]) -> io::Result<BlobId> {
        let digest = sha256(bytes);
        let id = BlobId(digest);
        let path = self.path(id);
        if path.is_file() {
            let existing = fs::read(&path)?;
            if existing == bytes && sha256(&existing) == digest {
                return Ok(id);
            }
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "blob name exists with different bytes",
            ));
        }
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let temporary = self.root.join(format!(".tmp-{}-{serial}", std::process::id()));
        {
            use std::io::Write;
            let mut file = fs::File::create(&temporary)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        fs::rename(&temporary, &path)?;
        // Directory fsync is best-effort; the rename above is the commit point.
        if let Ok(handle) = fs::File::open(&self.root) {
            let _ = handle.sync_all();
        }
        Ok(id)
    }

    /// Read exact bytes and verify their content address.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the blob cannot be read or
    /// [`io::ErrorKind::InvalidData`] if its bytes do not match `id`.
    pub fn get(&self, id: BlobId) -> io::Result<Vec<u8>> {
        let bytes = fs::read(self.path(id))?;
        if sha256(&bytes) != id.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "blob bytes do not match their content address",
            ));
        }
        Ok(bytes)
    }

    /// Whether a blob name exists, without trusting its bytes.
    #[must_use]
    pub fn contains(&self, id: BlobId) -> bool {
        self.path(id).is_file()
    }

    fn path(&self, id: BlobId) -> PathBuf {
        self.root.join(id.hex())
    }
}
