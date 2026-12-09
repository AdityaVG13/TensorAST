//! Per-epoch identity receipts.
//!
//! A receipt names the mediation path of every live orbit in one epoch: the
//! event that decided it, the grade and the channel of the evidence behind it,
//! plus the retired ledger and the ambiguity count. It binds the file, epoch,
//! source digest and language digest. Verification recomputes nothing: it
//! checks the receipt against the snapshot it claims to describe, so a consumer
//! can reject a receipt that does not match the identity it was given.

use crate::{DecodeError, EnvelopeErrors, VerifyError, begin_envelope, decode_envelope, finish_envelope};
use tensor_identity::wire::{Cursor, count, put_str, put_u8, put_u32, put_u128};
use tensor_identity::{Channel, Event, Grade, Index, OrbitId};

const MAGIC: &[u8; 4] = b"TIDR";
const VERSION: u16 = 1;

const IDENTITY_ERRORS: EnvelopeErrors = EnvelopeErrors {
    truncated: "truncated identity receipt",
    wrong_magic: "not an identity receipt",
    bad_version: "unsupported identity receipt version",
    bad_flags: "unsupported identity receipt flags",
    bad_integrity: "identity receipt integrity mismatch",
};

/// One orbit's mediation in a specific epoch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mediation {
    id: OrbitId,
    event: Event,
    grade: Grade,
    channel: Channel,
}

impl Mediation {
    /// Record one orbit's deciding event and the evidence behind it.
    #[must_use]
    pub const fn new(id: OrbitId, event: Event, grade: Grade, channel: Channel) -> Self {
        Self {
            id,
            event,
            grade,
            channel,
        }
    }

    /// Identity this mediation decides.
    #[must_use]
    pub const fn id(&self) -> OrbitId {
        self.id
    }

    /// Event recorded for this epoch.
    #[must_use]
    pub const fn event(&self) -> Event {
        self.event
    }

    /// Evidence grade of the decision.
    #[must_use]
    pub const fn grade(&self) -> Grade {
        self.grade
    }

    /// Provenance channel of the decision.
    #[must_use]
    pub const fn channel(&self) -> Channel {
        self.channel
    }
}

/// The mediation path of one identity epoch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityReceipt {
    file: Box<str>,
    epoch: u32,
    source: [u8; 32],
    language: [u8; 32],
    orbits: Vec<Mediation>,
    retired: Vec<OrbitId>,
    ambiguities: u32,
}

impl IdentityReceipt {
    /// Build a receipt from raw parts. Prefer [`Self::of`], which reads a
    /// committed index.
    #[must_use]
    pub fn new(
        file: &str,
        epoch: u32,
        source: [u8; 32],
        language: [u8; 32],
        orbits: Vec<Mediation>,
        retired: Vec<OrbitId>,
        ambiguities: u32,
    ) -> Self {
        Self {
            file: file.into(),
            epoch,
            source,
            language,
            orbits,
            retired,
            ambiguities,
        }
    }

    /// Read the mediation path of a committed index.
    ///
    /// A live orbit without a worldline cannot be receipted and is left out;
    /// [`Self::verify`] then rejects the receipt instead of hiding the gap.
    #[must_use]
    pub fn of(index: &Index) -> Self {
        let orbits = index
            .orbits()
            .iter()
            .filter_map(|orbit| {
                let line = index
                    .worldlines()
                    .iter()
                    .find(|line| line.id() == orbit.id())?;
                let event = *line.events().last()?;
                Some(Mediation::new(
                    orbit.id(),
                    event,
                    orbit.evidence().grade(),
                    orbit.evidence().channel(),
                ))
            })
            .collect();
        Self {
            file: index.file().into(),
            epoch: index.epoch(),
            source: index.source_digest(),
            language: index.language_digest(),
            orbits,
            retired: index.retired().to_vec(),
            ambiguities: u32::try_from(index.ambiguities().len()).unwrap_or(u32::MAX),
        }
    }

    /// File this epoch describes.
    #[must_use]
    pub fn file(&self) -> &str {
        &self.file
    }

    /// Epoch number.
    #[must_use]
    pub const fn epoch(&self) -> u32 {
        self.epoch
    }

    /// Source digest of the epoch.
    #[must_use]
    pub const fn source(&self) -> [u8; 32] {
        self.source
    }

    /// Language artifact digest of the epoch.
    #[must_use]
    pub const fn language(&self) -> [u8; 32] {
        self.language
    }

    /// Mediations in index order.
    #[must_use]
    pub fn orbits(&self) -> &[Mediation] {
        &self.orbits
    }

    /// Retired identities carried by the epoch.
    #[must_use]
    pub fn retired(&self) -> &[OrbitId] {
        &self.retired
    }

