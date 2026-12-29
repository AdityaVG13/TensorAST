//! Binary relation substrate derived only from the
//! identity/workspace result. Every edge names a target orbit and, unless the
//! reference is a file-root expression, a source orbit; every
//! candidate group keeps uncertainty; every absence carries the completeness
//! scope it was declared against. No second parser or relation authority.
//!
//! Field planes project evidenced facts (role, scope, name, file) per orbit.
//! A new family or field key is a string, not a core-code change.

#![forbid(unsafe_code)]

mod algebra;
mod model;
mod persistence;

pub use algebra::{
    Contraction, Counting, EdgeId, MaxMin, MinPlus, Probability, Provenance, Reachability,
    Semiring, Set, ShortestPath, Temporal, Witness,
};
pub use model::{
    Absence, AbsenceProof, BIND, CANDIDATE, Edge, Family, FieldValue, INVOKE, NO_BLOCKING_EFFECT,
    NO_EXTERNAL_CALLER, NO_MUTATION_AFTER, NO_PATH, NO_PUBLIC_BREAK, RelationStore, SCHEMA,
    SCHEMA_DIGEST, SCHEMA_VERSION, Scope, schema_digest,
};
use model::{
    edge_key, intern_family, intern_field_key, intern_value, is_structural_key,
    structural_field_keys, target_index,
};
pub use persistence::{RelationRootError, SavedRelation};

use std::collections::HashMap;
use std::sync::Arc;
use tensor_identity::{Evidence, OrbitId};
use tensor_index::{File, Workspace};

impl RelationStore {
    /// Build from one workspace. Edges are derived only from the identity
    /// layer's structural relations, ambiguity candidates and E3 bindings.
    #[must_use]
    pub fn from_workspace(workspace: &Workspace) -> Self {
        let mut edge_cap = 0;
        let mut field_cap = 0;
        let mut orbit_count = 0;
        for (_, file) in workspace.files() {
            let index = file.index();
            orbit_count += index.orbits().len();
            field_cap += index.orbits().len() * 4 + file.fields().len();
            edge_cap += index.relations().len()
                + file.bindings().len()
                + index
                    .ambiguities()
                    .iter()
                    .map(|ambiguity| ambiguity.candidates().len())
                    .sum::<usize>();
        }
        let mut unique: Vec<Edge> = Vec::with_capacity(edge_cap);
        let mut fields = Vec::with_capacity(field_cap);
        let mut next_group = 0_u32;
        let mut values: HashMap<&str, Arc<str>> =
            HashMap::with_capacity(orbit_count / 2 + workspace.len());
        for (path, file) in workspace.files() {
            collect_file_fields(path, file, &mut values, &mut fields);
            collect_file_edges(file, &mut next_group, &mut unique);
        }
        unique.sort_by(|a, b| edge_key(a).cmp(&edge_key(b)));
        unique.reverse();
        unique.dedup_by(|a, b| edge_key(a) == edge_key(b));
        unique.reverse();
        let edges = unique;
        let by_target = target_index(&edges);
        // Identical (orbit, key, value) rows are one fact; keep the strongest
        // evidence, so an adapter's E3 corroboration is not shadowed by the
        // structural E2 row inserted first.
        // The store is single-valued per (orbit, key); the decoder enforces it.
        // Keep the strongest evidence, then the lexicographically first value,
        // so two adapters reporting different values still yield one canonical
        // row that round-trips.
        fields.sort_by(|a, b| {
            (
                a.orbit,
                a.key.as_ref(),
                core::cmp::Reverse(a.evidence().grade()),
                a.value.as_ref(),
            )
                .cmp(&(
                    b.orbit,
                    b.key.as_ref(),
                    core::cmp::Reverse(b.evidence().grade()),
                    b.value.as_ref(),
                ))
        });
        fields.dedup_by(|a, b| a.orbit == b.orbit && a.key == b.key);
        Self {
            edges,
            fields,
            absences: Vec::new(),
            by_target,
        }
    }

    /// Every field value.
    #[must_use]
    pub fn fields(&self) -> &[FieldValue] {
        &self.fields
    }

    /// Binary edges in canonical order.
    #[must_use]
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// Edges whose source is `source`, optionally one family.
    #[must_use]
    pub fn edges_from(&self, source: OrbitId, family: Option<&str>) -> Vec<&Edge> {
        let range = self.source_range(source);
        match family {
            None => range.iter().collect(),
            Some(wanted) => range
                .iter()
                .filter(|edge| edge.family() == wanted)
                .collect(),
        }
    }

