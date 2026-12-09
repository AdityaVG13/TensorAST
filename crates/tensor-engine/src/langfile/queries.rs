//! Prepared query packs carried by a language file (`highlights`, `tags`,
//! `locals`, `injections`, ...): each is a query file ([`crate::query::Query::to_bytes`])
//! compiled from the grammar's `queries/<name>.scm` when the language file is
//! built. Activation ([`crate::language::Language::query_pack`]) decodes one on
//! demand with [`crate::query::Query::from_bytes`]: no query text is compiled
//! and no regex compiler runs at runtime.
//!
//! Loading a language file only records each pack's name and byte range (the
//! bytes stay borrowed from the language file); a malformed pack refuses when
//! it is activated, never silently. Packs do not feed the prepared identity:
//! they never change how source parses.
use super::compact::Bytes;
#[cfg(feature = "compiler")]
use super::wire::Writer;
use super::{wire::Reader, Result};

/// Named prepared query files, sorted by name, names unique.
#[derive(Clone, Debug, Default)]
pub struct QueryPacks {
    packs: Vec<Pack>,
}

#[derive(Clone, Debug)]
struct Pack {
    name: Box<str>,
    storage: Bytes,
    start: usize,
    len: usize,
}

impl Pack {
    fn bytes(&self) -> &[u8] {
        &self.storage.as_slice()[self.start..self.start + self.len]
    }
}

impl PartialEq for QueryPacks {
    fn eq(&self, other: &Self) -> bool {
        self.packs.len() == other.packs.len()
            && self
                .packs
                .iter()
                .zip(&other.packs)
                .all(|(a, b)| a.name == b.name && a.bytes() == b.bytes())
    }
}

impl Eq for QueryPacks {}

impl QueryPacks {
    /// Pack names in sorted order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.packs.iter().map(|pack| &*pack.name)
    }

    /// The prepared query file of pack `name`.
    #[must_use]
    pub fn bytes(&self, name: &str) -> Option<&[u8]> {
        self.packs
            .binary_search_by(|pack| (*pack.name).cmp(name))
            .ok()
            .map(|index| self.packs[index].bytes())
    }

    /// Add or replace pack `name`.
    #[cfg(feature = "compiler")]
    pub(crate) fn insert(&mut self, name: &str, bytes: Vec<u8>) {
        let len = bytes.len();
        let pack = Pack {
            name: name.into(),
            storage: Bytes::owned(bytes),
            start: 0,
            len,
        };
        match self.packs.binary_search_by(|p| (*p.name).cmp(name)) {
            Ok(index) => self.packs[index] = pack,
            Err(index) => self.packs.insert(index, pack),
        }
    }
}

#[cfg(feature = "compiler")]
pub(super) fn encode(packs: &QueryPacks) -> Vec<u8> {
    let mut w = Writer::new();
    w.count(packs.packs.len());
    for pack in &packs.packs {
        w.bytes(pack.name.as_bytes());
        w.bytes(pack.bytes());
    }
    w.finish()
}

/// Record each pack's range in `storage` (the whole language file `r` reads).
pub(super) fn decode(mut r: Reader<'_>, storage: &Bytes) -> Result<QueryPacks> {
    let count = r.count(16)?;
    let mut packs: Vec<Pack> = Vec::new();
    packs
        .try_reserve_exact(count)
        .map_err(|_| r.error("table allocation failed"))?;
    for _ in 0..count {
        let name =
            std::str::from_utf8(r.bytes()?).map_err(|_| r.error("query pack name is not UTF-8"))?;
        r.check(
            !name.is_empty() && packs.last().is_none_or(|last| *last.name < *name),
            "query pack names are not sorted and unique",
        )?;
        let len = r.count(1)?;
        let start = r.offset();
        r.take(len)?;
        r.align()?;
        packs.push(Pack {
            name: name.into(),
            storage: storage.clone(),
            start,
            len,
        });
    }
    r.finish()?;
    Ok(QueryPacks { packs })
}
