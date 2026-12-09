//! Strange Loop: the engine's own source as a Kernel Region. The Quine Seal is
//! verified on open, every self-ingested fact raises the Tarski level, and a
//! self-modification commit requires a non-zero external signature.

use crate::sha256::sha256;

/// The engine source as a Kernel Region.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelRegion {
    /// Digest of the ingested source.
    pub digest: [u8; 32],
    /// Seal the source must still match to open.
    pub quine_seal: [u8; 32],
    /// Tarski level: how many self-ingested facts were folded in.
    pub tarski_level: u8,
}

/// Ingest engine source as a Kernel Region, sealing its exact bytes.
#[must_use]
pub fn ingest(source: &str) -> KernelRegion {
    let digest = sha256(source.as_bytes());
    KernelRegion {
        digest,
        quine_seal: digest,
        tarski_level: 0,
    }
}

impl KernelRegion {
    /// Whether `source` still matches the Quine Seal.
    #[must_use]
    pub fn verify(&self, source: &str) -> bool {
        self.quine_seal == sha256(source.as_bytes())
    }

    /// Fold one self-ingested fact into the region.
    pub fn self_ingest(&mut self) {
        self.tarski_level = self.tarski_level.saturating_add(1);
    }

    /// Whether a self-modification commit may proceed: the source must still
    /// match the seal and the signature must be non-zero (external authority).
    #[must_use]
    pub fn commit(&self, source: &str, signature: &[u8; 32]) -> bool {
        self.verify(source) && *signature != [0u8; 32]
    }
}
