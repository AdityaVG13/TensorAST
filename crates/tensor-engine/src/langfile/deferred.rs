#[cfg(feature = "compiler")]
use super::wire::{write_action, Writer};
use super::{
    compact::Bytes,
    require,
    wire::{read_action, u16_at, u32_at, Reader},
    Result,
};
use crate::language::{Language, ERROR};
use crate::parse::deferred::{
    DecisionEdge, DecisionNode, DecisionPlan, DecisionProbe, DecisionSummary, DeferredTables,
    GroupOp, Mechanism, RecognizerStart, MAX_DECISION_REGISTERS,
};
use crate::table::Action;

#[cfg(feature = "compiler")]
pub(super) fn encode(tables: &DeferredTables) -> Vec<u8> {
    let mut w = Writer::new();
    // Compiler summary names are opaque and may be sparse. Give the wire a
    // dense, first-use namespace shared by all plans for the endpoint cache.
    let mut summaries = std::collections::BTreeMap::<u32, u32>::new();
    let plans: Vec<&DecisionPlan> = tables.plans.iter().collect();
    w.list(&plans, |w, p| {
        let (tag, lookahead) = p.summary.mechanism.to_wire_parts();
        w.u8(tag);
        w.u8(lookahead);
        w.bool(p.summary.dynamic_ties);
        w.bool(p.summary.rule_order_ties);
        w.u32(p.summary.states);
        w.list(&p.actions, |w, &a| write_action(w, a));
        w.u32(u32::from(p.recognizer.is_some()));
        w.u32(0);
        if let Some(start) = &p.recognizer {
            w.u32(start.state);
            w.u16(start.token);
            w.u16(0);
            w.list(&start.ranks, |w, rank| {
                w.bool(rank.is_some());
                w.u8(0);
                let (variable, production) = rank.unwrap_or((0, 0));
                w.u16(variable);
                w.u16(production);
                w.u16(0);
            });
        }
        w.list(&p.nodes, |w, n| {
            w.u32(n.winner.map_or(u32::MAX, u32::from));
            w.u32(0);
            w.list(&n.probes, |w, p| {
                w.u32(p.state);
                w.u16(p.cursor);
                w.u16(0);
            });
            w.list(&n.edges, |w, e| {
                w.u32(e.target);
                w.u32(e.reuse.map_or(u32::MAX, u32::from));
                match e.group {
                    GroupOp::None => {
                        w.u32(0);
                        w.u32(0);
                        w.u32(0);
                    }
                    GroupOp::Call { return_to, summary } => {
                        let next = u32::try_from(summaries.len()).unwrap_or(u32::MAX);
                        let id = *summaries.entry(summary).or_insert(next);
                        w.u32(1);
                        w.u32(return_to);
                        w.u32(id);
                    }
                    GroupOp::Return => {
                        w.u32(2);
                        w.u32(0);
                        w.u32(0);
                    }
                }
                w.list(&e.tokens, |w, &t| w.u16(t.unwrap_or(ERROR)));
                w.list(&e.cursors, |w, &c| w.u16(c));
            });
        });
    });
    w.finish()
}

/// Load cost law (full public call, load + parse, targeting sub-1 ms Post-Alpha,
/// first use included): loading proves every decision plan with ONE
/// allocation-free scan over the wire and keeps only each plan's offset; a
/// plan is materialized by [`decode_plan`] when the parser first executes it
/// (`parse::deferred::Plans`). bg-266 measured eager materialization at 13% of
/// cpp load: a `Vec` per plan, node, probe list, edge, token tuple and cursor
/// transfer, plus a `BTreeSet` per node and a `BTreeMap` per plan to validate.
///
/// Every plan refusal happens here, before the language is published
/// (untrusted input); each wire count is charged once.
pub(super) fn decode(
    mut r: Reader<'_>,
    language: &Language,
    arity: &[u16],
    storage: Bytes,
) -> Result<DeferredTables> {
    let count = r.count(24)?;
    let mut offsets = Vec::new();
    offsets
        .try_reserve_exact(count)
        .map_err(|_| r.error("table allocation failed"))?;
    let mut scratch = Scratch::default();
    for plan in 0..count {
        offsets.push(r.offset());
        scratch.plan = plan;
        scan_plan(&mut r, language, arity, &mut scratch)?;
    }
    r.align()?;
    r.finish()?;
    Ok(DeferredTables::from_wire(storage, offsets))
}

