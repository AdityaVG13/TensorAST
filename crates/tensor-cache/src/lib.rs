//! Causal cache for structural lens views.
//!
//! An entry records the files its view read. A lookup recomputes the dependency
//! fingerprint from the current workspace; the entry is a hit only when that
//! fingerprint equals the receipt frontier the view was built with. An
//! unrelated file change therefore keeps the view valid, while a dependency
//! change is a guaranteed miss. The cache is an ordinary in-memory call-scoped
//! structure: no watcher, timer or background invalidation task exists.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Instant;
use tensor_index::Workspace;
use tensor_digest::sha256;
use tensor_lens::{Lens, LensError, View};
use tensor_identity::{Channel, Grade};
use tensor_receipt::Receipt;

/// Request key: lens, target name and node budget.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    /// Requested lens.
    pub lens: Lens,
    /// Target name.
    pub name: Box<str>,
    /// Maximum node budget.
    pub budget: usize,
}

/// The dependency boundary one cached view read: paths and content digests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Boundary {
    entries: Vec<(Box<str>, [u8; 32])>,
    frontier: [u8; 32],
}

impl Boundary {
    /// File paths and digests read by the view.
    #[must_use]
    pub fn entries(&self) -> &[(Box<str>, [u8; 32])] {
        &self.entries
    }

    /// Receipt frontier of the view.
    #[must_use]
    pub const fn frontier(&self) -> [u8; 32] {
        self.frontier
    }

    /// Whether every boundary file still matches the observed horizon.
    #[must_use]
    pub fn within(&self, horizon: &Horizon) -> bool {
        self.entries
            .iter()
            .all(|(path, digest)| horizon.get(path.as_ref()) == Some(digest))
    }
}

/// Observed file-digest horizon of one workspace.
pub type Horizon = BTreeMap<Box<str>, [u8; 32]>;

/// One cached view plus the files it read.
#[derive(Clone, Debug)]
struct Entry {
    view: View,
    dependencies: Vec<Box<str>>,
    /// Reuse count; the promotion score.
    hits: u64,
}

/// A receipted negative result: no definition had this name at that horizon.
#[derive(Clone, Debug)]
struct Negative {
    receipt: Receipt,
}

/// Hit/miss accounting for one call-scoped cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Views whose dependency frontier still matches.
    pub hits: u64,
    /// Views materialized and inserted.
    pub misses: u64,
}

/// Causal cache. The caller owns its lifetime.
#[derive(Clone, Debug, Default)]
pub struct Cache {
    entries: BTreeMap<(Lens, usize), BTreeMap<Box<str>, Entry>>,
    entry_count: usize,
    /// Receipted missing-name results keyed like views.
    negatives: BTreeMap<(Lens, usize), BTreeMap<Box<str>, Negative>>,
    /// Inverted tile index: file -> tiles that read it.
    dependents: BTreeMap<Box<str>, BTreeSet<Key>>,
    stats: Stats,
    /// Optional tile-count ceiling; excess tiles are evicted by promotion score.
    capacity: Option<usize>,
    /// Recorded request latencies in microseconds (bounded ring).
    latencies: VecDeque<u64>,
}

