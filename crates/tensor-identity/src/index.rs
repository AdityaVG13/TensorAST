//! Build a structural index from the universal syntax tree and continue it
//! across edits. Definitions and references come from the language's shipped
//! `tags` query pack; no language name or node kind is special-cased here.

use crate::evidence::Evidence;
use crate::intern::Interner;
use crate::orbit::{Ambiguity, Event, Orbit, OrbitId, Worldline};
use crate::reference::Reference;
use crate::relation::{Family, Relation};
use core::fmt::Write as _;
use core::ops::Range;
use std::collections::{BTreeMap, BTreeSet};
use tensor_syntax::{Tag, TagsError, Tree};

/// Why an index could not be built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildError {
    /// The language carries no usable tags pack.
    Tags(TagsError),
    /// An explicit rename names a missing orbit, a missing target span, or a
    /// target/identity used by another rename.
    InvalidRename,
    /// The continuation tree belongs to another language or grammar artifact.
    LanguageMismatch,
    /// An explicit split/merge record is invalid or conflicting.
    InvalidEdit,
}

/// An engine-mediated rename: the old identity and the new definition span.
/// Only this explicit record can prove a rename; structural position alone is
/// indistinguishable from a delete plus a differently placed definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rename {
    /// Identity before the edit.
    pub from: OrbitId,
    /// Definition span after the edit.
    pub to: Range<usize>,
}

/// An explicit split: the old identity continues into the first target and
/// additional targets receive fresh births. The split event is recorded on the
/// old identity; no target is guessed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Split {
    /// Live identity before the edit.
    pub from: OrbitId,
    /// Definition spans after the edit; the first is the continuation target.
    pub into: Vec<Range<usize>>,
}

/// An explicit merge: the first old identity continues into the target and
/// other identities are explicitly merged away then retired.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merge {
    /// Live identities before the edit.
    pub from: Vec<OrbitId>,
    /// Definition span after the edit.
    pub to: Range<usize>,
}

impl From<TagsError> for BuildError {
    fn from(error: TagsError) -> Self {
        Self::Tags(error)
    }
}

/// Exact language-file identity when the handle carries its bytes, else the
/// prepared behavior identity. Query packs are covered by the artifact digest.
#[must_use]
pub fn language_identity(language: &tensor_syntax::Language) -> [u8; 32] {
    language
        .artifact_digest()
        .or_else(|| language.prepared_identity())
        .unwrap_or([0; 32])
}

/// Structural index for one file at one epoch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Index {
    pub(crate) language: Box<str>,
    pub(crate) language_digest: [u8; 32],
    pub(crate) file: Box<str>,
    pub(crate) epoch: u32,
    pub(crate) source: [u8; 32],
    pub(crate) source_len: u32,
    pub(crate) source_bytes: Box<[u8]>,
    pub(crate) orbits: Vec<Orbit>,
    pub(crate) retired: Vec<OrbitId>,
    pub(crate) references: Vec<Reference>,
    pub(crate) relations: Vec<Relation>,
    pub(crate) worldlines: Vec<Worldline>,
    pub(crate) ambiguities: Vec<Ambiguity>,
}

struct RawDef {
    kind: Box<str>,
    name: Box<str>,
    name_span: Range<usize>,
    span: Range<usize>,
    parent: Option<usize>,
    scope: Box<str>,
    address: Box<str>,
}

struct RawRef {
    kind: Box<str>,
    name: Box<str>,
    span: Range<usize>,
    name_span: Range<usize>,
}

struct EditState {
    matched: Vec<Option<(usize, Event)>>,
    used: BTreeSet<usize>,
    blocked_old: BTreeSet<usize>,
    forced_birth: BTreeSet<usize>,
    forced_retire: BTreeMap<OrbitId, Event>,
    edited_old: BTreeSet<OrbitId>,
    target_used: BTreeSet<(usize, usize)>,
}

impl EditState {
    fn new(def_count: usize) -> Self {
        Self {
            matched: vec![None; def_count],
            used: BTreeSet::new(),
            blocked_old: BTreeSet::new(),
            forced_birth: BTreeSet::new(),
            forced_retire: BTreeMap::new(),
            edited_old: BTreeSet::new(),
            target_used: BTreeSet::new(),
        }
    }