/// Materialize the plan whose record starts at absolute `offset` of the whole
/// language file `bytes`, proven by [`decode`]. Sections start 8-aligned
/// (header and section lengths are multiples of 8), so a whole-file reader
/// aligns exactly like the section reader did. No budget: the load charged
/// every count of this record once already.
pub(crate) fn decode_plan(bytes: &[u8], offset: usize) -> Result<DecisionPlan> {
    let mut r = Reader::with_budget(bytes, 0, None);
    r.take(offset)?;
    let mechanism = read_mechanism(&mut r)?;
    let dynamic_ties = r.bool()?;
    let rule_order_ties = r.bool()?;
    let states = r.u32()?;
    let actions = r.list(16, read_action)?;
    let recognizer = match read_recognizer(&mut r)? {
        None => None,
        Some((state, token)) => Some(RecognizerStart {
            state,
            token,
            ranks: r.list(8, read_rank)?,
        }),
    };
    let nodes = r.list(24, |r| {
        let (winner, probes, edges) = read_node(r)?;
        let probes = probes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|p| DecisionProbe {
                state: u32_at(p, 0),
                cursor: u16_at(p, 4),
            })
            .collect();
        let mut list = Vec::with_capacity(edges);
        for _ in 0..edges {
            let e = read_edge(r)?;
            list.push(DecisionEdge {
                tokens: u16s(e.tokens)
                    .map(|id| (id != ERROR).then_some(id))
                    .collect(),
                reuse: e.reuse,
                target: e.target,
                cursors: u16s(e.cursors).collect(),
                group: e.group,
            });
        }
        r.align()?;
        Ok(DecisionNode {
            probes,
            edges: list,
            winner,
        })
    })?;
    Ok(DecisionPlan {
        actions,
        nodes,
        recognizer,
        summary: DecisionSummary {
            mechanism,
            states,
            dynamic_ties,
            rule_order_ties,
        },
    })
}

#[derive(Default)]
struct Scratch<'a> {
    plan: usize,
    actions: Vec<Action>,
    /// Unbudgeted readers at each node record of the current plan.
    nodes: Vec<Reader<'a>>,
    labels: Vec<(&'a [u8], Option<u16>)>,
    arities: Vec<Option<usize>>,
    contexts: Vec<u8>,
    pending: Vec<usize>,
    /// Dense group-summary namespace shared by all plans: (plan that last
    /// entered the summary, its entry node). Replaces a per-plan map.
    bodies: Vec<(usize, u32)>,
}

/// `arity`: child count per production. The bulk action proof reads one u16
/// per reduce instead of a `ProductionInfo` (gdb, scala load: that lookup's
/// cache misses were most of `validate::action` here).
fn scan_plan<'a>(
    r: &mut Reader<'a>,
    language: &Language,
    arity: &[u16],
    s: &mut Scratch<'a>,
) -> Result<()> {
    let mechanism = read_mechanism(r)?;
    r.bool()?;
    r.bool()?;
    let node_states = r.u32()?;
    scan_actions(r, language, arity, &mut s.actions)?;
    if let Some(start) = read_recognizer(r)? {
        return scan_recognizer(r, mechanism, node_states, language, &s.actions, start);
    }
    require(
        !matches!(mechanism, Mechanism::Recognizers),
        "missing recognizer start",
    )?;
    scan_nodes(r, s, mechanism, node_states)?;
    propagate(s, language.table.state_count(), language.symbols.len())
}

