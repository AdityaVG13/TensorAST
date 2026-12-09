//! Sufficiency planning and canonical view materialization.

use crate::types::{Edge, Field, Hologram, Lens, LensError, Mode, Module, Node, Plan, View};
use std::collections::BTreeMap;
use tensor_digest::sha256;
use tensor_identity::{Channel, Grade, OrbitId};
use tensor_index::{Definition, Workspace};
use tensor_receipt::Receipt;
use tensor_relation::{BIND, INVOKE, RelationStore};

const RULES: &[u8] = b"tensor-lens/structural/2";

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

fn edge_spec(lens: Lens) -> Option<(&'static str, bool)> {
    match lens {
        Lens::Calls => Some((INVOKE, false)),
        Lens::Dataflow => Some((BIND, false)),
        Lens::Polyglot => Some((INVOKE, true)),
        _ => None,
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
    let store = RelationStore::from_workspace(workspace);
    Ok(build_plan(lens, workspace, &store, &definitions, budget))
}

fn build_plan(
    lens: Lens,
    workspace: &Workspace,
    store: &RelationStore,
    definitions: &[Definition<'_>],
    budget: usize,
) -> Plan {
    let mut bytes: usize = definitions
        .iter()
        .map(|def| def.path.len() + def.orbit.name().len() + def.orbit.kind().len() + 24)
        .sum();
    let mut edges = 0;
    let mut fields = 0;
    let mut grade = Grade::E2;
    if let Some(filter) = field_filter(lens) {
        for definition in definitions {
            let (count, added_bytes, has_e3) = count_matching_fields(store, definition.orbit.id(), filter);
            fields += count;
            bytes += added_bytes;
            if has_e3 {
                grade = Grade::E3;
            }
        }
    }
    if let Some((family, cross_only)) = edge_spec(lens) {
        for definition in definitions {
            let (count, added_bytes, has_e3) =
                count_matching_edges(workspace, store, definition, family, cross_only);
            edges += count;
            bytes += added_bytes;
            if has_e3 {
                grade = Grade::E3;
            }
        }
    }
    Plan {
        lens,
        definitions: definitions.len(),
        nodes: definitions
            .iter()
            .map(|definition| definition.orbit.name().into())
            .collect(),
        edges,
        fields,
        minimum_budget: definitions.len(),
        sufficient: definitions.len() <= budget,
        grade,
        estimated_bytes: bytes,
        estimated_tokens: bytes / 4,
    }
}

fn count_matching_fields(
    store: &RelationStore,
    orbit: OrbitId,
    filter: FieldFilter,
) -> (usize, usize, bool) {
    let mut count = 0;
    let mut bytes = 0;
    let mut has_e3 = false;
    for field in store.fields() {
        if field.orbit() != orbit || !filter.matches(field.key()) {
            continue;
        }
        count += 1;
        has_e3 |= field.evidence().grade() == Grade::E3;
        bytes += field.key().len() + field.value().len() + 24;
    }
    (count, bytes, has_e3)
}

fn count_matching_edges(
    workspace: &Workspace,
    store: &RelationStore,
    definition: &Definition<'_>,
    family: &str,
    cross_only: bool,
) -> (usize, usize, bool) {
    let Some(file) = workspace.file(definition.path) else {
        return (0, 0, false);
    };
    let mut count = 0;
    let mut bytes = 0;
    let mut has_e3 = false;
    for edge in store.edges() {
        if edge.family() != family || edge.source() != Some(definition.orbit.id()) {
            continue;
        }
        if cross_only && orbit_language(workspace, edge.target()) == file.language() {
            continue;
        }
        count += 1;
        has_e3 |= edge.evidence().grade() == Grade::E3;
        let name = file
            .index()
            .orbits()
            .iter()
            .find(|orbit| orbit.id() == edge.target())
            .map_or("", |orbit| orbit.name());
        bytes += definition.path.len() + name.len() + 24;
    }
    (count, bytes, has_e3)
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
    let store = RelationStore::from_workspace(workspace);
    let plan = build_plan(lens, workspace, &store, &definitions, node_budget);
    if let Some(tokens) = token_budget
        && plan.estimated_tokens > tokens
    {
        return Err(LensError::TokenBudgetExceeded);
    }
    let total = plan.definitions;
    let truncated = total > node_budget;
    if truncated && mode == Mode::Exact {
        return Err(LensError::BudgetExceeded);
    }
    let included = if truncated { node_budget } else { total };
    let nodes = build_nodes(workspace, &definitions[..included]);
    let edges = edge_spec(lens).map_or_else(Vec::new, |(family, cross_only)| {
        collect_edges(workspace, &store, &nodes, family, cross_only)
    });
    let fields = field_filter(lens).map_or_else(Vec::new, |filter| {
        collect_fields(&store, &nodes, filter)
    });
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
        definitions: plan.definitions,
        edges: plan.edges,
        included,
        included_edges: edges.len(),
        fields: plan.fields,
        included_fields: fields.len(),
        estimated_bytes: plan.estimated_bytes,
        estimated_tokens: plan.estimated_tokens,
        grade,
    };
    let canonical = canonical_view_bytes(lens, name, &nodes, &edges, &fields, &modules, hologram);
    let residue = view_residue(lens, total, included, truncated);
    let frontier = workspace.fingerprint_of(
        nodes
            .iter()
            .map(|node| node.path.as_ref())
            .chain(edges.iter().map(|edge| edge.path.as_ref())),
    );
    let receipt = Receipt::new(
        frontier,
        vec![sha256(RULES)],
        grade,
        Channel::Derived,
        sha256(&canonical),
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
                .map_or("", |file| file.language())
                .into(),
            span: definition.orbit.span(),
            orbit: definition.orbit.id(),
        })
        .collect()
}