    fn apply_renames(
        &mut self,
        old_orbits: &[Orbit],
        defs: &[RawDef],
        renames: &[Rename],
    ) -> Result<(), BuildError> {
        for rename in renames {
            let old_index = old_orbits
                .iter()
                .position(|orbit| orbit.id() == rename.from)
                .ok_or(BuildError::InvalidRename)?;
            let new_index = unique_target(defs, &rename.to).ok_or(BuildError::InvalidRename)?;
            if !self.edited_old.insert(rename.from)
                || !self.target_used.insert((rename.to.start, rename.to.end))
                || self.used.contains(&old_index)
                || self.matched[new_index].is_some()
            {
                return Err(BuildError::InvalidRename);
            }
            self.used.insert(old_index);
            self.matched[new_index] = Some((old_index, Event::Rename));
        }
        Ok(())
    }

    fn apply_splits(
        &mut self,
        old_orbits: &[Orbit],
        defs: &[RawDef],
        splits: &[Split],
    ) -> Result<(), BuildError> {
        for split in splits {
            if split.into.is_empty() {
                return Err(BuildError::InvalidEdit);
            }
            let old_index = old_orbits
                .iter()
                .position(|orbit| orbit.id() == split.from)
                .ok_or(BuildError::InvalidEdit)?;
            if !self.edited_old.insert(split.from) || self.used.contains(&old_index) {
                return Err(BuildError::InvalidEdit);
            }
            for (position, span) in split.into.iter().enumerate() {
                let new_index = unique_target(defs, span).ok_or(BuildError::InvalidEdit)?;
                if !self.target_used.insert((span.start, span.end))
                    || self.matched[new_index].is_some()
                {
                    return Err(BuildError::InvalidEdit);
                }
                if position == 0 {
                    self.used.insert(old_index);
                    self.matched[new_index] = Some((old_index, Event::Split));
                } else {
                    self.forced_birth.insert(new_index);
                }
            }
        }
        Ok(())
    }

    fn apply_merges(
        &mut self,
        old_orbits: &[Orbit],
        defs: &[RawDef],
        merges: &[Merge],
    ) -> Result<(), BuildError> {
        for merge in merges {
            if merge.from.is_empty() {
                return Err(BuildError::InvalidEdit);
            }
            let target = unique_target(defs, &merge.to).ok_or(BuildError::InvalidEdit)?;
            if !self.target_used.insert((merge.to.start, merge.to.end))
                || self.matched[target].is_some()
            {
                return Err(BuildError::InvalidEdit);
            }
            for (position, id) in merge.from.iter().enumerate() {
                let old_index = old_orbits
                    .iter()
                    .position(|orbit| orbit.id() == *id)
                    .ok_or(BuildError::InvalidEdit)?;
                if !self.edited_old.insert(*id)
                    || self.used.contains(&old_index)
                    || self.blocked_old.contains(&old_index)
                {
                    return Err(BuildError::InvalidEdit);
                }
                if position == 0 {
                    self.used.insert(old_index);
                    self.matched[target] = Some((old_index, Event::Merge));
                } else {
                    self.blocked_old.insert(old_index);
                    self.forced_retire.insert(*id, Event::Merge);
                }
            }
        }
        Ok(())
    }

    fn assign_phase<'a, K: Ord>(
        &mut self,
        ctx: &mut PhaseContext<'a, '_>,
        map: &BTreeMap<K, Vec<usize>>,
        event: Event,
        key: impl Fn(&'a RawDef) -> K,
    ) {
        for (index, def) in ctx.defs.iter().enumerate() {
            if self.forced_birth.contains(&index) || self.matched[index].is_some() {
                continue;
            }
            let Some(candidates) = map.get(&key(def)) else {
                continue;
            };
            let free: Vec<usize> = candidates
                .iter()
                .copied()
                .filter(|candidate| {
                    !self.used.contains(candidate) && !self.blocked_old.contains(candidate)
                })
                .collect();
            match free.as_slice() {
                [candidate] => {
                    self.used.insert(*candidate);
                    self.matched[index] = Some((*candidate, event));
                }
                [] => {}
                many => ctx.ambiguities.push(Ambiguity::new(
                    ctx.interner.intern(&def.name),
                    ctx.interner.intern(&def.scope),
                    def.span.start..def.span.end,
                    many.iter().map(|&i| ctx.old.orbits[i].id()).collect(),
                )),
            }
        }
    }
}

