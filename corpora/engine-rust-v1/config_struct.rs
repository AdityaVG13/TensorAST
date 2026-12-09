use std::path::PathBuf;
#[derive(Clone, Debug, Default)]
pub struct Config { pub root: PathBuf, pub retries: usize }
impl Config {
    pub fn ready(&self) -> bool { self.retries > 0 && self.root.exists() }
}
