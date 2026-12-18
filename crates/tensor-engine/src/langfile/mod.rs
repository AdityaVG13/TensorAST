//! Validated versioned language files with byte-backed parser and lexer rows.
//! All integers are little-endian; checked reads need no alignment or native casts.
//! Parser exceptions are rank-indexed and packed integers use 1-4 bytes.
//! Version 8 adds grammar ABI and public kind-lookup identities. Version 12
//! derives public states from `parse_table` with pooled lookahead orders.
//! Versions 6 through 11 remain loadable and upgrade on `to_bytes()`;
//! incompatible versions are refused rather than reinterpreted. Structural
//! validation happens at load; parser row/action checks are cached on first use.

pub(crate) mod compact;
mod deferred;
pub(crate) use deferred::decode_plan;
pub(crate) mod lexer;
mod packed_table;
mod parse_table;
pub(crate) use parse_table::PackedTable;
mod queries;
pub use queries::QueryPacks;
mod states;
pub(crate) mod validate;
mod vocab;
pub(crate) mod wire;

use crate::language::Language;
use wire::Reader;
#[cfg(feature = "compiler")]
use wire::Writer;

const MAGIC: &[u8; 8] = b"TALANG\0\0";
/// Wire-format version written by the encoder; the loader accepts 6 through this.
pub const VERSION: u32 = 12;
const SECTIONS: usize = 7;
const HEADER: usize = 72 + SECTIONS * 16;
const ORDERED_LOOKAHEAD: u64 = 1;

/// Maximum aggregate UTF-8 bytes copied for a language's name, symbol names and
/// field names during language file loading. Repeated/overlapping pool spans count once
/// per materialized name. This is not a bound on the entire activated language.
pub const MAX_VOCABULARY_NAME_BYTES: usize = 16 * 1024 * 1024;

/// Maximum aggregate bytes charged to one language file load. The whole supplied language file
/// is charged first (bounding the borrowed-input copy and the retained packed
/// backing), then every wire-counted array charges `count * width` before
/// allocation, and expanded vocabulary names charge their materialized sum on
/// top of their own 16 MiB limit. Sections that are each locally valid still
/// refuse in aggregate, before any language is published, so a failed load
/// cannot touch prior owners and a clean retry starts fresh.
///
/// This is a cumulative wire-width accounting policy, not a heap/RSS
/// quota: native record layouts, container capacities and allocator overhead
/// are not measured by these charges. Nested scanner-primitive DFAs inherit
/// the same budget; their payload and counted arrays both charge it. Call-local
/// validation scratch and caller-reachable clones are outside this claim;
/// their lifetimes are controlled by the call and their owners, respectively.
pub const MAX_LANGFILE_MATERIALIZATION_BYTES: usize = 256 * 1024 * 1024;

/// A rejected language file. Offsets refer to the supplied byte slice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LangFileError {
    /// Byte offset at which validation failed (zero for cross-table invariants).
    pub offset: usize,
    /// Stable description of the violated wire or runtime invariant.
    pub reason: &'static str,
}

impl std::fmt::Display for LangFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "language file at byte {}: {}", self.offset, self.reason)
    }
}

impl std::error::Error for LangFileError {}

pub(crate) type Result<T> = std::result::Result<T, LangFileError>;

/// Typed canonical behavior feed over [`tensor_digest::Hasher`].
pub(crate) struct IdentityHasher(tensor_digest::Hasher);

impl IdentityHasher {
    pub(crate) fn new() -> Self {
        Self(tensor_digest::Hasher::new())
    }