struct PhaseContext<'a, 'b> {
    defs: &'a [RawDef],
    old: &'a Index,
    ambiguities: &'b mut Vec<Ambiguity>,
    interner: &'b mut Interner,
}

impl Index {
    /// Build the first epoch for one file.
    ///
    /// # Errors
    ///
    /// Returns [`BuildError::Tags`] if the language has no usable tags pack.
    pub fn build(file: &str, tree: &Tree, source: &[u8]) -> Result<Self, BuildError> {
        let tags = tree.tags()?;
        let (defs, refs) = split(tags, source);
        let mut interner = Interner::default();
        let orbits = births(file, &defs, &mut interner);
        let references = collect_references(&defs, &refs, &mut interner);
        let (relations, ambiguities) = resolve_references(&defs, &refs, &orbits, &mut interner);
        let worldlines = orbits
            .iter()
            .map(|orbit| Worldline::new(orbit.id(), vec![Event::Birth]))
            .collect();
        Ok(Self {
            language: tree.language().selection_name().into(),
            language_digest: language_identity(&tree.language()),
            file: file.into(),
            epoch: 0,
            source: crate::sha256(source),
            source_len: u32::try_from(source.len()).unwrap_or(u32::MAX),
            source_bytes: source.into(),
            orbits,
            retired: Vec::new(),
            references,
            relations,
            worldlines,
            ambiguities,
        })
    }

    /// Build the next epoch from structural evidence alone. A pure rename is
    /// reported as an ambiguity, not guessed; use [`Self::continue_with_renames`]
    /// when the caller owns the edit and can name the old identity.
    ///
    /// # Errors
    ///
    /// Returns [`BuildError`] if the language changed or tag extraction fails.
    pub fn continue_from(
        old: &Self,
        file: &str,
        tree: &Tree,
        source: &[u8],
    ) -> Result<Self, BuildError> {
        Self::continue_with_renames(old, file, tree, source, &[])
    }

    /// Build the next epoch with explicit engine-mediated renames. Each record
    /// maps an existing orbit to the definition span that replaced it. Invalid
    /// or conflicting records are refused rather than partially applied.
    ///
    /// # Errors
    ///
    /// Returns [`BuildError`] if the language changed, a rename record is invalid,
    /// or tag extraction fails.
    pub fn continue_with_renames(
        old: &Self,
        file: &str,
        tree: &Tree,
        source: &[u8],
        renames: &[Rename],
    ) -> Result<Self, BuildError> {
        Self::continue_with_edits(old, file, tree, source, renames, &[], &[])
    }

