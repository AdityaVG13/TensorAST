//! Settings shared by the workspace.
pub(crate) mod settings {
    pub(super) const DEFAULT: usize = 8;
    pub fn limit(requested: Option<usize>) -> usize { requested.unwrap_or(DEFAULT) }
}
pub use settings::limit;