    pub(crate) fn bytes(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    pub(crate) fn byte(&mut self, v: u8) {
        self.bytes(&[v]);
    }

    pub(crate) fn flag(&mut self, v: bool) {
        self.byte(u8::from(v));
    }

    pub(crate) fn u16le(&mut self, v: u16) {
        self.bytes(&v.to_le_bytes());
    }

    pub(crate) fn u32le(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }

    pub(crate) fn u64le(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }

    fn i32le(&mut self, v: i32) {
        self.bytes(&v.to_le_bytes());
    }

    pub(crate) fn usizele(&mut self, v: usize) {
        self.u64le(v as u64);
    }

    pub(crate) fn blob(&mut self, data: &[u8]) {
        self.usizele(data.len());
        self.bytes(data);
    }

    pub(crate) fn text(&mut self, s: &str) {
        self.blob(s.as_bytes());
    }

    pub(crate) fn finish(self) -> [u8; 32] {
        self.0.finish()
    }
}

fn feed_action(h: &mut IdentityHasher, action: crate::table::Action) {
    use crate::table::Action;
    match action {
        Action::Shift { state, extra } => {
            h.byte(0);
            h.u32le(state);
            h.flag(extra);
        }
        Action::Reduce {
            production,
            child_count,
        } => {
            h.byte(1);
            h.u32le(production);
            h.u16le(child_count);
        }
        Action::Deferred { decision } => {
            h.byte(2);
            h.u32le(decision);
        }
        Action::Accept => h.byte(3),
    }
}

/// Prepared-behavior identity: a stable std-only digest over every input that
/// can change runtime behavior, for cache/consumer binding. Display labels and
/// source provenance are bound as well, but they are never sufficient alone:
/// identical labels with different tables, lexer, scanner or deferred plans
/// hash differently. Derived lookup accelerators, allocator behavior and
/// validation scratch are excluded; they never change observable behavior.
pub(crate) fn prepared_identity(language: &Language) -> [u8; 32] {
    let mut h = IdentityHasher::new();
    h.blob(b"tensor-engine prepared identity v2");
    h.blob(&language.grammar_digest);
    h.text(&language.name);
    h.usizele(language.symbols.len());
    for s in &language.symbols {
        h.text(&s.name);
        h.flag(s.named);
        h.flag(s.visible);
        h.flag(s.supertype);
        h.byte(s.role.to_byte());
    }
    // Bind the fallback used by Language::id_for_kind as well as explicit IDs.
    // An omitted map and an explicit identity map hash the same way.
    for i in 0..language.symbols.len() {
        h.u16le(
            language
                .lookup_symbols
                .get(i)
                .copied()
                .unwrap_or_else(|| u16::try_from(i).unwrap_or(crate::language::ERROR)),
        );
    }
    h.usizele(language.fields.len());
    for f in &language.fields {
        h.text(f);
    }
    h.flag(language.has_subtype_table());
    h.usizele(language.supertypes.len());
    for &s in &language.supertypes {
        h.u16le(s);
    }
    h.usizele(language.subtypes.len());
    for subtypes in &language.subtypes {
        h.usizele(subtypes.len());
        for &s in subtypes {
            h.u16le(s);
        }
    }
    // Effective alias and visibility maps, as `Language::to_bytes` writes them:
    // an omitted map and its explicit expansion hash the same way.
    for i in 0..language.symbols.len() {
        let id = u16::try_from(i).unwrap_or(crate::language::ERROR);
        h.u16le(language.public_symbol(id));
        h.flag(language.grammar_is_visible(id));
    }
    h.usizele(language.productions.len());
    for p in &language.productions {
        h.u16le(p.lhs);
        h.i32le(p.dynamic_precedence);
        h.usizele(p.children.len());
        for c in &p.children {
            h.u32le(c.alias.map_or(u32::MAX, u32::from));
            h.u16le(c.field);
        }
        h.usizele(p.rhs.len());
        for &s in &p.rhs {
            h.u16le(s);
        }
    }
    states::feed_identity(&language.public_states, &mut h);
    parse_table::feed_identity(&language.table, &mut h);
    lexer::feed_identity(&language.lexer, &mut h);
    deferred::feed_identity(&language.deferred, &mut h);
    crate::scan::langfile::feed_identity(&language.scanner, &mut h);
    h.finish()
}

pub(crate) fn require(condition: bool, reason: &'static str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(LangFileError { offset: 0, reason })
    }
}