fn scan_actions(
    r: &mut Reader<'_>,
    language: &Language,
    arity: &[u16],
    actions: &mut Vec<Action>,
) -> Result<()> {
    let states = language.table.state_count();
    actions.clear();
    let n = r.count(16)?;
    // Bulk path over the raw records (count proved they are present); the
    // first record it cannot prove valid is re-read by the exact reader below,
    // so every refusal keeps its offset and reason.
    let mut ahead = *r;
    let raw = ahead.take(16 * n)?;
    let mut proven = 0;
    for record in raw.as_chunks::<16>().0 {
        match fast_action(record, states, arity) {
            Some(action) => actions.push(action),
            None => break,
        }
        proven += 1;
    }
    r.take(16 * proven)?;
    for _ in proven..n {
        let action = read_action(r)?;
        super::validate::action(language, action, false)?;
        actions.push(action);
    }
    r.align()
}

fn scan_recognizer(
    r: &mut Reader<'_>,
    mechanism: Mechanism,
    node_states: u32,
    language: &Language,
    actions: &[Action],
    (state, token): (u32, u16),
) -> Result<()> {
    let ranks = r.count(8)?;
    require(
        matches!(mechanism, Mechanism::Recognizers) && node_states == 0,
        "invalid recognizer decision shape",
    )?;
    require(
        !actions.is_empty() && actions.len() <= MAX_DECISION_REGISTERS && ranks == actions.len(),
        "invalid recognizer action ranks",
    )?;
    require(
        (state as usize) < language.table.state_count()
            && usize::from(token) < language.symbols.len(),
        "recognizer start out of range",
    )?;
    let mut ahead = *r;
    let raw = ahead.take(8 * ranks)?;
    let mut proven = 0;
    for (record, action) in raw.as_chunks::<8>().0.iter().zip(actions) {
        if !fast_rank(record, *action) {
            break;
        }
        proven += 1;
    }
    r.take(8 * proven)?;
    for action in &actions[proven..ranks] {
        let rank = read_rank(r)?;
        require(
            match action {
                Action::Reduce { .. } => rank.is_some(),
                Action::Shift { .. } | Action::Accept => rank.is_none(),
                Action::Deferred { .. } => false,
            },
            "invalid recognizer rank binding",
        )?;
    }
    r.align()?;
    require(r.count(24)? == 0, "invalid recognizer decision shape")?;
    r.align()
}

fn record_group_call(s: &mut Scratch<'_>, group: GroupOp, target: u32) -> Result<bool> {
    if let GroupOp::Call { summary, .. } = group {
        let summary = summary as usize;
        require(summary <= s.bodies.len(), "group summary out of range")?;
        if summary == s.bodies.len() {
            s.bodies.push((s.plan, target));
        } else if s.bodies[summary].0 == s.plan {
            require(
                s.bodies[summary].1 == target,
                "group summary has inconsistent entry",
            )?;
        } else {
            s.bodies[summary] = (s.plan, target);
        }
    }
    Ok(group != GroupOp::None)
}

fn scan_nodes<'a>(
    r: &mut Reader<'a>,
    s: &mut Scratch<'a>,
    mechanism: Mechanism,
    node_states: u32,
) -> Result<()> {
    let count = r.count(24)?;
    s.nodes.clear();
    let mut grouped = false;
    for _ in 0..count {
        s.nodes.push(r.unbudgeted());
        let (_, _, edges) = read_node(r)?;
        s.labels.clear();
        let mut sorted = true;
        for _ in 0..edges {
            let e = read_edge(r)?;
            grouped |= record_group_call(s, e.group, e.target)?;
            // Raw token bytes are a bijection of the decoded tuple (ERROR = none).
            let label = (e.tokens, e.reuse);
            sorted &= s.labels.last().is_none_or(|last| *last < label);
            s.labels.push(label);
        }
        r.align()?;
        if !sorted {
            s.labels.sort_unstable();
        }
        require(
            s.labels.windows(2).all(|w| w[0] != w[1]),
            "duplicate decision edge",
        )?;
    }
    r.align()?;
    require(
        grouped == matches!(mechanism, Mechanism::BalancedGroups),
        "decision mechanism differs from group operations",
    )?;
    require(
        count > 0 && count == node_states as usize,
        "invalid decision node count",
    )?;
    require(
        !s.actions.is_empty() && s.actions.len() <= 65536,
        "invalid decision actions",
    )
}

