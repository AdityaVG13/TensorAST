//! Content digest state for loaded and embedded language artifacts.
use std::sync::{Arc, OnceLock};

type LazyDigest = (Arc<Vec<u8>>, OnceLock<[u8; 32]>);

#[derive(Clone)]
pub(crate) enum ArtifactDigest {
    Absent,
    Known([u8; 32]),
    LazyShared(Arc<LazyDigest>),
    #[cfg(feature = "mmap")]
    LazyStatic(&'static [u8], Arc<OnceLock<[u8; 32]>>),
}