#[cfg(feature = "compiler")]
pub(crate) fn encode(language: &Language) -> Vec<u8> {
    let (vocab_section, has_order) = vocab::encode(language);
    let sections = [
        vocab_section,
        vocab::encode_productions(&language.productions),
        parse_table::encode(&language.table),
        lexer::encode(&language.lexer),
        deferred::encode(&language.deferred),
        crate::scan::langfile::encode(&language.scanner),
        queries::encode(&language.queries),
    ];
    let length = HEADER + sections.iter().map(Vec::len).sum::<usize>();
    let mut w = Writer::with_capacity(length);
    w.raw(MAGIC);
    w.u32(VERSION);
    w.u32(u32::try_from(SECTIONS).unwrap_or(u32::MAX));
    w.u64(length as u64);
    w.u64(if has_order { ORDERED_LOOKAHEAD } else { 0 });
    w.raw(&language.grammar_digest); // provenance, not a load-time integrity scan
    match language.metadata {
        Some([major, minor, patch]) => w.raw(&[1, major, minor, patch]),
        None => w.raw(&[0, 0, 0, 0]),
    }
    w.u32(language.grammar_abi.map_or(0, |abi| u32::from(abi.get())));
    let mut offset = HEADER;
    for section in &sections {
        w.u64(offset as u64);
        w.u64(section.len() as u64);
        offset += section.len();
    }
    for section in sections {
        w.raw(&section);
    }
    w.finish()
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Language> {
    decode_borrowed::<MAX_LANGFILE_MATERIALIZATION_BYTES>(bytes)
}

fn decode_borrowed<const LIMIT: usize>(bytes: &[u8]) -> Result<Language> {
    if bytes.len() > LIMIT {
        return Err(LangFileError {
            offset: 0,
            reason: wire::BUDGET_EXCEEDED,
        });
    }
    decode_with_limit::<LIMIT>(compact::Bytes::owned(bytes.to_vec()))
}

struct Header {
    version: u32,
    flags: u64,
    grammar_digest: [u8; 32],
    metadata: Option<[u8; 3]>,
    grammar_abi: Option<std::num::NonZeroU16>,
}

fn read_header(r: &mut Reader<'_>, length: usize) -> Result<Header> {
    require(r.take(8)? == MAGIC, "bad magic")?;
    let version = r.u32()?;
    require((6..=VERSION).contains(&version), "unsupported version")?;
    require(
        r.u32()? as usize == SECTIONS,
        "unsupported section directory",
    )?;
    require(
        r.usize()? == length,
        "language file length differs from header",
    )?;
    let flags = r.u64()?;
    require(
        flags & !ORDERED_LOOKAHEAD == 0 && (flags == 0 || version >= 10),
        "unsupported feature flags",
    )?;
    let mut grammar_digest = [0; 32];
    grammar_digest.copy_from_slice(r.take(32)?);
    let mut grammar_abi = None;
    let metadata = if version >= 7 {
        let present = r.u8()?;
        require(present <= 1, "invalid metadata flag")?;
        let components = [r.u8()?, r.u8()?, r.u8()?];
        let abi = r.u32()?;
        if version >= 8 {
            let abi = u16::try_from(abi).map_err(|_| r.error("grammar ABI exceeds u16"))?;
            grammar_abi = std::num::NonZeroU16::new(abi);
        } else {
            require(abi == 0, "unsupported metadata flags")?;
        }
        (present == 1).then_some(components)
    } else {
        None
    };
    Ok(Header {
        version,
        flags,
        grammar_digest,
        metadata,
        grammar_abi,
    })
}

/// Borrowed source declarations, without activating parser or query tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceInfo<'a> {
    /// Grammar-authored name, distinct from a host selection label.
    pub name: &'a str,
    /// Explicit source grammar ABI, or the current authoring ABI when absent.
    pub abi: Option<u16>,
    /// Grammar version, not its enclosing package version.
    pub metadata: Option<[u8; 3]>,
}