/// Arity is propagated through the compiled graph, not through runtime
/// candidates. This also validates cycles in linear graph-size work.
/// Context bit 1: ordinary control flow; bit 2: a called summary body. Both
/// propagate without simulating an unbounded return stack.
fn propagate(s: &mut Scratch<'_>, states: usize, symbols: usize) -> Result<()> {
    let count = s.nodes.len();
    s.arities.clear();
    s.arities.resize(count, None);
    s.contexts.clear();
    s.contexts.resize(count, 0);
    s.pending.clear();
    s.pending.push(0);
    s.arities[0] = Some(1);
    s.contexts[0] = 1;
    while let Some(i) = s.pending.pop() {
        let mut node = s.nodes[i];
        let context = s.contexts[i];
        let incoming = s.arities[i].ok_or(super::LangFileError {
            offset: 0,
            reason: "missing decision arity",
        })?;
        let (winner, probes, edges) = read_node(&mut node)?;
        let probe_count = probes.len() / 8;
        if let Some(winner) = winner {
            require(
                context == 1
                    && usize::from(winner) < s.actions.len()
                    && probe_count == 0
                    && edges == 0,
                "invalid decision leaf",
            )?;
            continue;
        }
        let first_returns = edges == 1 && read_edge(&mut { node })?.group == GroupOp::Return;
        require(
            (probe_count == 1 || (probe_count == 0 && first_returns)) && edges > 0,
            "invalid factored decision node",
        )?;
        check_probes(probes, states, incoming)?;
        for _ in 0..edges {
            let e = read_edge(&mut node)?;
            propagate_edge(s, context, incoming, probe_count, symbols, &e)?;
        }
    }
    require(
        s.arities.iter().all(Option::is_some),
        "unreachable decision node",
    )
}

fn check_probes(probes: &[u8], states: usize, incoming: usize) -> Result<()> {
    for p in probes.as_chunks::<8>().0 {
        let state = u32_at(p, 0);
        let cursor = u16_at(p, 4);
        require(
            (state as usize) < states && usize::from(cursor) < incoming,
            "decision probe out of range",
        )?;
    }
    Ok(())
}

fn visit_target(
    s: &mut Scratch<'_>,
    target: usize,
    arity: usize,
    domain: u8,
    mismatch_reason: &'static str,
) -> Result<()> {
    if let Some(existing) = s.arities[target] {
        require(existing == arity, mismatch_reason)?;
    }
    if s.arities[target].is_none() || s.contexts[target] & domain != domain {
        s.arities[target] = Some(arity);
        s.contexts[target] |= domain;
        s.pending.push(target);
    }
    Ok(())
}

fn propagate_edge(
    s: &mut Scratch<'_>,
    context: u8,
    incoming: usize,
    probe_count: usize,
    symbols: usize,
    e: &Edge<'_>,
) -> Result<()> {
    let tokens = u16s(e.tokens);
    let cursors = u16s(e.cursors);
    require(
        tokens.len() == probe_count
            && tokens
                .clone()
                .all(|t| t == ERROR || usize::from(t) < symbols),
        "invalid decision token tuple",
    )?;
    require(
        e.reuse.is_none_or(|c| usize::from(c) < incoming),
        "decision reused cursor out of range",
    )?;
    let count = s.nodes.len();
    require((e.target as usize) < count, "decision target out of range")?;
    if let GroupOp::Call { return_to, .. } = e.group {
        require(
            incoming == 1
                && cursors.clone().eq([1_u16])
                && e.reuse.is_none()
                && tokens.len() == 1
                && tokens.clone().all(|t| t != ERROR)
                && (return_to as usize) < count,
            "invalid group call",
        )?;
        visit_target(
            s,
            return_to as usize,
            1,
            context,
            "invalid group return arity",
        )?;
    }
    if e.group == GroupOp::Return {
        require(
            context == 2 && incoming == 1 && cursors.clone().eq([0_u16]),
            "invalid group return",
        )?;
    }
    // Every incoming arity is some edge's transfer length (root: 1),
    // so this bounds the runtime's fixed inline cursor registers.
    require(
        cursors.len() <= MAX_DECISION_REGISTERS
            && cursors
                .clone()
                .all(|c| usize::from(c) < incoming + probe_count),
        "decision cursor transfer out of range",
    )?;
    if tokens.clone().next() == Some(ERROR) {
        require(
            e.reuse.is_none() && cursors.clone().all(|c| usize::from(c) < incoming),
            "failed decision probe used as a cursor",
        )?;
    }
    if e.group == GroupOp::Return {
        return Ok(());
    }
    let domain = if matches!(e.group, GroupOp::Call { .. }) {
        2
    } else {
        context
    };
    visit_target(
        s,
        e.target as usize,
        cursors.len(),
        domain,
        "inconsistent decision cursor arity",
    )
}