    /// Build the next epoch with explicit renames, splits and merges. A split
    /// continues the old identity into the first target and births the other
    /// targets; a merge continues the first old identity into the target and
    /// explicitly retires the rest. Every record is validated before matching.
    ///
    /// # Errors
    ///
    /// Returns [`BuildError`] if the language changed, any edit record is invalid,
    /// or tag extraction fails.
    pub fn continue_with_edits(
        old: &Self,
        file: &str,
        tree: &Tree,
        source: &[u8],
        renames: &[Rename],
        splits: &[Split],
        merges: &[Merge],
    ) -> Result<Self, BuildError> {
        let current = tree.language();
        let language = current.selection_name();
        let digest = language_identity(&current);
        if old.language.as_ref() != language || old.language_digest != digest {
            return Err(BuildError::LanguageMismatch);
        }
        let tags = tree.tags()?;
        let (defs, refs) = split(tags, source);
        let mut interner = Interner::default();
        let mut orbits = births(file, &defs, &mut interner);
        let mut ambiguities = Vec::new();
        let mut state = EditState::new(defs.len());
        // Explicit engine-mediated edits resolve before every structural
        // phase, including exact-name matches.
        state.apply_renames(&old.orbits, &defs, renames)?;
        state.apply_splits(&old.orbits, &defs, splits)?;
        state.apply_merges(&old.orbits, &defs, merges)?;

        let (exact, moved) = old_lookup_tables(&old.orbits);
        // Global phases, not per-definition source order: an inserted definition
        // must not steal an existing identity from a later exact-key match.
        let mut phase_ctx = PhaseContext {
            defs: &defs,
            old,
            ambiguities: &mut ambiguities,
            interner: &mut interner,
        };
        state.assign_phase(&mut phase_ctx, &exact, Event::Continue, |def| {
            (def.kind.as_ref(), def.scope.as_ref(), def.name.as_ref())
        });
        if renames.is_empty() && splits.is_empty() && merges.is_empty() {
            detect_rename_ambiguity(&defs, old, &state, phase_ctx.ambiguities, phase_ctx.interner);
        }
        state.assign_phase(&mut phase_ctx, &moved, Event::Move, |def| {
            (def.kind.as_ref(), def.name.as_ref())
        });

        let histories = old.histories();
        let old_live: BTreeSet<OrbitId> = old.orbits.iter().map(Orbit::id).collect();
        // Retired histories stay in the ledger. Only live old IDs are re-emitted
        // below with this epoch's event; retired lines are carried unchanged.
        let mut worldlines: Vec<Worldline> = old
            .worldlines
            .iter()
            .filter(|line| !old_live.contains(&line.id()))
            .cloned()
            .collect();
        let mut retired = old.retired.clone();

        finalize_orbits_and_worldlines(
            file,
            old,
            &defs,
            &state.matched,
            &histories,
            &mut orbits,
            &mut worldlines,
        );
        retire_unmatched(
            old,
            &state.used,
            &state.forced_retire,
            &histories,
            &mut worldlines,
            &mut retired,
        );

        let references = collect_references(&defs, &refs, &mut interner);
        let (relations, ref_ambiguities) =
            resolve_references(&defs, &refs, &orbits, &mut interner);
        ambiguities.extend(ref_ambiguities);
        Ok(Self {
            language: language.into(),
            language_digest: digest,
            file: file.into(),
            epoch: old.epoch.saturating_add(1),
            source: crate::sha256(source),
            source_len: u32::try_from(source.len()).unwrap_or(u32::MAX),
            source_bytes: source.into(),
            orbits,
            retired,
            references,
            relations,
            worldlines,
            ambiguities,
        })
    }

    /// Source file this index describes.
    #[must_use]
    pub fn file(&self) -> &str {
        &self.file
    }

    /// Epoch, starting at zero.
    #[must_use]
    pub const fn epoch(&self) -> u32 {
        self.epoch
    }

    /// Language that produced the syntax tree.
    #[must_use]
    pub fn language(&self) -> &str {
        &self.language
    }

    /// Exact language-file identity when the handle carries its bytes
    /// (query packs included), else prepared behavior identity (grammar,
    /// tables, lexer, scanner and decision plans).
    #[must_use]
    pub const fn language_digest(&self) -> [u8; 32] {
        self.language_digest
    }

    /// SHA-256 of the exact source bytes this index was built from.
    #[must_use]
    pub const fn source_digest(&self) -> [u8; 32] {
        self.source
    }

    /// Byte length of the exact source.
    #[must_use]
    pub const fn source_len(&self) -> u32 {
        self.source_len
    }

    /// Exact source bytes this index was built from.
    #[must_use]
    pub fn source(&self) -> &[u8] {
        &self.source_bytes
    }

    /// Live definition orbits in source order.
    #[must_use]
    pub fn orbits(&self) -> &[Orbit] {
        &self.orbits
    }

    /// Identities retired in this or an earlier epoch.
    #[must_use]
    pub fn retired(&self) -> &[OrbitId] {
        &self.retired
    }