    /// Edge indices whose target equals `target`.
    fn target_range(&self, target: OrbitId) -> &[u32] {
        let start = self
            .by_target
            .partition_point(|&index| self.edges[index as usize].target < target);
        if start == self.by_target.len()
            || self.edges[self.by_target[start] as usize].target != target
        {
            return &[];
        }
        let rest = &self.by_target[start..];
        let mut len = 1;
        let scan_limit = rest.len().min(8);
        while len < scan_limit && self.edges[rest[len] as usize].target == target {
            len += 1;
        }
        if len == scan_limit && scan_limit < rest.len() {
            len += rest[scan_limit..]
                .partition_point(|&index| self.edges[index as usize].target == target);
        }
        &rest[..len]
    }

    /// Selected or candidate edges targeting `target`.
    #[must_use]
    pub fn edges_to(&self, target: OrbitId, family: Option<&str>) -> Vec<&Edge> {
        let range = self.target_range(target);
        let slice = match family {
            None => range,
            Some(wanted) => {
                let start = range.partition_point(|&idx| self.edges[idx as usize].family() < wanted);
                let tail = &range[start..];
                let len = tail.partition_point(|&idx| self.edges[idx as usize].family() == wanted);
                &tail[..len]
            }
        };
        slice
            .iter()
            .map(|&index| &self.edges[index as usize])
            .collect()
    }

    /// Two-hop join `source -first-> middle -second-> target`, selected edges
    /// only. Results are deduplicated and sorted.
    #[must_use]
    pub fn join(&self, first: &str, second: &str) -> Vec<(OrbitId, OrbitId, OrbitId)> {
        let start = self.edges.partition_point(|edge| !edge.has_source());
        let mut out = Vec::new();
        let mut prev_left: Option<(OrbitId, OrbitId)> = None;
        for left in &self.edges[start..] {
            if left.uncertain() || left.family() != first {
                continue;
            }
            let source = OrbitId::from_bits(left.source_bits);
            let pair = (source, left.target);
            if prev_left == Some(pair) {
                continue;
            }
            prev_left = Some(pair);
            let mut prev_right: Option<OrbitId> = None;
            for right in self.source_range(left.target) {
                if right.uncertain() || right.family() != second {
                    continue;
                }
                if prev_right == Some(right.target) {
                    continue;
                }
                prev_right = Some(right.target);
                out.push((source, left.target, right.target));
            }
        }
        out
    }

    /// Candidate edges in one ambiguity group.
    #[must_use]
    pub fn group(&self, group: u32) -> Vec<&Edge> {
        self.edges
            .iter()
            .filter(|edge| edge.group() == Some(group))
            .collect()
    }

    /// One field value for an orbit and key.
    #[must_use]
    pub fn field(&self, orbit: OrbitId, key: &str) -> Option<&FieldValue> {
        self.fields
            .binary_search_by(|value| (value.orbit, value.key()).cmp(&(orbit, key)))
            .ok()
            .map(|index| &self.fields[index])
    }

    /// Every orbit whose `key` equals `value`.
    #[must_use]
    pub fn with_field(&self, key: &str, value: &str) -> Vec<&FieldValue> {
        self.fields
            .iter()
            .filter(|field| field.key() == key && field.value() == value)
            .collect()
    }

    /// Insert or replace one evidenced field value. The field vector is kept
    /// canonical. Existing `(orbit, key)` values are replaced, which makes an
    /// adapter replay idempotent.
    pub fn set_field(&mut self, value: FieldValue) {
        self.fields
            .retain(|field| !(field.orbit == value.orbit && field.key == value.key));
        self.fields.push(value);
        self.fields.sort_by(|a, b| {
            (a.orbit, a.key.as_ref(), a.value.as_ref()).cmp(&(
                b.orbit,
                b.key.as_ref(),
                b.value.as_ref(),
            ))
        });
    }

    /// Declare an absence against an explicit scope. A partial scope is kept
    /// partial; callers needing global absence must prove a complete scope.
    pub fn declare_absence(
        &mut self,
        family: &str,
        denied: Option<&str>,
        scope: Scope,
        evidence: Evidence,
    ) {
        self.absences.push(Absence {
            family: intern_family(family),
            denied: denied.map(intern_family),
            scope,
            evidence,
        });
        self.absences.sort_by(|a, b| {
            (a.family.as_ref(), a.scope.name(), a.denied()).cmp(&(
                b.family.as_ref(),
                b.scope.name(),
                b.denied(),
            ))
        });
    }

