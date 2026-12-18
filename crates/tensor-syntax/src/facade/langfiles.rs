//! Compiler-free builtin language files. Gzip is a smaller encoding of the same
//! TALANG payload: by default the build script inflates shipped files so a
//! builtin load borrows 8-byte-aligned embedded bytes (no inflate, no copy) and
//! validates, never compiles `grammar.json`. With feature `embed-compressed`,
//! the build script embeds `.tlang.gz` bytes directly and each language inflates
//! lazily once on first activation; caller-supplied gzip language files always
//! inflate here. Only languages selected by `lang-<name>` features or
//! `TENSORAST_EMBED_LANGUAGES` are embedded; the build script resolves each
//! from `TENSORAST_LANG_DIR` or the machine store.
use super::roster::LanguageSpec;
use super::tags::{self, TagsConfiguration};
use super::{Language, LanguageActivationError, Query};
use crate::gzip::{Member, is_gzip};
use std::sync::{Arc, OnceLock};
use tensor_engine::{LangFileError, Language as EngineLanguage};

include!(concat!(env!("OUT_DIR"), "/builtin_languages.rs"));

type Decoded = Result<Arc<EngineLanguage>, LangFileError>;

static LANGS: [OnceLock<Decoded>; BUILTIN_COUNT] = [const { OnceLock::new() }; BUILTIN_COUNT];

type PackSlot = OnceLock<Option<Result<Query, LanguageActivationError>>>;
type PackTable = OnceLock<Vec<(Box<str>, PackSlot)>>;
static PACKS: [PackTable; BUILTIN_COUNT] = [const { OnceLock::new() }; BUILTIN_COUNT];

type PreparedTags = Option<Result<TagsConfiguration, tags::Error>>;
static TAG_CONFIGS: [OnceLock<PreparedTags>; BUILTIN_COUNT] =
    [const { OnceLock::new() }; BUILTIN_COUNT];

fn builtin_index(name: &str) -> Option<usize> {
    BUILTIN_LANGUAGES
        .binary_search_by(|(n, _)| (*n).cmp(name))
        .ok()
}

/// The shipped language file bytes of roster language `name`.
pub(super) fn builtin_bytes(name: &str) -> Option<&'static [u8]> {
    builtin_index(name).map(|index| BUILTIN_LANGUAGES[index].1)
}

pub(super) fn builtin_digest(name: &str) -> Option<[u8; 32]> {
    builtin_index(name).map(|index| BUILTIN_DIGESTS[index])
}

/// The process-lifetime decode slot of builtin entry `index`.
fn entry(index: usize) -> &'static Decoded {
    LANGS[index].get_or_init(|| decode_static(BUILTIN_LANGUAGES[index].1).map(Arc::new))
}

/// The process-lifetime decode of roster language `name` and its digest, when
/// `bytes` is that language's shipped file itself (same address and length).
/// `None` for any other slice, which the caller validates as supplied bytes.
pub(super) fn shared_builtin(name: &str, bytes: &[u8]) -> Option<(Decoded, [u8; 32])> {
    let index = builtin_index(name)?;
    if !std::ptr::eq(BUILTIN_LANGUAGES[index].1, bytes) {
        return None;
    }
    let engine = entry(index).as_ref().map(Arc::clone).map_err(Clone::clone);
    Some((engine, BUILTIN_DIGESTS[index]))
}

/// A roster language's embedded file. A row whose feature is off refuses with
/// the feature to enable and the run-time alternative.
pub(super) fn builtin(name: &'static str) -> Result<Arc<EngineLanguage>, LanguageActivationError> {
    builtin_ref(name).cloned()
}

pub(super) fn builtin_ref(
    name: &'static str,
) -> Result<&'static Arc<EngineLanguage>, LanguageActivationError> {
    let index = builtin_index(name).ok_or(LanguageActivationError::not_embedded(name))?;
    entry(index)
        .as_ref()
        .map_err(|error| LanguageActivationError::from(error.clone()))
}

/// Whether `engine` is the embedded file of roster language `name`.
pub(super) fn is_builtin(engine: &Arc<EngineLanguage>, name: &str) -> bool {
    // A canonical owner cannot escape before its slot is published. Do not
    // activate an embedded namesake merely to reject an independent owner.
    builtin_index(name)
        .and_then(|index| LANGS[index].get())
        .and_then(|entry| entry.as_ref().ok())
        .is_some_and(|builtin| Arc::ptr_eq(builtin, engine))
}

/// Licence text per embedded language, sorted by name.
pub(crate) fn notices() -> &'static [(&'static str, &'static str)] {
    NOTICES
}

/// Borrowed process-lifetime language file of roster language `name`.
///
/// A roster handle answers every metadata query from this file, so no
/// activation step precedes it — the reference runtime has none either.
/// `None` when no builtin ships under `name` or its bytes are refused.
pub(super) fn builtin_static(name: &str) -> Option<&'static Arc<EngineLanguage>> {
    entry(builtin_index(name)?).as_ref().ok()
}

/// The `tags` query pack of roster language `name`'s shipped language file,
/// activated once.
pub(super) fn builtin_tags(name: &'static str) -> Option<&'static Query> {
    builtin_pack(name, "tags").and_then(Result::ok)
}

/// Prepared query pack `pack_name` of roster language `name`'s shipped file,
/// activated once per pack and shared across calls.
pub(super) fn builtin_pack(
    name: &'static str,
    pack_name: &str,
) -> Option<Result<&'static Query, LanguageActivationError>> {
    builtin_pack_by_index(builtin_index(name)?, pack_name)
}

