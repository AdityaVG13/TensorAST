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
    edge_key, intern_family, intern_field_key, intern_value, is_structural_key, target_index,
};
pub use persistence::{RelationRootError, SavedRelation};

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use tensor_identity::{Evidence, OrbitId};
use tensor_index::{File, Workspace};

impl RelationStore {
    /// Build from one workspace. Edges are derived only from the identity
    /// layer's structural relations, ambiguity candidates and E3 bindings.
    #[must_use]
    pub fn from_workspace(workspace: &Workspace) -> Self {
        let mut unique: Vec<Edge> = Vec::new();
        let mut fields = Vec::new();
        let mut next_group = 0_u32;
        let mut values: HashMap<&str, Arc<str>> = HashMap::new();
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
        self.source_range(source)
            .iter()
            .filter(|edge| family.is_none_or(|wanted| edge.family() == wanted))
            .collect()
    }

    /// Edge indices whose target equals `target`.
    fn target_range(&self, target: OrbitId) -> &[u32] {
        let start = self
            .by_target
            .partition_point(|&index| self.edges[index as usize].target < target);
        let end = self
            .by_target
            .partition_point(|&index| self.edges[index as usize].target <= target);
        &self.by_target[start..end]
    }

    /// Selected or candidate edges targeting `target`.
    #[must_use]
    pub fn edges_to(&self, target: OrbitId, family: Option<&str>) -> Vec<&Edge> {
        self.target_range(target)
            .iter()
            .map(|&index| &self.edges[index as usize])
            .filter(|edge| family.is_none_or(|wanted| edge.family() == wanted))
            .collect()
    }

    /// Two-hop join `source -first-> middle -second-> target`, selected edges
    /// only. Results are deduplicated and sorted.
    #[must_use]
    pub fn join(&self, first: &str, second: &str) -> Vec<(OrbitId, OrbitId, OrbitId)> {
        let mut out = BTreeSet::new();
        for left in &self.edges {
            if left.uncertain || left.family() != first {
                continue;
            }
            let Some(source) = left.source else {
                continue;
            };
            for right in self.source_range(left.target) {
                if right.uncertain || right.family() != second {
                    continue;
                }
                out.insert((source, left.target, right.target));
            }
        }
        out.into_iter().collect()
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
            .iter()
            .find(|value| value.orbit == orbit && value.key() == key)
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
            let touches = edge.source == Some(orbit) || edge.target == orbit;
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
                            .source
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
    for orbit in index.orbits() {
        for (key, value) in [
            ("kind", orbit.kind()),
            ("scope", orbit.scope()),
            ("name", orbit.name()),
            ("file", path),
        ] {
            fields.push(FieldValue {
                orbit: orbit.id(),
                key: intern_field_key(key),
                value: intern_value(values, value),
                evidence: orbit.evidence().clone(),
            });
        }
    }
    for field in file.fields() {
        // An adapter may corroborate a structural value but not rewrite
        // it. A conflicting structural key is refused at this layer
        // rather than overriding E2 truth with E3 assertion.
        if is_structural_key(field.key())
            && !fields.iter().any(|value| {
                value.orbit() == field.target()
                    && value.key() == field.key()
                    && value.value() == field.value()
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
    for relation in index.relations() {
        unique.push(Edge {
            source: relation.source(),
            target: relation.target(),
            family: match relation.family() {
                tensor_identity::Family::Bind => intern_family(BIND),
                tensor_identity::Family::Invoke => intern_family(INVOKE),
            },
            evidence: relation.evidence().clone(),
            group: None,
            uncertain: false,
        });
    }
    for ambiguity in index.ambiguities() {
        let group = *next_group;
        *next_group = next_group.saturating_add(1);
        let source = source_orbit(index, &ambiguity.span());
        for candidate in ambiguity.candidates() {
            unique.push(Edge {
                source,
                target: *candidate,
                family: intern_family(CANDIDATE),
                evidence: Evidence::scoped(ambiguity.span()),
                group: Some(group),
                uncertain: true,
            });
        }
    }
    for binding in file.bindings() {
        unique.push(Edge {
            source: source_orbit(index, &binding.span()),
            target: binding.target(),
            family: match binding.family() {
                Some(tensor_identity::Family::Bind) => intern_family(BIND),
                Some(tensor_identity::Family::Invoke) => intern_family(INVOKE),
                None => intern_family(CANDIDATE),
            },
            evidence: binding.evidence().clone(),
            group: None,
            uncertain: binding.family().is_none(),
        });
    }
}

fn source_orbit(index: &tensor_identity::Index, span: &core::ops::Range<usize>) -> Option<OrbitId> {
    index
        .orbits()
        .iter()
        .filter(|orbit| orbit.span().start <= span.start && span.end <= orbit.span().end)
        .min_by_key(|orbit| orbit.span().end - orbit.span().start)
        .map(tensor_identity::Orbit::id)
}
