//! Sibling-sequence matching, with completion events kept separate from captures.
//!
//! Frozen probes: JSON `[1,2,3]`, `(array (number) @a (number) @b)`
//! finishes at the second selected child; a trailing `+` finishes on leaving
//! its last child. Repetition cannot jump an intervening anonymous comma,
//! whereas the `.` anchor ignores anonymous siblings. Captures are tree-ordered
//! within a match; declaration ids do not determine that order.

mod capture_prefix;
mod completion;
mod exposure;
mod live;
mod matcher;
mod model;
mod pool;
mod pull;
mod run;
mod stream;

pub use pull::QueryWalk;
