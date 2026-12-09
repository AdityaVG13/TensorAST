//! Owned query names with a const, owner-borrowed public view.
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct CaptureNames {
    view: Vec<&'static str>,
    _owners: Arc<Vec<Box<str>>>,
}

impl CaptureNames {
    pub(crate) fn new(names: Vec<Box<str>>) -> Self {
        let owners = Arc::new(names);
        let view = owners
            .iter()
            .map(|name| {
                let pointer: *const str = name.as_ref();
                // SAFETY: each immutable string stays at its boxed heap address.
                // Every clone retains the same owners; view drops before owners.
                // The erased lifetime is private: get ties both output lifetimes
                // to its borrow of this holder, never to static storage.
                #[allow(unsafe_code)]
                unsafe {
                    &*pointer
                }
            })
            .collect();
        Self {
            view,
            _owners: owners,
        }
    }

    pub(crate) const fn get(&self) -> &[&str] {
        self.view.as_slice()
    }
}

impl std::fmt::Debug for CaptureNames {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.get().fmt(formatter)
    }
}