fn builtin_pack_by_index(
    index: usize,
    pack_name: &str,
) -> Option<Result<&'static Query, LanguageActivationError>> {
    let engine = match entry(index) {
        Ok(engine) => engine,
        Err(error) => return Some(Err(error.clone().into())),
    };
    let table = PACKS[index].get_or_init(|| {
        engine
            .queries
            .names()
            .map(|pack| (Box::<str>::from(pack), OnceLock::new()))
            .collect()
    });
    let (_, slot) = table.iter().find(|(pack, _)| &**pack == pack_name)?;
    slot.get_or_init(|| {
        engine
            .query_pack(pack_name)
            .map(|pack| pack.map(Query::from_engine).map_err(LanguageActivationError::from))
    })
    .as_ref()
    .map(|pack| pack.as_ref().map_err(|&error| error))
}

pub(super) fn builtin_tags_configuration(
    spec: &'static LanguageSpec,
) -> Option<Result<&'static TagsConfiguration, tags::Error>> {
    let index = builtin_index(spec.name)?;
    TAG_CONFIGS[index]
        .get_or_init(|| {
            let query = builtin_pack_by_index(index, "tags")?.ok()?.clone();
            let locals = builtin_pack_by_index(index, "locals")
                .and_then(Result::ok)
                .cloned();
            Some(TagsConfiguration::from_queries(
                Language::build(spec),
                query,
                locals,
            ))
        })
        .as_ref()
        .map(|config| config.as_ref().map_err(Clone::clone))
}

/// Plain embedded bytes are borrowed for the language's lifetime, never copied.
pub(super) fn decode_static(bytes: &'static [u8]) -> Result<EngineLanguage, LangFileError> {
    if is_gzip(bytes) {
        EngineLanguage::from_owned_bytes(inflate(bytes)?)
    } else {
        EngineLanguage::from_static_bytes(bytes)
    }
}

/// The TALANG payload of a supplied file (inflated when gzip), shared so the
/// caller can hash it on demand without another copy.
pub(super) fn decode_shared(bytes: &[u8]) -> Result<(EngineLanguage, Arc<Vec<u8>>), LangFileError> {
    let payload = Arc::new(payload(bytes)?);
    Ok((
        EngineLanguage::from_shared_bytes(Arc::clone(&payload))?,
        payload,
    ))
}

fn payload(bytes: &[u8]) -> Result<Vec<u8>, LangFileError> {
    if is_gzip(bytes) {
        inflate(bytes)
    } else {
        check_size(bytes.len())?;
        Ok(bytes.to_vec())
    }
}

fn check_size(size: usize) -> Result<(), LangFileError> {
    if size > tensor_engine::langfile::MAX_LANGFILE_MATERIALIZATION_BYTES {
        return Err(LangFileError {
            offset: 0,
            reason: "aggregate language file materialization budget exceeded",
        });
    }
    Ok(())
}

fn inflate(bytes: &[u8]) -> Result<Vec<u8>, LangFileError> {
    let malformed = || LangFileError {
        offset: 0,
        reason: "malformed gzip language file",
    };
    let member = Member::parse(bytes).ok_or_else(malformed)?;
    check_size(member.size)?;
    member.inflate().ok_or_else(malformed)
}

#[cfg(all(test, feature = "lang-json"))]
#[path = "../../tests/support/store_owner.rs"]
mod store_owner_tests;

#[cfg(all(test, feature = "lang-rust"))]
mod tests {
    use super::{builtin, builtin_bytes, builtin_digest, builtin_static, shared_builtin};
    use crate::gzip::{inflate_gzip, is_gzip};
    use std::sync::Arc;

    #[test]
    fn embedded_builtin_encoding_matches_embed_compressed_feature() {
        let Some(bytes) = builtin_bytes("rust") else {
            panic!("lang-rust must embed rust bytes");
        };
        let Some(digest) = builtin_digest("rust") else {
            panic!("lang-rust must precompute rust digest");
        };
        if cfg!(feature = "embed-compressed") {
            assert!(
                is_gzip(bytes),
                "embed-compressed must embed gzip bytes instead of raw TALANG"
            );
            let Some(inflated) = inflate_gzip(bytes) else {
                panic!("embedded gzip payload must inflate cleanly");
            };
            assert!(inflated.starts_with(b"TALANG\0\0"));
            assert_eq!(
                tensor_engine::sha256::sha256(&inflated),
                digest,
                "builtin_digest must hash the inflated TALANG payload"
            );
        } else {
            assert!(!is_gzip(bytes));
            assert!(bytes.starts_with(b"TALANG\0\0"));
            assert_eq!(tensor_engine::sha256::sha256(bytes), digest);
        }
        assert!(builtin("rust").is_ok());
    }

    #[test]
    fn builtin_bundle_entries_reuse_the_shared_builtin_decode() {
        let (Some(bytes), Some(builtin)) = (builtin_bytes("rust"), builtin_static("rust")) else {
            panic!("lang-rust must embed and activate rust");
        };
        let Some((Ok(shared), digest)) = shared_builtin("rust", bytes) else {
            panic!("the shipped slice itself must reuse the shared decode");
        };
        assert!(Arc::ptr_eq(&shared, builtin));
        assert_eq!(Some(digest), builtin_digest("rust"));
        let copy = bytes.to_vec();
        assert!(
            shared_builtin("rust", &copy).is_none(),
            "equal bytes at another address are supplied data and validate on their own"
        );
        assert!(shared_builtin("rust", &bytes[..bytes.len() - 8]).is_none());
        let Ok(Some(language)) = super::super::LanguageBundle::builtins().named("rust") else {
            panic!("the builtin bundle must select rust");
        };
        assert!(language
            .engine()
            .is_some_and(|engine| std::ptr::eq(engine, Arc::as_ptr(builtin))));
    }
}