fn read_mechanism(r: &mut Reader<'_>) -> Result<Mechanism> {
    let tag = r.u8()?;
    let n = r.u8()?;
    Mechanism::from_wire_parts(tag, n).ok_or_else(|| r.error("invalid decision mechanism"))
}

/// Recognizer start `(state, token)`; its rank list follows.
fn read_recognizer(r: &mut Reader<'_>) -> Result<Option<(u32, u16)>> {
    let tag = r.u32()?;
    r.zero32()?;
    match tag {
        0 => Ok(None),
        1 => {
            let state = r.u32()?;
            let token = r.u16()?;
            r.zero16()?;
            Ok(Some((state, token)))
        }
        _ => Err(r.error("invalid recognizer presence tag")),
    }
}

/// The action record `read_action` + `validate::action(.., false)` accept,
/// or None when the exact path must decide (and refuse).
#[inline]
fn fast_action(c: &[u8], states: usize, arity: &[u16]) -> Option<Action> {
    let (tag, a, b) = (u32_at(c, 0), u32_at(c, 4), u32_at(c, 8));
    if u32_at(c, 12) != 0 {
        return None;
    }
    match tag {
        0 if b <= 1 && (a as usize) < states => Some(Action::Shift {
            state: a,
            extra: b != 0,
        }),
        1 => u16::try_from(b)
            .ok()
            .filter(|n| arity.get(a as usize) == Some(n))
            .map(|child_count| Action::Reduce {
                production: a,
                child_count,
            }),
        3 if a == 0 && b == 0 => Some(Action::Accept),
        _ => None,
    }
}

/// A rank record `read_rank` accepts and whose presence binds `action`.
#[inline]
fn fast_rank(c: &[u8], action: Action) -> bool {
    let well_formed =
        c[1] == 0 && c[6] == 0 && c[7] == 0 && (c[0] == 1 || (c[0] == 0 && c[2..6] == [0; 4]));
    well_formed
        && match action {
            Action::Reduce { .. } => c[0] == 1,
            Action::Shift { .. } | Action::Accept => c[0] == 0,
            Action::Deferred { .. } => false,
        }
}

fn read_rank(r: &mut Reader<'_>) -> Result<Option<(u16, u16)>> {
    let present = r.bool()?;
    let padding = r.u8()?;
    r.check(padding == 0, "invalid recognizer rank padding")?;
    let variable = r.u16()?;
    let production = r.u16()?;
    r.zero16()?;
    r.check(
        present || (variable == 0 && production == 0),
        "nonzero absent recognizer rank",
    )?;
    Ok(present.then_some((variable, production)))
}

/// Node head: winner, raw 8-byte probe records `(state, cursor, 0)`, and the
/// count of edges that follow.
fn read_node<'a>(r: &mut Reader<'a>) -> Result<(Option<u16>, &'a [u8], usize)> {
    let winner = optional_u16(r)?;
    r.zero32()?;
    let n = r.count(8)?;
    let probes = r.take(n * 8)?; // count proved the multiplication fits
    r.check(
        probes
            .as_chunks::<8>()
            .0
            .iter()
            .all(|p| p[6] == 0 && p[7] == 0),
        "nonzero reserved data",
    )?;
    r.align()?;
    let edges = r.count(24)?;
    Ok((winner, probes, edges))
}

