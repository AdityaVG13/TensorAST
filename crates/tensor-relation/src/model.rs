//! Core relation-store data types, frozen schema identity, and string interners.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, OnceLock};
use tensor_identity::{Evidence, OrbitId};

/// Frozen relation-substrate schema version.
pub const SCHEMA_VERSION: u32 = 2;

/// Canonical schema text. Changing it changes [`SCHEMA_DIGEST`].
pub const SCHEMA: &str = "tensor-relation/2 edge=(source:orbit?,target:orbit,family:string,evidence,group:u32?,uncertain:bool) field=(orbit,key,value,evidence) absence=(family,denied:family?,scope,evidence)";

/// Frozen digest of [`SCHEMA`], checked by the test suite.
pub const SCHEMA_DIGEST: [u8; 32] = [
    0x1d, 0xf0, 0x09, 0xc0, 0x26, 0xf4, 0x46, 0x78, 0x10, 0x50, 0xf9, 0x8d, 0x93, 0x30, 0xf3, 0x5d,
    0xe9, 0xfb, 0xa7, 0xe7, 0x8a, 0x8f, 0xde, 0x87, 0x3a, 0xec, 0x63, 0x3e, 0x0e, 0x17, 0x00, 0x3e,
];

/// Recompute the frozen schema digest.
#[must_use]
pub fn schema_digest() -> [u8; 32] {
    tensor_identity::sha256(SCHEMA.as_bytes())
}

/// Family label; adding one does not change this crate.
pub type Family = Arc<str>;

/// Structural non-call reference.
pub const BIND: &str = "bind";
/// Call-role reference.
pub const INVOKE: &str = "invoke";
/// Candidate-only grouping edge; always uncertain.
pub const CANDIDATE: &str = "candidate";

/// No caller exists outside the scope.
pub const NO_EXTERNAL_CALLER: &str = "no_external_caller";
/// No path of the named family exists inside the scope.
pub const NO_PATH: &str = "no_path";
/// No mutation occurs after the scoped event.
pub const NO_MUTATION_AFTER: &str = "no_mutation_after";
/// No blocking effect exists in the scope.
pub const NO_BLOCKING_EFFECT: &str = "no_blocking_effect";
/// No public API break is observed in the scope.
pub const NO_PUBLIC_BREAK: &str = "no_public_break";

/// One shared copy per distinct field value, borrowed from the source for the
/// duration of a build or a decode.
pub(crate) fn intern_value<'a>(cache: &mut HashMap<&'a str, Arc<str>>, text: &'a str) -> Arc<str> {
    if let Some(shared) = cache.get(text) {
        return Arc::clone(shared);
    }
    let shared: Arc<str> = Arc::from(text);
    cache.insert(text, Arc::clone(&shared));
    shared
}

pub(crate) fn is_structural_key(key: &str) -> bool {
    matches!(key, "kind" | "scope" | "name" | "file")
}

pub(crate) fn intern_field_key(text: &str) -> Arc<str> {
    static KEYS: OnceLock<[Arc<str>; 4]> = OnceLock::new();
    let [kind, scope, name, file] =
        KEYS.get_or_init(|| ["kind".into(), "scope".into(), "name".into(), "file".into()]);
    match text {
        "kind" => Arc::clone(kind),
        "scope" => Arc::clone(scope),
        "name" => Arc::clone(name),
        "file" => Arc::clone(file),
        _ => Arc::from(text),
    }
}

/// Intern one of the three known families, or allocate a new one.
pub(crate) fn intern_family(text: &str) -> Family {
    static BIND_F: OnceLock<Family> = OnceLock::new();
    static INVOKE_F: OnceLock<Family> = OnceLock::new();
    static CANDIDATE_F: OnceLock<Family> = OnceLock::new();
    match text {
        BIND => Arc::clone(BIND_F.get_or_init(|| Arc::from(BIND))),
        INVOKE => Arc::clone(INVOKE_F.get_or_init(|| Arc::from(INVOKE))),
        CANDIDATE => Arc::clone(CANDIDATE_F.get_or_init(|| Arc::from(CANDIDATE))),
        _ => Arc::from(text),
    }
}

pub(crate) fn edge_key(
    edge: &Edge,
) -> (
    Option<OrbitId>,
    OrbitId,
    &str,
    Option<u32>,
    bool,
    usize,
    usize,
) {
    (
        edge.source,
        edge.target,
        edge.family.as_ref(),
        edge.group,
        edge.uncertain,
        edge.evidence.span().start,
        edge.evidence.span().end,
    )
}

/// One binary evidenced edge. `source` is absent when the reference is not
/// enclosed by a definition orbit (a file-root expression).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub(crate) source: Option<OrbitId>,
    pub(crate) target: OrbitId,
    pub(crate) family: Family,
    pub(crate) evidence: Evidence,
    pub(crate) group: Option<u32>,
    pub(crate) uncertain: bool,
}

impl Edge {
    /// Source orbit, if the reference sits inside one.
    #[must_use]
    pub const fn source(&self) -> Option<OrbitId> {
        self.source
    }

    /// Target definition orbit.
    #[must_use]
    pub const fn target(&self) -> OrbitId {
        self.target
    }

    /// Family label.
    #[must_use]
    pub fn family(&self) -> &str {
        &self.family
    }

    /// Relation span in the source file.
    #[must_use]
    pub fn span(&self) -> core::ops::Range<usize> {
        self.evidence.span()
    }

    /// Evidence attached to this edge.
    #[must_use]
    pub const fn evidence(&self) -> &Evidence {
        &self.evidence
    }

