//! Minimal canonical receipts.
//!
//! A receipt binds a causal frontier, a rule-pack set, a grade/channel, a
//! result digest and an explicit residue. Verification is deliberately small:
//! it checks the integrity digest, frontier, minimum grade and residue. It
//! never re-runs the lens or invents a missing fact.
//!
//! [`IdentityReceipt`] binds one identity epoch: every live orbit's deciding
//! event with its grade and channel, the retired ledger and the ambiguity
//! count, checked against the snapshot it describes.
#![forbid(unsafe_code)]

use std::fmt;
use tensor_digest::sha256;
use tensor_identity::wire::{Cursor, count, put_str, put_u8, put_u16, put_u32};
use tensor_identity::{Channel, Grade};

mod identity;
mod calibration;
mod constants;

pub use identity::{IdentityReceipt, Mediation};
pub use calibration::{Calibration, GradeCalibration};
pub use constants::{Amendment, Constant, ConstantsLedger};

const MAGIC: &[u8; 4] = b"TRCP";
const VERSION: u16 = 1;

const RECEIPT_ERRORS: EnvelopeErrors = EnvelopeErrors {
    truncated: "truncated receipt",
    wrong_magic: "not a receipt",
    bad_version: "unsupported receipt version",
    bad_flags: "unsupported receipt flags",
    bad_integrity: "receipt integrity mismatch",
};

pub(crate) struct EnvelopeErrors {
    pub(crate) truncated: &'static str,
    pub(crate) wrong_magic: &'static str,
    pub(crate) bad_version: &'static str,
    pub(crate) bad_flags: &'static str,
    pub(crate) bad_integrity: &'static str,
}

pub(crate) fn begin_envelope(magic: [u8; 4], version: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&magic);
    put_u16(&mut out, version);
    put_u16(&mut out, 0);
    out
}

pub(crate) fn finish_envelope(mut out: Vec<u8>) -> Vec<u8> {
    let integrity = sha256(&out);
    out.extend_from_slice(&integrity);
    out
}

pub(crate) fn decode_envelope<'a>(
    bytes: &'a [u8],
    min_len: usize,
    magic: [u8; 4],
    version: u16,
    errors: &EnvelopeErrors,
) -> Result<&'a [u8], &'static str> {
    if bytes.len() < min_len {
        return Err(errors.truncated);
    }
    let Some(payload_len) = bytes.len().checked_sub(32) else {
        return Err(errors.truncated);
    };
    let (payload, trailer) = bytes.split_at(payload_len);
    let Some((header, body)) = payload.split_first_chunk::<8>() else {
        return Err(errors.truncated);
    };
    let &[m0, m1, m2, m3, v0, v1, f0, f1] = header;
    if [m0, m1, m2, m3] != magic {
        return Err(errors.wrong_magic);
    }
    if u16::from_le_bytes([v0, v1]) != version {
        return Err(errors.bad_version);
    }
    if u16::from_le_bytes([f0, f1]) != 0 {
        return Err(errors.bad_flags);
    }
    if sha256(payload) != trailer {
        return Err(errors.bad_integrity);
    }
    Ok(body)
}

/// One independently checkable receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    frontier: [u8; 32],
    rules: Vec<[u8; 32]>,
    grade: Grade,
    channel: Channel,
    result: [u8; 32],
    residue: Box<str>,
}

impl Receipt {
    /// Build a receipt. `residue` names what the result did not cover.
    #[must_use]
    pub fn new(
        frontier: [u8; 32],
        rules: Vec<[u8; 32]>,
        grade: Grade,
        channel: Channel,
        result: [u8; 32],
        residue: &str,
    ) -> Self {
        Self {
            frontier,
            rules,
            grade,
            channel,
            result,
            residue: residue.into(),
        }
    }

    /// Causal frontier.
    #[must_use]
    pub const fn frontier(&self) -> [u8; 32] {
        self.frontier
    }

    /// Rule-pack digests.
    #[must_use]
    pub fn rules(&self) -> &[[u8; 32]] {
        &self.rules
    }

    /// Evidence grade.
    #[must_use]
    pub const fn grade(&self) -> Grade {
        self.grade
    }