    /// Every absence claim.
    #[must_use]
    pub fn absences(&self) -> &[Absence] {
        &self.absences
    }

    /// Absence claims for one family, in canonical order.
    #[must_use]
    pub fn absences_named(&self, family: &str) -> Vec<&Absence> {
        self.absences
            .iter()
            .filter(|absence| absence.family() == family)
            .collect()
    }

    /// Whether an absence claim is global and uncontradicted.
    ///
    /// A partial scope never answers true. A complete scope is global only when
    /// every covered orbit has its four structural fields and no edge
    /// contradicts the claim for that orbit. This is the conjunction of
    /// [`Self::absence_proofs`].
    #[must_use]
    pub fn is_global_absence(&self, absence: &Absence) -> bool {
        if !absence.scope.complete() || absence.scope.covered.is_empty() {
            return false;
        }
        absence
            .scope
            .covered
            .iter()
            .all(|orbit| self.absence_holds(absence, *orbit))
    }

    /// One proof per covered orbit: structural fields, claim evidence and
    /// whether the claim holds there.
    #[must_use]
    pub fn absence_proofs(&self, absence: &Absence) -> Vec<AbsenceProof> {
        absence
            .scope
            .covered
            .iter()
            .map(|orbit| AbsenceProof {
                orbit: *orbit,
                scope: absence.scope.name().into(),
                evidence: absence.evidence().clone(),
                structural: self.structural_fields(*orbit),
                holds: self.absence_holds(absence, *orbit),
            })
            .collect()
    }

    fn structural_fields(&self, orbit: OrbitId) -> Vec<FieldValue> {
        self.fields
            .iter()
            .filter(|field| field.orbit == orbit && is_structural_key(field.key()))
            .cloned()
            .collect()
    }

    fn absence_holds(&self, absence: &Absence, orbit: OrbitId) -> bool {
        if !absence.scope.complete() {
            return false;
        }
        let complete = ["kind", "scope", "name", "file"].iter().all(|key| {
            self.fields
                .iter()
                .any(|field| field.orbit == orbit && field.key() == *key)
        });
        complete && !self.contradicts(absence, orbit)
    }

    fn contradicts(&self, absence: &Absence, orbit: OrbitId) -> bool {
        self.edges.iter().any(|edge| {
            let touches = edge.source() == Some(orbit) || edge.target == orbit;
            if edge.uncertain() {
                return touches;
            }
            match absence.denied() {
                // A named positive family is denied as an incoming edge: the
                // target is this orbit and the source is outside the scope. An
                // outgoing call from the covered definition cannot contradict
                // an anti-relation about external callers.
                Some(denied) => {
                    edge.family() == denied
                        && edge.target == orbit
                        && edge
                            .source()
                            .is_none_or(|source| !absence.scope.covered.contains(&source))
                }
                None => edge.family() == absence.family() && touches,
            }
        })
    }
}

fn collect_file_fields<'a>(
    path: &'a str,
    file: &'a File,
    values: &mut HashMap<&'a str, Arc<str>>,
    fields: &mut Vec<FieldValue>,
) {
    let index = file.index();
    let [kind_key, scope_key, name_key, file_key] = structural_field_keys();
    let path_value = if index.orbits().is_empty() {
        None
    } else {
        Some(intern_value(values, path))
    };
    for orbit in index.orbits() {
        let id = orbit.id();
        let evidence = orbit.evidence();
        fields.push(FieldValue {
            orbit: id,
            key: Arc::clone(kind_key),
            value: intern_value(values, orbit.kind()),
            evidence: evidence.clone(),
        });
        fields.push(FieldValue {
            orbit: id,
            key: Arc::clone(scope_key),
            value: intern_value(values, orbit.scope()),
            evidence: evidence.clone(),
        });
        fields.push(FieldValue {
            orbit: id,
            key: Arc::clone(name_key),
            value: intern_value(values, orbit.name()),
            evidence: evidence.clone(),
        });
        if let Some(path_value) = &path_value {
            fields.push(FieldValue {
                orbit: id,
                key: Arc::clone(file_key),
                value: Arc::clone(path_value),
                evidence: evidence.clone(),
            });
        }
    }
    for field in file.fields() {
        // An adapter may corroborate a structural value but not rewrite
        // it. A conflicting structural key is refused at this layer
        // rather than overriding E2 truth with E3 assertion.
        if is_structural_key(field.key())
            && !index.orbits().iter().any(|orbit| {
                orbit.id() == field.target()
                    && match field.key() {
                        "kind" => orbit.kind() == field.value(),
                        "scope" => orbit.scope() == field.value(),
                        "name" => orbit.name() == field.value(),
                        "file" => path == field.value(),
                        _ => false,
                    }
            })
        {
            continue;
        }
        fields.push(FieldValue {
            orbit: field.target(),
            key: intern_field_key(field.key()),
            value: intern_value(values, field.value()),
            evidence: field.evidence().clone(),
        });
    }
}

