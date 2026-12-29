//! Sufficiency planning and canonical view materialization.

use crate::types::{Edge, Field, Hologram, Lens, LensError, Mode, Module, Node, Plan, View};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use tensor_digest::{Hasher, sha256};
use tensor_identity::{Channel, Family, Grade, OrbitId};
use tensor_index::{Definition, File, Workspace};
use tensor_receipt::Receipt;

const RULES: &[u8] = b"tensor-lens/structural/2";

fn rules_digest() -> [u8; 32] {
    static DIGEST: OnceLock<[u8; 32]> = OnceLock::new();
    *DIGEST.get_or_init(|| sha256(RULES))
}

#[derive(Clone, Copy)]
enum FieldFilter {
    All,
    Key(&'static str),
}

impl FieldFilter {
    fn matches(self, key: &str) -> bool {
        match self {
            Self::All => true,
            Self::Key(wanted) => key == wanted,
        }
    }
}

fn field_filter(lens: Lens) -> Option<FieldFilter> {
    match lens {
        Lens::Fields => Some(FieldFilter::All),
        Lens::Effect => Some(FieldFilter::Key("effect")),
        Lens::Security => Some(FieldFilter::Key("trust")),
        _ => None,
    }
}

fn edge_spec(lens: Lens) -> Option<(Family, bool)> {
    match lens {
        Lens::Calls => Some((Family::Invoke, false)),
        Lens::Dataflow => Some((Family::Bind, false)),
        Lens::Polyglot => Some((Family::Invoke, true)),
        _ => None,
    }
}

fn is_structural_key(key: &str) -> bool {
    matches!(key, "kind" | "scope" | "name" | "file")
}

fn enclosing_orbit(index: &tensor_identity::Index, span: &core::ops::Range<usize>) -> Option<OrbitId> {
    index
        .orbits()
        .iter()
        .filter(|orbit| orbit.span().start <= span.start && span.end <= orbit.span().end)
        .min_by_key(|orbit| orbit.span().end - orbit.span().start)
        .map(tensor_identity::Orbit::id)
}

fn target_name_and_language<'a>(
    workspace: &'a Workspace,
    file: &'a File,
    target: OrbitId,
) -> (&'a str, &'a str) {
    if let Some(orbit) = file
        .index()
        .orbits()
        .iter()
        .find(|orbit| orbit.id() == target)
    {
        return (orbit.name(), file.language());
    }
    let language = workspace
        .files()
        .find_map(|(_, other)| {
            other
                .index()
                .orbits()
                .iter()
                .any(|entry| entry.id() == target)
                .then(|| other.language())
        })
        .unwrap_or("");
    ("", language)
}

#[derive(Clone, Copy)]
struct RawEdge {
    target: OrbitId,
    start: usize,
    end: usize,
    corroborated: bool,
}

fn dedup_raw_edges(out: &mut Vec<RawEdge>) {
    if out.len() > 1 {
        out.sort_by_key(|a| (a.target, a.start, a.end));
        out.reverse();
        out.dedup_by(|a, b| a.target == b.target && a.start == b.start && a.end == b.end);
        out.reverse();
    }
}

fn collect_definition_raw_edges(
    file: &File,
    source_orbit: &tensor_identity::Orbit,
    family: Family,
    out: &mut Vec<RawEdge>,
) {
    out.clear();
    let index = file.index();
    let source_id = source_orbit.id();
    let def_span = source_orbit.span();
    for relation in index.relations() {
        if relation.source() == Some(source_id) && relation.family() == family {
            let span = relation.evidence().span();
            out.push(RawEdge {
                target: relation.target(),
                start: span.start,
                end: span.end,
                corroborated: relation.evidence().grade() == Grade::E3,
            });
        }
    }
    for binding in file.bindings() {
        if binding.family() != Some(family) {
            continue;
        }
        let bspan = binding.span();
        if def_span.start <= bspan.start
            && bspan.end <= def_span.end
            && enclosing_orbit(index, &bspan) == Some(source_id)
        {
            let span = binding.evidence().span();
            out.push(RawEdge {
                target: binding.target(),
                start: span.start,
                end: span.end,
                corroborated: binding.evidence().grade() == Grade::E3,
            });
        }
    }
    dedup_raw_edges(out);
}