    /// Number of ambiguities reported by the epoch.
    #[must_use]
    pub const fn ambiguities(&self) -> u32 {
        self.ambiguities
    }

    /// Canonical bytes with an integrity suffix.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = begin_envelope(*MAGIC, VERSION);
        put_str(&mut out, &self.file);
        put_u32(&mut out, self.epoch);
        out.extend_from_slice(&self.source);
        out.extend_from_slice(&self.language);
        put_u32(&mut out, count(self.orbits.len()));
        for mediation in &self.orbits {
            put_u128(&mut out, mediation.id.bits());
            put_u8(&mut out, mediation.event.to_byte());
            put_u8(&mut out, mediation.grade.to_byte());
            put_u8(&mut out, mediation.channel.to_byte());
        }
        put_u32(&mut out, count(self.retired.len()));
        for id in &self.retired {
            put_u128(&mut out, id.bits());
        }
        put_u32(&mut out, self.ambiguities);
        finish_envelope(out)
    }

    /// Decode canonical bytes, including the integrity suffix.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError`] for a bad magic, version, integrity trailer,
    /// truncated field or unknown event/grade/channel code.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        Self::decode_inner(bytes).map_err(DecodeError)
    }

    fn decode_inner(bytes: &[u8]) -> Result<Self, &'static str> {
        const FIXED: usize = 8 + 4 + 4 + 32 + 32 + 4 + 4 + 4 + 32;
        let body = decode_envelope(bytes, FIXED, *MAGIC, VERSION, &IDENTITY_ERRORS)?;
        let mut r = Cursor::new(body, "truncated identity receipt");
        let file = r.string()?;
        let epoch = r.u32()?;
        let source = r.array::<32>()?;
        let language = r.array::<32>()?;
        let mediation_count = r.count(19)?;
        let mut orbits = Vec::with_capacity(mediation_count);
        for _ in 0..mediation_count {
            let id = r.orbit_id()?;
            let event = Event::from_byte(r.u8()?).ok_or("unknown mediation event")?;
            let grade = Grade::from_byte(r.u8()?).ok_or("unknown mediation grade")?;
            let channel = Channel::from_byte(r.u8()?).ok_or("unknown mediation channel")?;
            orbits.push(Mediation::new(id, event, grade, channel));
        }
        let retired_count = r.count(16)?;
        let mut retired = Vec::with_capacity(retired_count);
        for _ in 0..retired_count {
            retired.push(r.orbit_id()?);
        }
        let ambiguities = r.u32()?;
        if r.remaining() != 0 {
            return Err("trailing identity receipt payload");
        }
        Ok(Self {
            file,
            epoch,
            source,
            language,
            orbits,
            retired,
            ambiguities,
        })
    }

    /// Content address of [`Self::encode`].
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        crate::sha256(&self.encode())
    }

    /// Verify this receipt against the index it claims to describe.
    ///
    /// # Errors
    ///
    /// Returns [`VerifyError::Identity`] naming the first field that does not
    /// match: file, epoch, source, language, retired ledger, ambiguity count,
    /// orbit count, missing/duplicate orbit, event or evidence.
    pub fn verify(&self, index: &Index) -> Result<(), VerifyError> {
        if self.file.as_ref() != index.file() {
            return Err(VerifyError::Identity("file"));
        }
        if self.epoch != index.epoch() {
            return Err(VerifyError::Identity("epoch"));
        }
        if self.source != index.source_digest() {
            return Err(VerifyError::Identity("source"));
        }
        if self.language != index.language_digest() {
            return Err(VerifyError::Identity("language"));
        }
        if self.retired != index.retired() {
            return Err(VerifyError::Identity("retired ledger"));
        }
        if usize::try_from(self.ambiguities).unwrap_or(usize::MAX) != index.ambiguities().len() {
            return Err(VerifyError::Identity("ambiguity count"));
        }
        if self.orbits.len() != index.orbits().len() {
            return Err(VerifyError::Identity("orbit count"));
        }
        for orbit in index.orbits() {
            let mut entries = self
                .orbits
                .iter()
                .filter(|mediation| mediation.id == orbit.id());
            let Some(entry) = entries.next() else {
                return Err(VerifyError::Identity("missing orbit"));
            };
            if entries.next().is_some() {
                return Err(VerifyError::Identity("duplicate orbit"));
            }
            let Some(line) = index
                .worldlines()
                .iter()
                .find(|line| line.id() == orbit.id())
            else {
                return Err(VerifyError::Identity("missing worldline"));
            };
            if line.events().last() != Some(&entry.event) {
                return Err(VerifyError::Identity("event"));
            }
            if entry.grade != orbit.evidence().grade()
                || entry.channel != orbit.evidence().channel()
            {
                return Err(VerifyError::Identity("evidence"));
            }
        }
        Ok(())
    }
}