    /// Structural BIND/INVOKE relations (only references with a local target).
    #[must_use]
    pub fn relations(&self) -> &[Relation] {
        &self.relations
    }

    /// Every structural reference site, including unresolved cross-file ones.
    #[must_use]
    pub fn references(&self) -> &[Reference] {
        &self.references
    }

    /// Receipted worldlines for live and retired orbits.
    #[must_use]
    pub fn worldlines(&self) -> &[Worldline] {
        &self.worldlines
    }

    /// Unresolved matches. No identity or relation was assigned to them.
    #[must_use]
    pub fn ambiguities(&self) -> &[Ambiguity] {
        &self.ambiguities
    }

    fn histories(&self) -> BTreeMap<OrbitId, &[Event]> {
        self.worldlines
            .iter()
            .map(|line| (line.id(), line.events()))
            .collect()
    }
}

type ExactLookup<'a> = BTreeMap<(&'a str, &'a str, &'a str), Vec<usize>>;
type MovedLookup<'a> = BTreeMap<(&'a str, &'a str), Vec<usize>>;

fn old_lookup_tables(old_orbits: &[Orbit]) -> (ExactLookup<'_>, MovedLookup<'_>) {
    let mut exact: ExactLookup<'_> = BTreeMap::new();
    let mut moved: MovedLookup<'_> = BTreeMap::new();
    for (index, orbit) in old_orbits.iter().enumerate() {
        exact
            .entry((orbit.kind(), orbit.scope(), orbit.name()))
            .or_default()
            .push(index);
        moved
            .entry((orbit.kind(), orbit.name()))
            .or_default()
            .push(index);
    }
    (exact, moved)
}

fn detect_rename_ambiguity(
    defs: &[RawDef],
    old: &Index,
    state: &EditState,
    ambiguities: &mut Vec<Ambiguity>,
    interner: &mut Interner,
) {
    let exact_matches = state.matched.iter().filter(|entry| entry.is_some()).count();
    // One unmatched definition with equal counts and no explicit rename is
    // the rename/delete+rename ambiguity. Report it and assign nothing.
    if defs.len() != old.orbits.len() || exact_matches + 1 != defs.len() {
        return;
    }
    let Some(new_index) = state.matched.iter().position(Option::is_none) else {
        return;
    };
    let old_candidates: Vec<OrbitId> = (0..old.orbits.len())
        .filter(|index| !state.used.contains(index))
        .map(|index| old.orbits[index].id())
        .collect();
    if old_candidates.is_empty() {
        return;
    }
    let def = &defs[new_index];
    ambiguities.push(Ambiguity::new(
        interner.intern(&def.name),
        interner.intern(&def.scope),
        def.span.start..def.span.end,
        old_candidates,
    ));
}

fn finalize_orbits_and_worldlines(
    file: &str,
    old: &Index,
    defs: &[RawDef],
    matched: &[Option<(usize, Event)>],
    histories: &BTreeMap<OrbitId, &[Event]>,
    orbits: &mut [Orbit],
    worldlines: &mut Vec<Worldline>,
) {
    let mut claimed: BTreeSet<OrbitId> = old
        .orbits
        .iter()
        .map(Orbit::id)
        .chain(old.worldlines.iter().map(Worldline::id))
        .collect();
    for (index, def) in defs.iter().enumerate() {
        let Some((old_index, event)) = matched[index] else {
            let id = unique_birth_id(file, def, orbits[index].id(), &mut claimed);
            if id != orbits[index].id() {
                orbits[index] = orbits[index].clone().with_id(id);
            }
            worldlines.push(Worldline::new(id, vec![Event::Birth]));
            continue;
        };
        let prior = &old.orbits[old_index];
        let event = match event {
            Event::Continue if prior.span() != def.span => Event::Move,
            other => other,
        };
        let id = prior.id();
        let mut events = histories.get(&id).copied().unwrap_or(&[]).to_vec();
        events.push(event);
        worldlines.push(Worldline::new(id, events));
        orbits[index] = orbits[index].clone().with_id(id);
    }
}