/// Inspect the header and grammar name without allocation or table activation.
/// This validates the inspected prefix, not the complete language artifact.
///
/// # Errors
/// A malformed or unsupported header, name range, or UTF-8 name.
pub fn source_info(bytes: &[u8]) -> Result<SourceInfo<'_>> {
    let mut r = Reader::with_budget(bytes, 0, None);
    let header = read_header(&mut r, bytes.len())?;
    let offset = r.usize()?;
    let length = r.usize()?;
    require(
        offset == if header.version == 6 { 176 } else { HEADER },
        "noncanonical vocabulary range",
    )?;
    let end = offset
        .checked_add(length)
        .ok_or_else(|| r.error("section overflow"))?;
    let section = bytes
        .get(offset..end)
        .ok_or_else(|| r.error("section outside language file"))?;
    let mut vocabulary = Reader::with_budget(section, offset, None);
    let name = vocabulary.bytes()?;
    require(
        name.len() <= MAX_VOCABULARY_NAME_BYTES,
        "grammar name budget exceeded",
    )?;
    let name = std::str::from_utf8(name).map_err(|_| vocabulary.error("invalid UTF-8 name"))?;
    Ok(SourceInfo {
        name,
        abi: header.grammar_abi.map(std::num::NonZeroU16::get),
        metadata: header.metadata,
    })
}
pub(crate) fn decode_storage(storage: compact::Bytes) -> Result<Language> {
    decode_with_limit::<MAX_LANGFILE_MATERIALIZATION_BYTES>(storage)
}

fn decode_with_limit<const LIMIT: usize>(storage: compact::Bytes) -> Result<Language> {
    let shared = storage.clone();
    let bytes = shared.as_slice();
    let budget = wire::Budget::new(LIMIT);
    // Charge the whole language file first: this bounds the borrowed-input copy above
    // and the retained packed backing below, before any section decodes.
    if !budget.charge(bytes.len()) {
        return Err(LangFileError {
            offset: 0,
            reason: wire::BUDGET_EXCEEDED,
        });
    }
    let mut r = Reader::with_budget(bytes, 0, Some(&budget));
    let Header {
        version,
        flags,
        grammar_digest,
        metadata,
        grammar_abi,
    } = read_header(&mut r, bytes.len())?;
    let mut sections = Vec::with_capacity(SECTIONS);
    let mut expected = if version == 6 { 176 } else { HEADER };
    for _ in 0..SECTIONS {
        let offset = r.usize()?;
        let length = r.usize()?;
        require(
            offset == expected && length % 8 == 0,
            "noncanonical section range",
        )?;
        let end = offset
            .checked_add(length)
            .ok_or_else(|| r.error("section overflow"))?;
        let data = bytes
            .get(offset..end)
            .ok_or_else(|| r.error("section outside language file"))?;
        sections.push(Reader::with_budget(data, offset, Some(&budget)));
        expected = end;
    }
    require(expected == bytes.len(), "unclaimed trailing bytes")?;
    let mut sections = sections.into_iter();
    let mut next = || {
        sections.next().ok_or(LangFileError {
            offset: 0,
            reason: "missing section",
        })
    };
    let mut language = vocab::decode(next()?, version, &storage, flags & ORDERED_LOOKAHEAD != 0)?;
    language.grammar_digest = grammar_digest;
    language.metadata = metadata;
    language.grammar_abi = grammar_abi;
    let (productions, arity) =
        vocab::decode_productions(next()?, language.symbols.len(), language.fields.len())?;
    language.productions = productions;
    let legacy_layout_fallback = !language.has_subtype_table();
    language.table = parse_table::decode_packed(
        next()?,
        storage.clone(),
        language.symbols.len(),
        &language.productions,
        version,
        legacy_layout_fallback,
    )?;
    require(
        language.public_states.is_empty()
            || language.public_states.origins.len() == language.table.state_count(),
        "execution/public state dimensions",
    )?;
    language.lexer = lexer::decode_packed_version(next()?, storage.clone(), version)?;
    // State records' lexical modes are bounded on read against this count.
    if let Some(packed) = language.table.packed_rows_mut() {
        packed.bind_lex_modes(language.lexer.modes.len());
    }
    let deferred_section = next()?;
    let scanner_section = next()?;
    let queries_section = next()?;
    language.queries = queries::decode(queries_section, &storage)?;
    language.scanner = crate::scan::langfile::decode(scanner_section, &storage)?;
    language.deferred = deferred::decode(deferred_section, &language, &arity, storage)?;
    if let Some(packed) = language.table.packed_rows_mut() {
        packed.bind_decisions(language.deferred.len());
    }
    if let Some(table) = language.table.packed_rows_arc() {
        language.public_states.bind_table(table);
    }
    validate::language(&language)?;
    Ok(language)
}

#[cfg(test)]
#[path = "../../tests/langfile/small_langfile_budget.rs"]
pub(crate) mod budget_tests;