fn collect_definition_fields<'a>(
    definition: &Definition<'a>,
    file: &'a File,
    filter: FieldFilter,
    out: &mut Vec<(&'a str, &'a str, Grade)>,
) {
    out.clear();
    let orbit = definition.orbit;
    let id = orbit.id();
    let structural_grade = orbit.evidence().grade();
    for (key, value) in [
        ("kind", orbit.kind()),
        ("scope", orbit.scope()),
        ("name", orbit.name()),
        ("file", definition.path),
    ] {
        if filter.matches(key) {
            out.push((key, value, structural_grade));
        }
    }
    for field in file.fields() {
        if field.target() != id || !filter.matches(field.key()) {
            continue;
        }
        if is_structural_key(field.key()) {
            let matches_structural = match field.key() {
                "kind" => orbit.kind() == field.value(),
                "scope" => orbit.scope() == field.value(),
                "name" => orbit.name() == field.value(),
                "file" => definition.path == field.value(),
                _ => false,
            };
            if !matches_structural {
                continue;
            }
        }
        out.push((field.key(), field.value(), field.evidence().grade()));
    }
    if out.len() > 1 {
        out.sort_unstable_by(|a, b| {
            (a.0, core::cmp::Reverse(a.2), a.1).cmp(&(b.0, core::cmp::Reverse(b.2), b.1))
        });
        out.dedup_by(|a, b| a.0 == b.0);
    }
}

pub(crate) fn plan_lens(
    lens: Lens,
    workspace: &Workspace,
    name: &str,
    budget: usize,
) -> Result<Plan, LensError> {
    let definitions = workspace.definitions(name);
    if definitions.is_empty() {
        return Err(LensError::MissingName);
    }
    let summary = summarize_plan(lens, workspace, &definitions);
    Ok(Plan {
        lens,
        definitions: definitions.len(),
        nodes: definitions
            .iter()
            .map(|definition| definition.orbit.name().into())
            .collect(),
        edges: summary.edges,
        fields: summary.fields,
        minimum_budget: definitions.len(),
        sufficient: definitions.len() <= budget,
        grade: summary.grade,
        estimated_bytes: summary.bytes,
        estimated_tokens: summary.bytes / 4,
    })
}

#[derive(Clone, Copy)]
struct PlanSummary {
    edges: usize,
    fields: usize,
    bytes: usize,
    grade: Grade,
}