fn retire_unmatched(
    old: &Index,
    used: &BTreeSet<usize>,
    forced_retire: &BTreeMap<OrbitId, Event>,
    histories: &BTreeMap<OrbitId, &[Event]>,
    worldlines: &mut Vec<Worldline>,
    retired: &mut Vec<OrbitId>,
) {
    for (old_index, prior) in old.orbits.iter().enumerate() {
        if used.contains(&old_index) {
            continue;
        }
        let mut events = histories.get(&prior.id()).copied().unwrap_or(&[]).to_vec();
        if let Some(event) = forced_retire.get(&prior.id()).copied() {
            events.push(event);
        }
        events.push(Event::Retire);
        worldlines.push(Worldline::new(prior.id(), events));
        retired.push(prior.id());
    }
}

fn split(tags: Vec<Tag>, source: &[u8]) -> (Vec<RawDef>, Vec<RawRef>) {
    let mut defs = Vec::new();
    let mut refs = Vec::new();
    for tag in tags {
        let Some(name) = text(source, &tag.name_range) else {
            continue;
        };
        if tag.range.start >= source.len() || tag.range.end > source.len() {
            continue;
        }
        if tag.is_definition {
            let candidate = RawDef {
                kind: tag.syntax_type,
                name: name.into(),
                name_span: tag.name_range,
                span: tag.range,
                parent: None,
                scope: "#root".into(),
                address: "#root".into(),
            };
            if !defs.iter().any(|def: &RawDef| {
                def.span == candidate.span
                    && def.kind == candidate.kind
                    && def.name == candidate.name
            }) {
                defs.push(candidate);
            }
        } else {
            refs.push(RawRef {
                kind: tag.syntax_type,
                name: name.into(),
                span: tag.range,
                name_span: tag.name_range,
            });
        }
    }
    defs.sort_by_key(|def| (def.span.start, def.span.end));
    assign_scopes(&mut defs);
    (defs, refs)
}

fn text<'a>(source: &'a [u8], range: &Range<usize>) -> Option<&'a str> {
    let end = range.end.min(source.len());
    if range.start >= end {
        return None;
    }
    core::str::from_utf8(&source[range.start..end]).ok()
}

fn assign_scopes(defs: &mut [RawDef]) {
    for index in 0..defs.len() {
        let mut best: Option<usize> = None;
        for other in 0..defs.len() {
            if other == index {
                continue;
            }
            let outer = &defs[other].span;
            let inner = &defs[index].span;
            let contains = outer.start <= inner.start && inner.end <= outer.end;
            let wider = outer.end - outer.start > inner.end - inner.start;
            if contains && wider {
                let better = best.is_none_or(|current| {
                    let a = &defs[other].span;
                    let b = &defs[current].span;
                    (a.end - a.start, a.start) < (b.end - b.start, b.start)
                });
                if better {
                    best = Some(other);
                }
            }
        }
        defs[index].parent = best;
    }
    let mut order: Vec<usize> = (0..defs.len()).collect();
    order.sort_by_key(|&index| core::cmp::Reverse(defs[index].span.end - defs[index].span.start));
    for &index in &order {
        let scope: Box<str> = defs[index]
            .parent
            .map_or_else(|| "#root".into(), |parent| defs[parent].address.clone());
        defs[index].scope = scope;
    }
    for &index in &order {
        let ordinal = defs
            .iter()
            .enumerate()
            .filter(|(_, other)| {
                other.parent == defs[index].parent && other.span.start < defs[index].span.start
            })
            .count();
        let address: Box<str> =
            format!("{}/{}-{}", defs[index].scope, defs[index].kind, ordinal).into();
        defs[index].address = address;
    }
}

fn unique_birth_id(
    file: &str,
    def: &RawDef,
    mut id: OrbitId,
    seen: &mut BTreeSet<OrbitId>,
) -> OrbitId {
    let mut attempt = 0_u32;
    let mut attempt_buf = String::new();
    while !seen.insert(id) {
        attempt = attempt.saturating_add(1);
        attempt_buf.clear();
        let _ = write!(attempt_buf, "{attempt}");
        id = OrbitId::birth(&[file, &def.address, &def.kind, &def.name, &attempt_buf]);
    }
    id
}

