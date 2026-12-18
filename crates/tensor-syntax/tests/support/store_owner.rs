//! Store bundle-name collisions must not activate the embedded namesake.
use super::{LANGS, builtin_bytes, builtin_index};
use crate::{Language, LanguageBundle};
#[cfg(not(feature = "lang-rust"))]
use crate::{LanguageBundleError, LanguageLoadError};
use std::sync::Arc;
use tensor_engine::Language as EngineLanguage;

#[test]
fn store_query_preserves_cold_builtin_slot_and_distinct_owner()
-> Result<(), Box<dyn std::error::Error>> {
    let index = builtin_index("json").ok_or("lang-json embeds JSON")?;
    let bytes = builtin_bytes("json").ok_or("embedded JSON bytes")?;
    // Match the non-mmap store loader's owner, roster spec and lazy digest
    // while avoiding a filesystem fixture just to exercise query_pack.
    let bytes = Arc::new(if crate::gzip::is_gzip(bytes) {
        crate::gzip::inflate_gzip(bytes).ok_or("valid JSON gzip fixture")?
    } else {
        bytes.to_vec()
    });
    let engine = EngineLanguage::from_shared_bytes(Arc::clone(&bytes))?;
    let installed =
        Language::from_engine(Arc::new(engine), Language::JSON.static_spec(), None, None)
            .with_lazy_digest(bytes);
    assert!(LANGS[index].get().is_none(), "installed owner must start with a cold builtin");
    let pack = installed.query_pack("highlights").ok_or("installed highlights pack")??;
    assert!(pack.pattern_count() > 0);
    assert!(LANGS[index].get().is_none(), "store query must not activate its builtin namesake");

    let builtin = Language::JSON.activate()?;
    let bundled = LanguageBundle::builtins()
        .named("json")?
        .ok_or("bundled JSON")?;
    assert_eq!(builtin, bundled);
    assert_ne!(installed, builtin);
    assert_eq!(installed.abi_version(), builtin.abi_version());
    assert_eq!(installed.artifact_digest(), builtin.artifact_digest());
    let source = "[1, true]";
    assert_eq!(
        installed.try_parse(source)?.root_node().to_sexp(),
        builtin.try_parse(source)?.root_node().to_sexp()
    );

    #[cfg(not(feature = "lang-rust"))]
    {
        assert!(Language::RUST.activate().is_err_and(|error| error.not_embedded == Some("rust")));
        assert!(matches!(
            LanguageBundle::builtins().named("rust"),
            Err(LanguageBundleError::Load { error: LanguageLoadError::NotEmbedded("rust"), .. })
        ));
    }

    Ok(())
}