impl Cache {
    /// Empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Empty cache retaining at most `capacity` tiles.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity: Some(capacity),
            ..Self::default()
        }
    }

    /// Materialize or reuse one view.
    ///
    /// A hit requires the entry's dependency files to carry the same digests as
    /// when the view was built. Any other file in the workspace may change
    /// without invalidating it.
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if `name` has no definition or exceeds `budget`.
    pub fn get_or_materialize(
        &mut self,
        workspace: &Workspace,
        lens: Lens,
        name: &str,
        budget: usize,
    ) -> Result<View, LensError> {
        let start = Instant::now();
        let outcome = self.resolve(workspace, lens, name, budget);
        let micros = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.record_latency(micros);
        outcome
    }

    fn resolve(
        &mut self,
        workspace: &Workspace,
        lens: Lens,
        name: &str,
        budget: usize,
    ) -> Result<View, LensError> {
        if !self.negatives.is_empty()
            && let Some(bucket) = self.negatives.get_mut(&(lens, budget))
            && let Some(negative) = bucket.get(name)
        {
            if negative.receipt.frontier() == workspace.fingerprint() {
                self.stats.hits = self.stats.hits.saturating_add(1);
                return Err(LensError::MissingName);
            }
            bucket.remove(name);
            if bucket.is_empty() {
                self.negatives.remove(&(lens, budget));
            }
        }
        if let Some(view) = self.try_positive_hit(workspace, lens, name, budget) {
            return Ok(view);
        }
        let key = Key {
            lens,
            name: name.into(),
            budget,
        };
        self.remove(&key);
        let view = match lens.materialize(workspace, name, budget) {
            Ok(view) => view,
            Err(LensError::MissingName) => {
                self.stats.misses = self.stats.misses.saturating_add(1);
                self.negatives.entry((lens, budget)).or_default().insert(
                    key.name,
                    Negative {
                        receipt: Receipt::new(
                            workspace.fingerprint(),
                            Vec::new(),
                            Grade::E2,
                            Channel::Derived,
                            sha256(name.as_bytes()),
                            "no definition with this name",
                        ),
                    },
                );
                return Err(LensError::MissingName);
            }
            Err(error) => return Err(error),
        };
        self.stats.misses = self.stats.misses.saturating_add(1);
        self.insert_view(key, view.clone());
        Ok(view)
    }

    fn try_positive_hit(
        &mut self,
        workspace: &Workspace,
        lens: Lens,
        name: &str,
        budget: usize,
    ) -> Option<View> {
        let entry = self.entries.get_mut(&(lens, budget))?.get_mut(name)?;
        let frontier = workspace.fingerprint_of(entry.dependencies.iter().map(AsRef::as_ref));
        if frontier != entry.view.receipt.frontier() {
            return None;
        }
        // A file the view never read can still add a definition with this
        // name, so recorded dependencies alone are not a closed dependency set.
        let definitions_match = workspace
            .files()
            .flat_map(|(path, file)| {
                file.index()
                    .orbits()
                    .iter()
                    .filter(move |orbit| orbit.name() == name)
                    .map(move |_| path)
            })
            .eq(entry.view.nodes.iter().map(|node| node.path.as_ref()));
        if !definitions_match {
            return None;
        }
        entry.hits = entry.hits.saturating_add(1);
        self.stats.hits = self.stats.hits.saturating_add(1);
        Some(entry.view.clone())
    }

    fn insert_view(&mut self, key: Key, view: View) {
        let dependencies: Vec<Box<str>> =
            view.dependencies().into_iter().map(Box::from).collect();
        for path in &dependencies {
            self.dependents
                .entry(path.clone())
                .or_default()
                .insert(key.clone());
        }
        let prev = self
            .entries
            .entry((key.lens, key.budget))
            .or_default()
            .insert(
                key.name,
                Entry {
                    view,
                    dependencies,
                    hits: 0,
                },
            );
        if prev.is_none() {
            self.entry_count += 1;
        }
        self.evict();
    }

    fn remove(&mut self, key: &Key) {
        let removed = if let Some(bucket) = self.entries.get_mut(&(key.lens, key.budget)) {
            let entry = bucket.remove(key.name.as_ref());
            if bucket.is_empty() {
                self.entries.remove(&(key.lens, key.budget));
            }
            entry
        } else {
            None
        };
        let Some(entry) = removed else {
            return;
        };
        self.entry_count -= 1;
        for path in entry.dependencies {
            if let Some(keys) = self.dependents.get_mut(&path) {
                keys.remove(key);
                if keys.is_empty() {
                    self.dependents.remove(&path);
                }
            }
        }
    }

    /// Explicitly promote one cached tile; returns whether it exists.
    pub fn promote(&mut self, key: &Key) -> bool {
        self.entries
            .get_mut(&(key.lens, key.budget))
            .and_then(|bucket| bucket.get_mut(key.name.as_ref()))
            .is_some_and(|entry| {
                entry.hits = entry.hits.saturating_add(1);
                true
            })
    }

    /// Promotion score of one tile: its reuse count.
    #[must_use]
    pub fn promotion_score(&self, key: &Key) -> u64 {
        self.entries
            .get(&(key.lens, key.budget))
            .and_then(|bucket| bucket.get(key.name.as_ref()))
            .map_or(0, |entry| entry.hits)
    }

    fn evict(&mut self) {
        let Some(capacity) = self.capacity else {
            return;
        };
        while self.entry_count > capacity {
            let Some(cold) = self
                .entries
                .iter()
                .flat_map(|(&(lens, budget), bucket)| {
                    bucket
                        .iter()
                        .map(move |(name, entry)| (lens, name.as_ref(), budget, entry.hits))
                })
                .min_by(|(la, na, ba, ha), (lb, nb, bb, hb)| {
                    ha.cmp(hb)
                        .then_with(|| la.cmp(lb))
                        .then_with(|| na.cmp(nb))
                        .then_with(|| ba.cmp(bb))
                })
                .map(|(lens, name, budget, _)| Key {
                    lens,
                    name: name.into(),
                    budget,
                })
            else {
                return;
            };
            self.remove(&cold);
        }
    }

    /// Drop every cached view built for a dependency frontier.
    pub fn invalidate(&mut self, frontier: [u8; 32]) {
        let keys: Vec<Key> = self
            .entries
            .iter()
            .flat_map(|(&(lens, budget), bucket)| {
                bucket
                    .iter()
                    .filter(move |(_, entry)| entry.view.receipt.frontier() == frontier)
                    .map(move |(name, _)| Key {
                        lens,
                        name: name.clone(),
                        budget,
                    })
            })
            .collect();
        for key in keys {
            self.remove(&key);
        }
        self.negatives.retain(|_, bucket| {
            bucket.retain(|_, negative| negative.receipt.frontier() != frontier);
            !bucket.is_empty()
        });
    }

    /// Evict only tiles whose recorded files changed between two workspaces.
    ///
    /// Cost is O(changed files + dependent tiles), not O(all tiles).
    pub fn invalidate_changed(&mut self, before: &Workspace, after: &Workspace) {
        let changed = before.changed_files(after);
        let mut keys: BTreeSet<Key> = BTreeSet::new();
        for path in &changed {
            if let Some(dependents) = self.dependents.get(path.as_ref()) {
                keys.extend(dependents.iter().cloned());
            }
        }
        for key in keys {
            self.remove(&key);
        }
        self.negatives.clear();
    }

    /// Tiles that read one file.
    #[must_use]
    pub fn dependents(&self, path: &str) -> usize {
        self.dependents.get(path).map_or(0, BTreeSet::len)
    }

    /// Semantic Reuse Quotient at request granularity: hits / requests.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn reuse_quotient(&self) -> f64 {
        let requests = self.stats.hits + self.stats.misses;
        if requests == 0 {
            0.0
        } else {
            self.stats.hits as f64 / requests as f64
        }
    }

    /// The dependency boundary of one cached tile, when it exists.
    #[must_use]
    pub fn boundary(&self, workspace: &Workspace, key: &Key) -> Option<Boundary> {
        let entry = self
            .entries
            .get(&(key.lens, key.budget))?
            .get(key.name.as_ref())?;
        Some(Boundary {
            entries: entry
                .dependencies
                .iter()
                .map(|path| (path.clone(), workspace.file_digest(path).unwrap_or([0; 32])))
                .collect(),
            frontier: entry.view.receipt.frontier(),
        })
    }

    /// Current file-digest horizon of one workspace.
    #[must_use]
    pub fn horizon(workspace: &Workspace) -> Horizon {
        workspace
            .files()
            .map(|(path, _)| (path.into(), workspace.file_digest(path).unwrap_or([0; 32])))
            .collect()
    }

    /// Current hit/miss counts.
    #[must_use]
    pub const fn stats(&self) -> Stats {
        self.stats
    }

    /// Number of retained positive views (excludes negative receipts).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entry_count
    }

    /// Whether zero positive views are currently retained.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entry_count == 0
    }

    /// The receipt of one cached negative result, when present.
    #[must_use]
    pub fn negative_receipt(&self, key: &Key) -> Option<&Receipt> {
        self.negatives
            .get(&(key.lens, key.budget))?
            .get(key.name.as_ref())
            .map(|negative| &negative.receipt)
    }

    /// Record one request latency in microseconds (bounded 4096-entry FIFO ring).
    pub fn record_latency(&mut self, micros: u64) {
        if self.latencies.len() >= 4096 {
            self.latencies.pop_front();
        }
        self.latencies.push_back(micros);
    }

    /// Nearest-rank Q99 of recorded request latencies, in microseconds.
    #[must_use]
    pub fn latency_q99(&self) -> Option<u64> {
        if self.latencies.is_empty() {
            return None;
        }
        let mut sorted: Vec<u64> = self.latencies.iter().copied().collect();
        sorted.sort_unstable();
        let rank = (sorted.len() * 99).div_ceil(100).max(1);
        Some(sorted[rank - 1])
    }
}