fn collect_file_edges(file: &File, next_group: &mut u32, unique: &mut Vec<Edge>) {
    let index = file.index();
    let bind_family = intern_family(BIND);
    let invoke_family = intern_family(INVOKE);
    for relation in index.relations() {
        unique.push(Edge::new(
            relation.source(),
            relation.target(),
            match relation.family() {
                tensor_identity::Family::Bind => Arc::clone(&bind_family),
                tensor_identity::Family::Invoke => Arc::clone(&invoke_family),
            },
            relation.evidence().clone(),
            None,
            false,
        ));
    }
    let ambiguities = index.ambiguities();
    let bindings = file.bindings();
    if ambiguities.is_empty() && bindings.is_empty() {
        return;
    }
    let span_index = OrbitSpanIndex::new(index.orbits(), ambiguities.len() + bindings.len());
    if !ambiguities.is_empty() {
        let candidate_family = intern_family(CANDIDATE);
        for ambiguity in ambiguities {
            let group = *next_group;
            *next_group = next_group.saturating_add(1);
            let source = span_index.enclosing(index.orbits(), &ambiguity.span());
            for candidate in ambiguity.candidates() {
                unique.push(Edge::new(
                    source,
                    *candidate,
                    Arc::clone(&candidate_family),
                    Evidence::scoped(ambiguity.span()),
                    Some(group),
                    true,
                ));
            }
        }
    }
    for binding in bindings {
        unique.push(Edge::new(
            span_index.enclosing(index.orbits(), &binding.span()),
            binding.target(),
            match binding.family() {
                Some(tensor_identity::Family::Bind) => Arc::clone(&bind_family),
                Some(tensor_identity::Family::Invoke) => Arc::clone(&invoke_family),
                None => intern_family(CANDIDATE),
            },
            binding.evidence().clone(),
            None,
            binding.family().is_none(),
        ));
    }
}

struct OrbitSpanIndex {
    /// Sorted by `start`: `(start, end, prefix_max_end, orig_idx, orbit_id)`.
    entries: Vec<(usize, usize, usize, usize, OrbitId)>,
}

impl OrbitSpanIndex {
    fn new(orbits: &[tensor_identity::Orbit], queries: usize) -> Self {
        if orbits.len() <= 8 || queries <= 2 {
            return Self {
                entries: Vec::new(),
            };
        }
        let mut entries: Vec<(usize, usize, usize, usize, OrbitId)> = orbits
            .iter()
            .enumerate()
            .map(|(orig_idx, orbit)| {
                let span = orbit.span();
                (span.start, span.end, 0, orig_idx, orbit.id())
            })
            .collect();
        entries.sort_unstable_by_key(|&(start, end, _, orig_idx, _)| (start, end, orig_idx));
        let mut max_end = 0;
        for entry in &mut entries {
            max_end = max_end.max(entry.1);
            entry.2 = max_end;
        }
        Self { entries }
    }

    fn enclosing(
        &self,
        orbits: &[tensor_identity::Orbit],
        span: &core::ops::Range<usize>,
    ) -> Option<OrbitId> {
        if self.entries.is_empty() {
            return orbits
                .iter()
                .filter(|orbit| orbit.span().start <= span.start && span.end <= orbit.span().end)
                .min_by_key(|orbit| orbit.span().end - orbit.span().start)
                .map(tensor_identity::Orbit::id);
        }
        let upper = self
            .entries
            .partition_point(|&(start, _, _, _, _)| start <= span.start);
        let mut best: Option<(usize, usize, OrbitId)> = None;
        for &(start, end, prefix_max_end, orig_idx, id) in self.entries[..upper].iter().rev() {
            if prefix_max_end < span.end {
                break;
            }
            if end >= span.end {
                let width = end - start;
                if best.is_none_or(|(best_width, best_orig, _)| {
                    (width, orig_idx) < (best_width, best_orig)
                }) {
                    best = Some((width, orig_idx, id));
                }
            }
        }
        best.map(|(_, _, id)| id)
    }
}