fn collect_edges(
    workspace: &Workspace,
    store: &RelationStore,
    nodes: &[Node],
    family: &str,
    cross_only: bool,
) -> Vec<Edge> {
    let mut edges = Vec::new();
    for node in nodes {
        let Some(file) = workspace.file(&node.path) else {
            continue;
        };
        for edge in store.edges() {
            if edge.family() != family || edge.source() != Some(node.orbit) {
                continue;
            }
            let target_language = orbit_language(workspace, edge.target());
            if cross_only && target_language == file.language() {
                continue;
            }
            let name = file
                .index()
                .orbits()
                .iter()
                .find(|orbit| orbit.id() == edge.target())
                .map_or("", |orbit| orbit.name());
            edges.push(Edge {
                path: node.path.clone(),
                name: name.into(),
                language: node.language.clone(),
                target_language: target_language.into(),
                target: edge.target(),
                span: edge.span(),
                corroborated: edge.evidence().grade() == Grade::E3,
            });
        }
    }
    edges.sort_by(|a, b| {
        (a.path.as_ref(), a.span.start, a.span.end, a.target).cmp(&(
            b.path.as_ref(),
            b.span.start,
            b.span.end,
            b.target,
        ))
    });
    edges
}

fn collect_fields(store: &RelationStore, nodes: &[Node], filter: FieldFilter) -> Vec<Field> {
    let mut fields = Vec::new();
    for node in nodes {
        for field in store.fields() {
            if field.orbit() != node.orbit || !filter.matches(field.key()) {
                continue;
            }
            fields.push(Field {
                orbit: field.orbit(),
                key: field.key().into(),
                value: field.value().into(),
                grade: field.evidence().grade(),
            });
        }
    }
    fields.sort_by(|a, b| {
        (a.orbit, a.key.as_ref(), a.value.as_ref()).cmp(&(
            b.orbit,
            b.key.as_ref(),
            b.value.as_ref(),
        ))
    });
    fields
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

fn push_u64(out: &mut Vec<u8>, value: usize) {
    out.extend_from_slice(&u64::try_from(value).unwrap_or(u64::MAX).to_le_bytes());
}

fn canonical_view_bytes(
    lens: Lens,
    name: &str,
    nodes: &[Node],
    edges: &[Edge],
    fields: &[Field],
    modules: &[Module],
    hologram: Hologram,
) -> Vec<u8> {
    let mut canonical = vec![match lens {
        Lens::Definitions => 0,
        Lens::Calls => 1,
        Lens::Dataflow => 2,
        Lens::Fields => 3,
        Lens::Effect => 4,
        Lens::Security => 5,
        Lens::Architecture => 6,
        Lens::Polyglot => 7,
    }];
    canonical.extend_from_slice(name.as_bytes());
    for node in nodes {
        canonical.extend_from_slice(node.path.as_bytes());
        canonical.push(0);
        canonical.extend_from_slice(node.name.as_bytes());
        canonical.push(0);
        canonical.extend_from_slice(node.kind.as_bytes());
        canonical.push(0);
        canonical.extend_from_slice(node.language.as_bytes());
        canonical.push(0);
        canonical.extend_from_slice(node.orbit.bits().to_le_bytes().as_slice());
        canonical.extend_from_slice(&node.span.start.to_le_bytes());
        canonical.extend_from_slice(&node.span.end.to_le_bytes());
    }
    for edge in edges {
        canonical.extend_from_slice(edge.path.as_bytes());
        canonical.push(0);
        canonical.extend_from_slice(edge.name.as_bytes());
        canonical.push(0);
        canonical.extend_from_slice(edge.language.as_bytes());
        canonical.push(0);
        canonical.extend_from_slice(edge.target_language.as_bytes());
        canonical.push(0);
        canonical.extend_from_slice(edge.target.bits().to_le_bytes().as_slice());
        canonical.extend_from_slice(&edge.span.start.to_le_bytes());
        canonical.extend_from_slice(&edge.span.end.to_le_bytes());
        canonical.push(u8::from(edge.corroborated));
    }
    for field in fields {
        canonical.extend_from_slice(field.orbit.bits().to_le_bytes().as_slice());
        canonical.extend_from_slice(field.key.as_bytes());
        canonical.push(0);
        canonical.extend_from_slice(field.value.as_bytes());
        canonical.push(0);
        canonical.push(field.grade.to_byte());
    }
    for module in modules {
        canonical.extend_from_slice(module.path.as_bytes());
        canonical.push(0);
        canonical.extend_from_slice(module.language.as_bytes());
        canonical.push(0);
        push_u64(&mut canonical, module.definitions);
    }
    push_u64(&mut canonical, hologram.definitions);
    push_u64(&mut canonical, hologram.edges);
    push_u64(&mut canonical, hologram.fields);
    push_u64(&mut canonical, hologram.included);
    push_u64(&mut canonical, hologram.included_edges);
    push_u64(&mut canonical, hologram.included_fields);
    push_u64(&mut canonical, hologram.estimated_bytes);
    push_u64(&mut canonical, hologram.estimated_tokens);
    canonical
}

fn view_residue(lens: Lens, total: usize, included: usize, truncated: bool) -> String {
    let mut residue = match lens {
        Lens::Fields | Lens::Effect | Lens::Security => {
            String::from("field-plane values; adapter E3 provenance retained")
        }
        Lens::Architecture => {
            String::from("file and language grouping; direct structural facts only")
        }
        Lens::Polyglot => String::from("cross-language direct calls only; no types or runtime"),
        _ => String::from("direct structural facts only; no types or runtime"),
    };
    if truncated {
        use std::fmt::Write as _;
        let _ = write!(
            residue,
            "; {} of {} definitions omitted by the node budget; exact view needs {} nodes",
            total - included,
            total,
            total
        );
    }
    residue
}

fn orbit_language(workspace: &Workspace, orbit: OrbitId) -> &str {
    workspace
        .files()
        .find_map(|(_, file)| {
            file.index()
                .orbits()
                .iter()
                .any(|entry| entry.id() == orbit)
                .then(|| file.language())
        })
        .unwrap_or("")
}