    /// Candidate group id, when this edge is one possibility rather than a
    /// selected relation.
    #[must_use]
    pub const fn group(&self) -> Option<u32> {
        self.group
    }

    /// Whether this edge is a candidate rather than a selected relation.
    #[must_use]
    pub const fn uncertain(&self) -> bool {
        self.uncertain
    }
}

/// One field value for one orbit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldValue {
    pub(crate) orbit: OrbitId,
    pub(crate) key: Arc<str>,
    pub(crate) value: Arc<str>,
    pub(crate) evidence: Evidence,
}

impl FieldValue {
    /// Build an arbitrary evidenced field value for a semantic plane.
    #[must_use]
    pub fn new(orbit: OrbitId, key: &str, value: &str, evidence: Evidence) -> Self {
        Self {
            orbit,
            key: Arc::from(key),
            value: Arc::from(value),
            evidence,
        }
    }

    /// Orbit this value describes.
    #[must_use]
    pub const fn orbit(&self) -> OrbitId {
        self.orbit
    }

    /// Field key.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Field value.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }

    /// Evidence for this value.
    #[must_use]
    pub const fn evidence(&self) -> &Evidence {
        &self.evidence
    }
}

/// The completeness scope an absence claim was declared against. A caller may
/// declare `complete` only after proving it covered the intended population;
/// this crate never upgrades a partial scope or infers global absence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub(crate) name: Box<str>,
    pub(crate) covered: BTreeSet<OrbitId>,
    pub(crate) complete: bool,
}

impl Scope {
    /// Construct an explicit scope.
    #[must_use]
    pub fn new(name: &str, covered: impl IntoIterator<Item = OrbitId>, complete: bool) -> Self {
        Self {
            name: name.into(),
            covered: covered.into_iter().collect(),
            complete,
        }
    }

    /// Scope name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Orbits the caller proved it covered.
    #[must_use]
    pub fn covered(&self) -> &BTreeSet<OrbitId> {
        &self.covered
    }

    /// Whether the caller declared this scope complete.
    #[must_use]
    pub const fn complete(&self) -> bool {
        self.complete
    }
}

/// An anti-relation: no edge of `family` exists inside `scope`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Absence {
    pub(crate) family: Family,
    pub(crate) denied: Option<Family>,
    pub(crate) scope: Scope,
    pub(crate) evidence: Evidence,
}

impl Absence {
    /// Family that is absent.
    #[must_use]
    pub fn family(&self) -> &str {
        &self.family
    }

    /// Positive edge family this absence denies, when it names one. A claim
    /// like `NO_EXTERNAL_CALLER` denies `INVOKE`; without a denied family the
    /// old family-string reading applies.
    #[must_use]
    pub fn denied(&self) -> Option<&str> {
        self.denied.as_deref()
    }

    /// Completeness scope.
    #[must_use]
    pub const fn scope(&self) -> &Scope {
        &self.scope
    }

    /// Evidence for the absence claim.
    #[must_use]
    pub const fn evidence(&self) -> &Evidence {
        &self.evidence
    }
}

/// Per-orbit evidence for one absence claim.
///
/// A global absence is not one assertion over a set: it is the conjunction of
/// per-orbit proofs. Each proof carries the orbit's four structural fields
/// (`kind`, `scope`, `name`, `file`), the claim evidence, and whether the claim
/// holds for that orbit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AbsenceProof {
    /// Covered orbit this proof is about.
    pub orbit: OrbitId,
    /// Scope name.
    pub scope: Box<str>,
    /// Evidence attached to the absence claim.
    pub evidence: Evidence,
    /// The orbit's structural fields, in canonical order.
    pub structural: Vec<FieldValue>,
    /// Whether the claim holds for this orbit.
    pub holds: bool,
}

/// Binary edges, candidate groups, field values and scoped absences.
#[derive(Clone, Debug, Default)]
pub struct RelationStore {
    pub(crate) edges: Vec<Edge>,
    pub(crate) fields: Vec<FieldValue>,
    pub(crate) absences: Vec<Absence>,
    /// Edge indices sorted by target, then family, source, group and flag.
    pub(crate) by_target: Vec<u32>,
}

impl PartialEq for RelationStore {
    fn eq(&self, other: &Self) -> bool {
        self.edges == other.edges && self.fields == other.fields && self.absences == other.absences
    }
}

impl Eq for RelationStore {}

impl RelationStore {
    /// Edges whose source equals `source`; the edge list is source-sorted.
    pub(crate) fn source_range(&self, source: OrbitId) -> &[Edge] {
        let start = self
            .edges
            .partition_point(|edge| edge.source < Some(source));
        let end = self
            .edges
            .partition_point(|edge| edge.source <= Some(source));
        &self.edges[start..end]
    }
}

pub(crate) fn target_index(edges: &[Edge]) -> Vec<u32> {
    let mut index: Vec<u32> = (0..u32::try_from(edges.len()).unwrap_or(u32::MAX)).collect();
    index.sort_by(|&a, &b| {
        let (a, b) = (&edges[a as usize], &edges[b as usize]);
        (
            a.target,
            a.family.as_ref(),
            a.source,
            a.group,
            a.uncertain,
            a.evidence.span().start,
            a.evidence.span().end,
        )
            .cmp(&(
                b.target,
                b.family.as_ref(),
                b.source,
                b.group,
                b.uncertain,
                b.evidence.span().start,
                b.evidence.span().end,
            ))
    });
    index
}
