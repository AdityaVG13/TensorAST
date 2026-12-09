//! One shared copy per distinct identity string.
//!
//! Identity records store `Arc<str>` handles, so a repeated kind, scope or
//! slot costs one allocation for the whole index instead of one per record.
//! The interner is build-local; the handles keep their strings alive.

use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Interner {
    strings: HashMap<Box<str>, Arc<str>>,
}

impl Interner {
    pub(crate) fn intern(&mut self, text: &str) -> Arc<str> {
        if let Some(shared) = self.strings.get(text) {
            return Arc::clone(shared);
        }
        let shared: Arc<str> = Arc::from(text);
        self.strings.insert(text.into(), Arc::clone(&shared));
        shared
    }
}