fn births(file: &str, defs: &[RawDef], interner: &mut Interner) -> Vec<Orbit> {
    let mut orbits = Vec::with_capacity(defs.len());
    let mut seen = BTreeSet::new();
    for def in defs {
        let initial = OrbitId::birth(&[file, &def.address, &def.kind, &def.name]);
        let id = unique_birth_id(file, def, initial, &mut seen);
        orbits.push(Orbit::new(
            id,
            interner.intern(&def.kind),
            interner.intern(&def.name),
            interner.intern(&def.scope),
            interner.intern(&def.address),
            (def.name_span.start..def.name_span.end, def.span.start..def.span.end),
            Evidence::scoped(def.span.start..def.span.end),
        ));
    }
    orbits
}

fn unique_target(defs: &[RawDef], span: &Range<usize>) -> Option<usize> {
    let mut targets = defs.iter().enumerate().filter(|(_, def)| def.span == *span);
    let first = targets.next().map(|(index, _)| index)?;
    targets.next().is_none().then_some(first)
}

fn containing(defs: &[RawDef], span: &Range<usize>) -> Option<usize> {
    defs.iter()
        .enumerate()
        .filter(|(_, def)| def.span.start <= span.start && span.end <= def.span.end)
        .min_by_key(|(_, def)| (def.span.end - def.span.start, def.span.start))
        .map(|(index, _)| index)
}

fn is_ancestor(scope: &str, candidate: &str) -> bool {
    scope == candidate
        || scope
            .strip_prefix(candidate)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn collect_references(
    defs: &[RawDef],
    refs: &[RawRef],
    interner: &mut Interner,
) -> Vec<Reference> {
    refs.iter()
        .map(|reference| {
            let scope = containing(defs, &reference.span)
                .and_then(|index| defs.get(index))
                .map_or("#root", |def| def.address.as_ref());
            Reference::new(
                interner.intern(&reference.kind),
                interner.intern(&reference.name),
                interner.intern(scope),
                reference.span.start..reference.span.end,
                reference.name_span.start..reference.name_span.end,
            )
        })
        .collect()
}

fn resolve_references(
    defs: &[RawDef],
    refs: &[RawRef],
    orbits: &[Orbit],
    interner: &mut Interner,
) -> (Vec<Relation>, Vec<Ambiguity>) {
    let mut relations = Vec::new();
    let mut ambiguities = Vec::new();
    for reference in refs {
        let containing_index = containing(defs, &reference.span);
        let scope = containing_index
            .and_then(|index| defs.get(index))
            .map_or("#root", |def| def.address.as_ref());
        let mut candidates: Vec<usize> = defs
            .iter()
            .enumerate()
            .filter(|(_, def)| def.name == reference.name && is_ancestor(scope, &def.scope))
            .map(|(index, _)| index)
            .collect();
        if candidates.is_empty() {
            continue;
        }
        candidates.sort_by_key(|&index| core::cmp::Reverse(defs[index].scope.len()));
        let nearest = defs[candidates[0]].scope.as_ref();
        candidates.retain(|&index| defs[index].scope.as_ref() == nearest);
        match candidates.as_slice() {
            [target_index] => {
                let target = orbits[*target_index].id();
                let family = if reference.kind.as_ref() == "call" {
                    Family::Invoke
                } else {
                    Family::Bind
                };
                let source = containing_index.map(|index| orbits[index].id());
                relations.push(Relation::new(
                    family,
                    target,
                    source,
                    interner.intern(&reference.name),
                    reference.span.start..reference.span.end,
                    reference.name_span.start..reference.name_span.end,
                    Evidence::scoped(reference.name_span.start..reference.name_span.end),
                ));
            }
            many if many.len() > 1 => ambiguities.push(Ambiguity::new(
                interner.intern(&reference.name),
                interner.intern(scope),
                reference.name_span.start..reference.name_span.end,
                many.iter().map(|&index| orbits[index].id()).collect(),
            )),
            _ => {}
        }
    }
    (relations, ambiguities)
}