    /// Provenance channel.
    #[must_use]
    pub const fn channel(&self) -> Channel {
        self.channel
    }

    /// Result digest.
    #[must_use]
    pub const fn result(&self) -> [u8; 32] {
        self.result
    }

    /// Explicit residue.
    #[must_use]
    pub fn residue(&self) -> &str {
        &self.residue
    }

    /// Canonical bytes with an integrity suffix.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out =
            Vec::with_capacity(8 + 32 + 4 + self.rules.len() * 32 + 2 + 32 + 4 + self.residue.len() + 32);
        out.extend_from_slice(MAGIC);
        put_u16(&mut out, VERSION);
        put_u16(&mut out, 0);
        out.extend_from_slice(&self.frontier);
        put_u32(&mut out, count(self.rules.len()));
        for rule in &self.rules {
            out.extend_from_slice(rule);
        }
        put_u8(&mut out, self.grade.to_byte());
        put_u8(&mut out, self.channel.to_byte());
        out.extend_from_slice(&self.result);
        put_str(&mut out, &self.residue);
        finish_envelope(out)
    }

    /// Decode canonical bytes, including the integrity suffix.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError`] if `bytes` are truncated, malformed, or fail integrity verification.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        Self::decode_inner(bytes).map_err(DecodeError)
    }

    fn decode_inner(bytes: &[u8]) -> Result<Self, &'static str> {
        let body = decode_envelope(
            bytes,
            4 + 2 + 2 + 32 + 4 + 1 + 1 + 32 + 4 + 32,
            *MAGIC,
            VERSION,
            &RECEIPT_ERRORS,
        )?;
        let mut r = Cursor::new(body, "truncated receipt");
        let frontier = r.array::<32>()?;
        let rule_count = r.count(32)?;
        let mut rules = Vec::with_capacity(rule_count);
        for _ in 0..rule_count {
            rules.push(r.array::<32>()?);
        }
        let grade = Grade::from_byte(r.u8()?).ok_or("unknown receipt grade")?;
        let channel = Channel::from_byte(r.u8()?).ok_or("unknown receipt channel")?;
        let result = r.array::<32>()?;
        let residue = r.string()?;
        if r.remaining() != 0 {
            return Err("trailing receipt payload");
        }
        Ok(Self {
            frontier,
            rules,
            grade,
            channel,
            result,
            residue,
        })
    }
}

/// A fixed verification policy.
#[derive(Clone, Copy, Debug)]
pub struct Verifier {
    frontier: [u8; 32],
    minimum: Grade,
    require_residue: bool,
}

impl Verifier {
    /// Build a verifier for one frontier and minimum grade.
    #[must_use]
    pub fn new(frontier: [u8; 32], minimum: Grade, require_residue: bool) -> Self {
        Self {
            frontier,
            minimum,
            require_residue,
        }
    }

    /// Verify a receipt against the fixed policy.
    ///
    /// # Errors
    ///
    /// Returns [`VerifyError`] if the frontier disagrees, the grade is below
    /// `minimum`, or required residue is missing.
    pub fn verify(&self, receipt: &Receipt) -> Result<(), VerifyError> {
        if receipt.frontier != self.frontier {
            return Err(VerifyError::FrontierMismatch);
        }
        if receipt.grade < self.minimum {
            return Err(VerifyError::GradeTooLow);
        }
        if self.require_residue && receipt.residue.trim().is_empty() {
            return Err(VerifyError::MissingResidue);
        }
        Ok(())
    }
}

/// Receipt decode refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeError(&'static str);

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for DecodeError {}

/// Verification refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyError {
    /// The receipt belongs to another causal frontier.
    FrontierMismatch,
    /// Evidence is below the policy grade.
    GradeTooLow,
    /// The policy requires explicit residue.
    MissingResidue,
    /// The identity receipt does not match the snapshot it describes.
    Identity(&'static str),
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrontierMismatch => f.write_str("receipt frontier mismatch"),
            Self::GradeTooLow => f.write_str("receipt grade is below policy"),
            Self::MissingResidue => f.write_str("receipt residue is missing"),
            Self::Identity(reason) => write!(f, "identity receipt mismatch: {reason}"),
        }
    }
}
impl std::error::Error for VerifyError {}