struct Edge<'a> {
    target: u32,
    reuse: Option<u16>,
    group: GroupOp,
    /// Raw little-endian u16 lists.
    tokens: &'a [u8],
    cursors: &'a [u8],
}

fn read_edge<'a>(r: &mut Reader<'a>) -> Result<Edge<'a>> {
    let target = r.u32()?;
    let reuse = optional_u16(r)?;
    let tag = r.u32()?;
    let return_to = r.u32()?;
    let summary = r.u32()?;
    let group = match (tag, return_to, summary) {
        (0, 0, 0) => GroupOp::None,
        (1, return_to, summary) => GroupOp::Call { return_to, summary },
        (2, 0, 0) => GroupOp::Return,
        _ => return Err(r.error("invalid group operation")),
    };
    let tokens = raw_u16s(r)?;
    let cursors = raw_u16s(r)?;
    Ok(Edge {
        target,
        reuse,
        group,
        tokens,
        cursors,
    })
}

fn raw_u16s<'a>(r: &mut Reader<'a>) -> Result<&'a [u8]> {
    let n = r.count(2)?;
    let bytes = r.take(n * 2)?;
    r.align()?;
    Ok(bytes)
}

fn u16s(bytes: &[u8]) -> impl ExactSizeIterator<Item = u16> + Clone + '_ {
    bytes.as_chunks::<2>().0.iter().map(|b| u16_at(b, 0))
}

fn feed_recognizer(recognizer: Option<&RecognizerStart>, h: &mut super::IdentityHasher) {
    let Some(start) = recognizer else {
        h.byte(0);
        return;
    };
    h.byte(1);
    h.u32le(start.state);
    h.u16le(start.token);
    h.usizele(start.ranks.len());
    for rank in &start.ranks {
        match rank {
            None => h.byte(0),
            Some((variable, production)) => {
                h.byte(1);
                h.u16le(*variable);
                h.u16le(*production);
            }
        }
    }
}

fn feed_node(n: &DecisionNode, h: &mut super::IdentityHasher) {
    h.u16le(n.winner.unwrap_or(u16::MAX));
    h.usizele(n.probes.len());
    for probe in &n.probes {
        h.u32le(probe.state);
        h.u16le(probe.cursor);
    }
    h.usizele(n.edges.len());
    for e in &n.edges {
        h.u32le(e.target);
        h.u16le(e.reuse.unwrap_or(u16::MAX));
        match e.group {
            GroupOp::None => h.byte(0),
            GroupOp::Call { return_to, summary } => {
                h.byte(1);
                h.u32le(return_to);
                h.u32le(summary);
            }
            GroupOp::Return => h.byte(2),
        }
        h.usizele(e.tokens.len());
        for t in &e.tokens {
            h.u16le(t.unwrap_or(ERROR));
        }
        h.usizele(e.cursors.len());
        for &c in &e.cursors {
            h.u16le(c);
        }
    }
}

pub(super) fn feed_identity(tables: &DeferredTables, h: &mut super::IdentityHasher) {
    h.usizele(tables.plans.len());
    for p in &tables.plans {
        let (tag, lookahead) = p.summary.mechanism.to_wire_parts();
        h.byte(tag);
        h.byte(lookahead);
        h.u32le(p.summary.states);
        h.flag(p.summary.dynamic_ties);
        h.flag(p.summary.rule_order_ties);
        h.usizele(p.actions.len());
        for &a in &p.actions {
            super::feed_action(h, a);
        }
        feed_recognizer(p.recognizer.as_ref(), h);
        h.usizele(p.nodes.len());
        for n in &p.nodes {
            feed_node(n, h);
        }
    }
}

fn optional_u16(r: &mut Reader<'_>) -> Result<Option<u16>> {
    let n = r.u32()?;
    if n == u32::MAX {
        Ok(None)
    } else {
        u16::try_from(n)
            .map(Some)
            .map_err(|_| r.error("optional decision index overflow"))
    }
}