fn summarize_plan(lens: Lens, workspace: &Workspace, definitions: &[Definition<'_>]) -> PlanSummary {
    let mut bytes: usize = definitions
        .iter()
        .map(|def| def.path.len() + def.orbit.name().len() + def.orbit.kind().len() + 24)
        .sum();
    let mut edges = 0;
    let mut fields = 0;
    let mut grade = Grade::E2;
    if let Some(filter) = field_filter(lens) {
        let mut buf = Vec::new();
        for definition in definitions {
            let Some(file) = workspace.file(definition.path) else {
                continue;
            };
            collect_definition_fields(definition, file, filter, &mut buf);
            for &(key, value, field_grade) in &buf {
                fields += 1;
                bytes += key.len() + value.len() + 24;
                if field_grade == Grade::E3 {
                    grade = Grade::E3;
                }
            }
        }
    }
    if let Some((family, cross_only)) = edge_spec(lens) {
        let mut raw_edges = Vec::new();
        for definition in definitions {
            let Some(file) = workspace.file(definition.path) else {
                continue;
            };
            collect_definition_raw_edges(file, definition.orbit, family, &mut raw_edges);
            for raw in &raw_edges {
                let (target_name, target_language) =
                    target_name_and_language(workspace, file, raw.target);
                if cross_only && target_language == file.language() {
                    continue;
                }
                edges += 1;
                bytes += definition.path.len() + target_name.len() + 24;
                if raw.corroborated {
                    grade = Grade::E3;
                }
            }
        }
    }
    PlanSummary {
        edges,
        fields,
        bytes,
        grade,
    }
}

fn materialize_edges(
    workspace: &Workspace,
    definitions: &[Definition<'_>],
    included: usize,
    family: Family,
    cross_only: bool,
) -> (Vec<Edge>, usize, usize) {
    let mut edges = Vec::new();
    let mut plan_edges = 0;
    let mut plan_bytes = 0;
    let mut raw_edges = Vec::new();
    for (idx, definition) in definitions.iter().enumerate() {
        let Some(file) = workspace.file(definition.path) else {
            continue;
        };
        collect_definition_raw_edges(file, definition.orbit, family, &mut raw_edges);
        let include_node = idx < included;
        let file_language = file.language();
        for raw in &raw_edges {
            let (target_name, target_language) =
                target_name_and_language(workspace, file, raw.target);
            if cross_only && target_language == file_language {
                continue;
            }
            plan_edges += 1;
            plan_bytes += definition.path.len() + target_name.len() + 24;
            if include_node {
                edges.push(Edge {
                    path: definition.path.into(),
                    name: target_name.into(),
                    language: file_language.into(),
                    target_language: target_language.into(),
                    target: raw.target,
                    span: raw.start..raw.end,
                    corroborated: raw.corroborated,
                });
            }
        }
    }
    if edges.len() > 1 {
        edges.sort_by(|a, b| {
            (a.path.as_ref(), a.span.start, a.span.end, a.target).cmp(&(
                b.path.as_ref(),
                b.span.start,
                b.span.end,
                b.target,
            ))
        });
    }
    (edges, plan_edges, plan_bytes)
}

fn materialize_fields(
    workspace: &Workspace,
    definitions: &[Definition<'_>],
    included: usize,
    filter: FieldFilter,
) -> (Vec<Field>, usize, usize) {
    let mut fields = Vec::new();
    let mut plan_fields = 0;
    let mut plan_bytes = 0;
    let mut buf = Vec::new();
    for (idx, definition) in definitions.iter().enumerate() {
        let Some(file) = workspace.file(definition.path) else {
            continue;
        };
        collect_definition_fields(definition, file, filter, &mut buf);
        let include_node = idx < included;
        let orbit_id = definition.orbit.id();
        for &(key, value, field_grade) in &buf {
            plan_fields += 1;
            plan_bytes += key.len() + value.len() + 24;
            if include_node {
                fields.push(Field {
                    orbit: orbit_id,
                    key: key.into(),
                    value: value.into(),
                    grade: field_grade,
                });
            }
        }
    }
    if fields.len() > 1 {
        fields.sort_unstable_by(|a, b| {
            (a.orbit, a.key.as_ref(), a.value.as_ref()).cmp(&(
                b.orbit,
                b.key.as_ref(),
                b.value.as_ref(),
            ))
        });
    }
    (fields, plan_fields, plan_bytes)
}

pub(crate) fn materialize_lens(
    lens: Lens,
    workspace: &Workspace,
    name: &str,
    node_budget: usize,
    token_budget: Option<usize>,
    mode: Mode,
) -> Result<View, LensError> {
    let definitions = workspace.definitions(name);
    if definitions.is_empty() {
        return Err(LensError::MissingName);
    }
    let total = definitions.len();
    let truncated = total > node_budget;
    if let Some(tokens) = token_budget {
        let summary = summarize_plan(lens, workspace, &definitions);
        if summary.bytes / 4 > tokens {
            return Err(LensError::TokenBudgetExceeded);
        }
    }
    if truncated && mode == Mode::Exact {
        return Err(LensError::BudgetExceeded);
    }
    let included = if truncated { node_budget } else { total };

    let mut plan_bytes: usize = definitions
        .iter()
        .map(|def| def.path.len() + def.orbit.name().len() + def.orbit.kind().len() + 24)
        .sum();
    let (edges, plan_edges, edge_bytes) = match edge_spec(lens) {
        Some((family, cross_only)) => {
            materialize_edges(workspace, &definitions, included, family, cross_only)
        }
        None => (Vec::new(), 0, 0),
    };
    plan_bytes += edge_bytes;
    let (fields, plan_fields, field_bytes) = match field_filter(lens) {
        Some(filter) => materialize_fields(workspace, &definitions, included, filter),
        None => (Vec::new(), 0, 0),
    };
    plan_bytes += field_bytes;

    let estimated_tokens = plan_bytes / 4;

    let nodes = build_nodes(workspace, &definitions[..included]);
    let modules = if matches!(lens, Lens::Architecture | Lens::Polyglot) {
        collect_modules(&nodes)
    } else {
        Vec::new()
    };
    let grade = if edges.iter().any(|edge| edge.corroborated)
        || fields.iter().any(|field| field.grade == Grade::E3)
    {
        Grade::E3
    } else {
        Grade::E2
    };
    let hologram = Hologram {
        definitions: total,
        edges: plan_edges,
        included,
        included_edges: edges.len(),
        fields: plan_fields,
        included_fields: fields.len(),
        estimated_bytes: plan_bytes,
        estimated_tokens,
        grade,
    };
    let result_digest =
        canonical_view_digest(lens, name, &nodes, &edges, &fields, &modules, hologram);
    let residue = view_residue(lens, total, included, truncated);
    let frontier = workspace.fingerprint_of(
        nodes
            .iter()
            .map(|node| node.path.as_ref())
            .chain(edges.iter().map(|edge| edge.path.as_ref())),
    );
    let receipt = Receipt::new(
        frontier,
        vec![rules_digest()],
        grade,
        Channel::Derived,
        result_digest,
        &residue,
    );
    Ok(View {
        lens,
        nodes,
        edges,
        fields,
        modules,
        receipt,
        hologram,
    })
}

fn build_nodes(workspace: &Workspace, definitions: &[Definition<'_>]) -> Vec<Node> {
    definitions
        .iter()
        .map(|definition| Node {
            path: definition.path.into(),
            name: definition.orbit.name().into(),
            kind: definition.orbit.kind().into(),
            language: workspace
                .file(definition.path)
                .map_or("", File::language)
                .into(),
            span: definition.orbit.span(),
            orbit: definition.orbit.id(),
        })
        .collect()
}

fn collect_modules(nodes: &[Node]) -> Vec<Module> {
    let mut counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for node in nodes {
        *counts
            .entry((node.path.as_ref(), node.language.as_ref()))
            .or_default() += 1;
    }
    counts
        .into_iter()
        .map(|((path, language), definitions)| Module {
            path: path.into(),
            language: language.into(),
            definitions,
        })
        .collect()
}

fn hash_u64(h: &mut Hasher, value: usize) {
    h.update(&u64::try_from(value).unwrap_or(u64::MAX).to_le_bytes());
}

fn canonical_view_digest(
    lens: Lens,
    name: &str,
    nodes: &[Node],
    edges: &[Edge],
    fields: &[Field],
    modules: &[Module],
    hologram: Hologram,
) -> [u8; 32] {
    let mut h = Hasher::new();
    h.update(&[match lens {
        Lens::Definitions => 0,
        Lens::Calls => 1,
        Lens::Dataflow => 2,
        Lens::Fields => 3,
        Lens::Effect => 4,
        Lens::Security => 5,
        Lens::Architecture => 6,
        Lens::Polyglot => 7,
    }]);
    h.update(name.as_bytes());
    for node in nodes {
        h.update(node.path.as_bytes());
        h.update(&[0]);
        h.update(node.name.as_bytes());
        h.update(&[0]);
        h.update(node.kind.as_bytes());
        h.update(&[0]);
        h.update(node.language.as_bytes());
        h.update(&[0]);
        h.update(&node.orbit.bits().to_le_bytes());
        h.update(&node.span.start.to_le_bytes());
        h.update(&node.span.end.to_le_bytes());
    }
    for edge in edges {
        h.update(edge.path.as_bytes());
        h.update(&[0]);
        h.update(edge.name.as_bytes());
        h.update(&[0]);
        h.update(edge.language.as_bytes());
        h.update(&[0]);
        h.update(edge.target_language.as_bytes());
        h.update(&[0]);
        h.update(&edge.target.bits().to_le_bytes());
        h.update(&edge.span.start.to_le_bytes());
        h.update(&edge.span.end.to_le_bytes());
        h.update(&[u8::from(edge.corroborated)]);
    }
    for field in fields {
        h.update(&field.orbit.bits().to_le_bytes());
        h.update(field.key.as_bytes());
        h.update(&[0]);
        h.update(field.value.as_bytes());
        h.update(&[0]);
        h.update(&[field.grade.to_byte()]);
    }
    for module in modules {
        h.update(module.path.as_bytes());
        h.update(&[0]);
        h.update(module.language.as_bytes());
        h.update(&[0]);
        hash_u64(&mut h, module.definitions);
    }
    hash_u64(&mut h, hologram.definitions);
    hash_u64(&mut h, hologram.edges);
    hash_u64(&mut h, hologram.fields);
    hash_u64(&mut h, hologram.included);
    hash_u64(&mut h, hologram.included_edges);
    hash_u64(&mut h, hologram.included_fields);
    hash_u64(&mut h, hologram.estimated_bytes);
    hash_u64(&mut h, hologram.estimated_tokens);
    h.finish()
}

fn view_residue(lens: Lens, total: usize, included: usize, truncated: bool) -> Cow<'static, str> {
    use std::fmt::Write as _;
    let base = match lens {
        Lens::Fields | Lens::Effect | Lens::Security => {
            "field-plane values; adapter E3 provenance retained"
        }
        Lens::Architecture => "file and language grouping; direct structural facts only",
        Lens::Polyglot => "cross-language direct calls only; no types or runtime",
        _ => "direct structural facts only; no types or runtime",
    };
    if !truncated {
        return Cow::Borrowed(base);
    }
    let mut residue = String::with_capacity(base.len() + 80);
    residue.push_str(base);
    let _ = write!(
        residue,
        "; {} of {} definitions omitted by the node budget; exact view needs {} nodes",
        total - included,
        total,
        total
    );
    Cow::Owned(residue)
}
