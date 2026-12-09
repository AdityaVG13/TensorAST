//! A factored product of candidate lexer streams. Each micro-node reads one
//! mode; its edge records one component of the token tuple. Cursor transfers and
//! equality cases are compiled, so different-length tokens never force a union
//! lexer or runtime candidate parser.

use super::{
    Analysis, BTreeMap, BTreeSet, Config, DecisionSummary, Edge, LrAction, MAX_CONFIGS,
    MAX_DECISION_REGISTERS, MAX_NODES, Machine, Mechanism, Node, Refusal, Sequence, Slot, Stack,
    Sym, Ties, VecDeque, balanced, callers, version_law, versions,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    configs: Vec<Config>,
}

fn canonicalize(
    key: &mut Key,
    ties: &mut Ties,
    analysis: &Analysis<'_>,
) -> Result<Vec<u16>, Refusal> {
    let condensed = !key.configs.iter().any(|c| c.pending);
    if condensed {
        for c in &mut key.configs {
            c.pending = true;
        }
    }
    callers::factor(analysis, &mut key.configs)?;
    ties.normalize(&mut key.configs, analysis)?;
    join_shared_tops(&mut key.configs, analysis)?;
    for c in &mut key.configs {
        analysis.restart_trail(c);
    }
    // A round boundary densifies version slots to `[0, rank]`, keeping the
    // product finite. Condensing after a shift moves a version with higher
    // accumulated dynamic precedence before the others, otherwise the order
    // stays (`versions`). Swift `let s = n.r(0) { p }`: at `{` the nested
    // reading (`call_expression` +1 already reduced) was version 2 behind
    // the flat call (shift, version 0); after `condense` it is logged as
    // version 0 and wins the final equal-precedence condense.
    // Readings standing on one equivalent top (merged into one stack node by
    // this condense) are ONE version: it moves by its best score and its
    // members keep their order. Swift statement `r(0) { a }`: flat call
    // (shift, score 0) and nested call (+1) both shift `{` into one state;
    // the oracle condenses them with no reorder and the flat call wins the
    // final equal-precedence condense (`let s = n.r(0) { p }` above shifts
    // `{` into two different states and keeps the nested call).
    let n = key.configs.len();
    analysis.spend(n.saturating_mul(n))?;
    analysis.retain::<(i64, Vec<Slot>)>(n.saturating_mul(2))?;
    let merged = |a: &Config, b: &Config| {
        !a.accepted
            && !b.accepted
            && a.domain == b.domain
            && a.cursor == b.cursor
            && a.pending == b.pending
            && analysis.class(a.stack.top()) == analysis.class(b.stack.top())
    };
    let ranked = key
        .configs
        .iter()
        .map(|c| {
            let best = key
                .configs
                .iter()
                .filter(|o| merged(c, o))
                .map(|o| o.score)
                .fold(c.score, i64::max);
            (std::cmp::Reverse(best), c.slot.clone())
        })
        .collect::<Vec<_>>();
    let ranks = version_law::densify(&ranked).ok_or("too many parse versions")?;
    for (c, rank) in key.configs.iter_mut().zip(ranks) {
        c.slot = vec![0, rank];
    }
    if condensed && key.configs.len() > version_law::MAX_VERSIONS {
        condense_capacity(&mut key.configs, analysis)?;
    }
    analysis.retain::<u16>(key.configs.len().saturating_mul(2))?;
    let used = key
        .configs
        .iter()
        .map(|c| c.cursor)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    if used.len() > MAX_DECISION_REGISTERS {
        return Err(Refusal::bound(format!(
            "candidate lexer product exceeds {MAX_DECISION_REGISTERS} cursor registers"
        )));
    }
    for config in &mut key.configs {
        config.cursor = u16::try_from(
            used.binary_search(&config.cursor)
                .map_err(|_| "missing cursor during canonicalization")?,
        )
        .map_err(|_| "too many decision cursor registers")?;
    }

    key.configs.sort();
    Ok(used)
}

fn condense_capacity(configs: &mut Vec<Config>, analysis: &Analysis<'_>) -> Result<(), Refusal> {
    type Room = [Option<(Slot, (u16, u32, bool))>; version_law::MAX_VERSIONS];
    let n = configs.len();
    analysis.spend(n.saturating_mul(n).saturating_mul(6))?;
    analysis.retain::<(u32, Room)>(n)?;
    let mut domains = BTreeMap::new();
    // Factoring has exposed equal caller depths. Mutually exclusive callers
    // own separate frontiers; merged readings spend only one room entry.
    for config in configs.iter() {
        domains.entry(config.domain).or_insert_with(|| {
            version_law::retained_groups(configs.iter().filter(|c| c.domain == config.domain).map(
                |c| {
                    (
                        c.slot[1],
                        (c.cursor, analysis.class(c.stack.top()), c.accepted),
                    )
                },
            ))
        });
    }
    configs.retain(|c| {
        domains[&c.domain]
            .iter()
            .flatten()
            .any(|v| v.1 == (c.cursor, analysis.class(c.stack.top()), c.accepted))
    });
    Ok(())
}

// Shared stack top = one version (GSS merge). Surviving readings with
// DIFFERENT stacks (identical ones were merged by `normalize`) that stand on
// one reference-equivalent top state at one position join one merged-version
// group for good; their later meeting compares subtrees (`Ties::normalize`).
// Evidence (oracle `--log`): dart `return (x) => f(y);` -- the body reading
// and the closure-ending reading both shift `(` into the `args` state and
// condense; they meet again after `;` and the oracle compares, keeping
// `call_expression(function_expression, arguments)` (rule 113 before 131);
// scratch /tmp/ta-dart/clo2 (`[_unary, call]`, input `return (x) => f(y);`)
// gives `call(fn, args)` on the reference CLI. Kotlin `val p = P<Int> { it }`:
// the binary and call readings shift `{` into one state (condense), and the
// accept-time comparison keeps `binary_expression` (rule 77 before
// `call_expression` 84). Readings that first meet with identical stacks are
// untouched: they still keep the earlier version (`dcl=choice(ctor,fsig)`).
fn join_shared_tops(configs: &mut [Config], analysis: &Analysis<'_>) -> Result<(), Refusal> {
    let n = configs.len();
    loop {
        analysis.spend(n.saturating_mul(n))?;
        let mut merge = None;
        'find: for a in configs.iter() {
            for b in configs.iter() {
                if a.joined < b.joined
                    && !a.accepted
                    && !b.accepted
                    && a.domain == b.domain
                    && a.cursor == b.cursor
                    && a.pending == b.pending
                    && analysis.class(a.stack.top()) == analysis.class(b.stack.top())
                {
                    merge = Some((b.joined, a.joined));
                    break 'find;
                }
            }
        }
        let Some((from, to)) = merge else {
            break;
        };
        for c in configs.iter_mut().filter(|c| c.joined == from) {
            c.joined = to;
        }
    }
    // Densify (finite product keys), preserving group order.
    analysis.retain::<u16>(n)?;
    let mut groups = configs.iter().map(|c| c.joined).collect::<Vec<_>>();
    groups.sort_unstable();
    groups.dedup();
    for c in configs.iter_mut() {
        let rank = groups.binary_search(&c.joined).unwrap_or(groups.len());
        c.joined = u16::try_from(rank).unwrap_or(u16::MAX);
    }
    Ok(())
}

fn intern(
    key: Key,
    keys: &mut BTreeMap<Key, u32>,
    work: &mut VecDeque<Key>,
    analysis: &Analysis<'_>,
) -> Result<u32, Refusal> {
    if let Some(&id) = keys.get(&key) {
        return Ok(id);
    }
    if keys.len() >= MAX_NODES {
        return Err(Refusal::bound(format!(
            "combined continuation DFA exceeds {MAX_NODES} states; bracket/cover/delayed-grouping proof needed"
        )));
    }
    let id = u32::try_from(keys.len()).map_err(|_| "decision state index overflow")?;
    analysis.copy_configs(&key.configs)?;
    analysis.retain::<(Key, u32)>(1)?;
    analysis.retain::<Key>(1)?;
    keys.insert(key.clone(), id);
    work.push_back(key);
    Ok(id)
}

type Seeds = (Vec<Config>, Vec<u16>);

/// One seeded continuation set per conflict action, closed over the cell's
/// own lookahead, plus the reference parse-version order of those actions
/// (`versions::order`). Shared by the finite product and the recognizer
/// fallback, so both mechanisms rank equal-score readings identically.
fn seed(
    analysis: &Analysis<'_>,
    state: u32,
    current: Sym,
    actions: &[LrAction],
    configured: bool,
) -> Result<Seeds, Refusal> {
    let mut ranks = Vec::new();
    let mut configs = Vec::new();
    let mut waiting = Vec::new();
    let mut visits = Vec::new();
    let rules = actions
        .iter()
        .map(|&a| match a {
            LrAction::Reduce { production } => analysis
                .production(production)
                .map(|(r, _)| Some(r.variable)),
            _ => Ok(None),
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (origin, &action) in actions.iter().enumerate() {
        analysis.retain::<Option<(usize, u16, u16)>>(1)?;
        analysis.retain::<Vec<Config>>(3)?;
        let origin = u16::try_from(origin).map_err(|_| "too many actions in conflict cell")?;
        ranks.push(if let LrAction::Reduce { production } = action {
            let (r, p) = analysis.production(production)?;
            Some((p.steps.len(), r.variable, r.index))
        } else {
            None
        });
        let seed = Config {
            origin,
            order: Some(Sequence::default()),
            domain: 0,
            stack: Stack {
                base: state,
                tail: Sequence::default(),
                history: Sequence::default(),
            },
            score: 0,
            forest: Some(0),
            accepted: false,
            cursor: 0,
            pending: true,
            lookahead: None,
            trail: 0,
            // Base rank placeholder, replaced by the version below.
            slot: vec![0, Slot::from(origin)],
            // Each action is its own version until its top is shared.
            joined: origin,
            walk: Sequence::default(),
        };
        let (next, consumed) = analysis.act(&seed, action, current)?;
        let mut waits = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let next = if consumed {
            next
        } else {
            analysis.retain::<u32>(next.len())?;
            waits.extend(next.iter().map(|c| analysis.class(c.stack.top())));
            if configured {
                analysis.advance_traced(&next, current, Some(&mut visited))?
            } else {
                // Version order only: the visits, not the continuations, and
                // only when this chain can reduce a sibling's rule at all.
                let none = BTreeSet::new();
                let chain = match rules[usize::from(origin)] {
                    Some(rule) => analysis.chain_rules(rule),
                    None => &none,
                };
                let hosts = (0..rules.len())
                    .filter(|&i| i != usize::from(origin))
                    .filter_map(|i| rules[i])
                    .collect::<BTreeSet<_>>();
                if !chain.is_disjoint(&hosts) {
                    visited = analysis.visits(&next, current, &hosts)?;
                }
                Vec::new()
            }
        };
        analysis.retain::<BTreeSet<u32>>(2)?;
        waiting.push(waits);
        visits.push(visited);
        analysis.retain::<Config>(next.len())?;
        configs.extend(next);
    }
    let versions = versions::order(actions, &ranks, &waiting, &visits);
    // Every slot rests on its origin's root slot `[0, version]`: index
    // `slot[0] + 1` in the prefix-free encoding of `version_law::spawned`.
    for c in &mut configs {
        let base = c.slot.first().map_or(1, |&first| first as usize + 1);
        if let (Some(entry), Some(&version)) =
            (c.slot.get_mut(base), versions.get(usize::from(c.origin)))
        {
            *entry = Slot::from(version);
        }
    }
    Ok((configs, versions))
}

/// Reference parse-version rank per conflict action (0 = earliest).
pub(super) fn version_order(
    analysis: &Analysis<'_>,
    state: u32,
    current: Sym,
    actions: &[LrAction],
) -> Result<Vec<u16>, Refusal> {
    seed(analysis, state, current, actions, false).map(|(_, versions)| versions)
}

struct RoundGroup {
    cursor: u16,
    alphabet: BTreeSet<Sym>,
    reserved: Vec<Sym>,
    group: Vec<Config>,
    keep: Vec<Config>,
    output: u16,
}

pub(super) fn compile(
    analysis: &Analysis<'_>,
    state: u32,
    current: Sym,
    actions: &[LrAction],
) -> Result<Machine, Refusal> {
    let (configs, versions) = seed(analysis, state, current, actions, true)?;
    let mut ties = Ties {
        dynamic: false,
        rule_order: false,
    };
    let mut root = Key { configs };
    // Seeding already closed the conflict's held token. Its first boundary
    // spends version room before any later token can distinguish the paths.
    for config in &mut root.configs {
        config.pending = false;
    }
    canonicalize(&mut root, &mut ties, analysis)?;
    if root.configs.is_empty() {
        return Err("no viable continuation of any declared action".into());
    }
    analysis.copy_configs(&root.configs)?;
    analysis.retain::<(Key, u32)>(1)?;
    analysis.retain::<Key>(1)?;
    let mut keys = BTreeMap::from([(root.clone(), 0u32)]);
    let mut work = VecDeque::from([root]);
    let mut nodes = Vec::new();
    while let Some(key) = work.pop_front() {
        analysis.retain::<Node>(1)?;
        if key.configs.len() > MAX_CONFIGS {
            return Err(Refusal::bound(format!(
                "continuation subset exceeds {MAX_CONFIGS} configurations"
            )));
        }
        let origin = key.configs[0].origin;
        if key.configs.iter().all(|c| c.origin == origin) {
            nodes.push(winner_node(origin));
            continue;
        }
        if key.configs.iter().all(|c| c.accepted) {
            nodes.push(compile_accepted_leaf(&key.configs, &mut ties, analysis)?);
            continue;
        }
        let round = split_round_group(&key.configs, analysis)?;
        let edges = build_round_edges(&round, &mut ties, &mut keys, &mut work, analysis)?;
        analysis.retain::<Sym>(round.alphabet.len() + round.reserved.len())?;
        nodes.push(Node {
            alphabet: round.alphabet.into_iter().collect(),
            reserved: round.reserved,
            cursor: round.cursor,
            edges,
            winner: None,
        });
    }
    reject_stationary_cycles(analysis, state, &nodes)?;
    let bounded = bounded_rounds(&nodes, analysis)?;
    let grouped = analysis.groups.borrow().append(&mut nodes, analysis)?;
    let mechanism = classify_mechanism(&nodes, grouped, bounded, &ties);
    Ok(Machine {
        summary: DecisionSummary {
            mechanism,
            states: u32::try_from(nodes.len()).map_err(|_| "decision state count overflow")?,
            dynamic_ties: ties.dynamic,
            rule_order_ties: ties.rule_order,
        },
        nodes,
        versions,
    })
}

fn winner_node(origin: u16) -> Node {
    Node {
        alphabet: Vec::new(),
        reserved: Vec::new(),
        cursor: 0,
        edges: Vec::new(),
        winner: Some(origin),
    }
}

fn compile_accepted_leaf(
    configs: &[Config],
    ties: &mut Ties,
    analysis: &Analysis<'_>,
) -> Result<Node, Refusal> {
    // At EOF no scanner continuation remains. Histories still constrain
    // the actual caller; only identical histories may be tie-pruned.
    analysis.retain::<Config>(configs.len())?;
    let mut finished = configs.to_vec();
    for c in &mut finished {
        c.cursor = 0;
        c.pending = true;
    }
    ties.normalize(&mut finished, analysis)?;
    if finished.iter().all(|c| c.origin == finished[0].origin) {
        return Ok(winner_node(finished[0].origin));
    }
    let mut domains = BTreeMap::new();
    analysis.retain::<(u32, u16)>(finished.len())?;
    let caller_dependent = finished.iter().all(|c| {
        let origin = domains.entry(c.domain).or_insert(c.origin);
        *origin == c.origin
    });
    if caller_dependent {
        // Each caller domain has a proved winner, but they disagree.
        // Comparing their scores would prune a valid caller. Defer to
        // the exact caller instead; never cache this as a family-wide
        // failed construction strategy or invent mixed-action ordering.
        return Err(Refusal::CallerContext);
    }
    Err(Refusal::MixedTie)
}

fn split_round_group(
    configs: &[Config],
    analysis: &Analysis<'_>,
) -> Result<RoundGroup, Refusal> {
    let selected = configs
        .iter()
        .find(|c| c.pending)
        .ok_or("decision round has no pending mode")?;
    let cursor = selected.cursor;
    // Contextual modes stay separate. A proved literal-only alphabet has
    // no competing tokenization or contextual extra and shares one probe.
    let selected_mode = analysis.mode_id(selected)?;
    let mut alphabet = BTreeSet::new();
    if analysis.atomic_modes {
        for c in configs.iter().filter(|c| c.pending && c.cursor == cursor) {
            let own = analysis.alphabet(c)?;
            analysis.retain::<Sym>(own.len())?;
            alphabet.extend(own.iter().copied());
        }
    } else {
        let own = analysis.alphabet(selected)?;
        analysis.retain::<Sym>(own.len())?;
        alphabet.extend(own.iter().copied());
    }
    let reserved: Vec<_> = analysis.reserved(selected)?.iter().copied().collect();
    let mut group = Vec::new();
    let mut keep = Vec::new();
    analysis.copy_configs(configs)?;
    for c in configs {
        if c.pending
            && c.cursor == cursor
            && (analysis.atomic_modes || analysis.mode_id(c)? == selected_mode)
        {
            group.push(c.clone());
        } else {
            keep.push(c.clone());
        }
    }
    let arity = configs
        .iter()
        .map(|c| usize::from(c.cursor) + 1)
        .max()
        .unwrap_or(1);
    let output = u16::try_from(arity).map_err(|_| "too many decision cursor registers")?;
    Ok(RoundGroup {
        cursor,
        alphabet,
        reserved,
        group,
        keep,
        output,
    })
}

fn build_round_edges(
    round: &RoundGroup,
    ties: &mut Ties,
    keys: &mut BTreeMap<Key, u32>,
    work: &mut VecDeque<Key>,
    analysis: &Analysis<'_>,
) -> Result<Vec<Edge>, Refusal> {
    let mut edges = Vec::new();
    for token in std::iter::once(None).chain(round.alphabet.iter().copied().map(Some)) {
        // Only a fully joined product can suspend into a shared grammar
        // wrapper. No dormant cursor or candidate stack enters the call.
        let mut call = token.and_then(|symbol| {
            if round.output == 1 && round.keep.is_empty() {
                analysis
                    .groups
                    .borrow_mut()
                    .find(analysis, &round.group, symbol)
            } else {
                None
            }
        });
        let mut advanced = if let Some(call) = call {
            balanced::summarize(analysis, &round.group, call).ok_or("missing shared group goto")?
        } else if let Some(symbol) = token {
            if round.keep.is_empty() {
                analysis.advance_joined(&round.group, symbol)?
            } else {
                analysis.advance(&round.group, symbol)?
            }
        } else {
            reject_winner_group(&round.group, &round.keep, analysis)?
        };
        // Reductions may expose a wrapper only after this token was lexed
        // (e.g. both name readings reduce before shifting the same opener).
        if call.is_none()
            && round.output == 1
            && round.keep.is_empty()
            && let Some((found, summary)) = token.and_then(|symbol| {
                analysis
                    .groups
                    .borrow_mut()
                    .after_open(analysis, &advanced, symbol)
            })
        {
            advanced = summary;
            call = Some(found);
        }
        build_token_reuses(
            round,
            &StepAdvance {
                token,
                call,
                advanced: &advanced,
            },
            ties,
            keys,
            work,
            analysis,
            &mut edges,
        )?;
    }
    Ok(edges)
}

struct StepAdvance<'a> {
    token: Option<Sym>,
    call: Option<balanced::Call>,
    advanced: &'a [Config],
}

fn reject_winner_group(
    group: &[Config],
    keep: &[Config],
    analysis: &Analysis<'_>,
) -> Result<Vec<Config>, Refusal> {
    // All readings in this mode reject the same observation.
    // Different public forests can change a final ERROR's cost.
    // Rejection alone does not prove that outcome: MISSING or a
    // resume can preserve normal syntax and its precedence.
    // Such a product needs the caller's repair-aware recognizer.
    let common = group.first().is_some_and(|first| {
        group.iter().all(|c| {
            c.domain == first.domain
                && c.forest.is_some()
                && analysis.class(c.stack.top()) == analysis.class(first.stack.top())
        })
    });
    if common
        && keep.is_empty()
        && group.iter().any(|c| {
            group
                .iter()
                .any(|other| c.origin != other.origin && c.forest != other.forest)
        })
    {
        return Err(Refusal::CallerContext);
    }
    Ok(group
        .iter()
        .max_by(|a, b| a.score.cmp(&b.score).then_with(|| b.slot.cmp(&a.slot)))
        .filter(|winner| {
            keep.is_empty()
                && group.iter().all(|c| {
                    c.domain == winner.domain
                        && (c.origin == winner.origin
                            || c.score < winner.score
                            // The atomic union witnesses a single failed frontier, not separate
                            // lexical absences. Equal exact forests at equal depths pause in
                            // their version order.
                            || analysis.atomic_modes
                                && c.score == winner.score
                                && c.forest.is_some()
                                && c.forest == winner.forest
                                && c.stack.tail.len() == winner.stack.tail.len())
                })
        })
        .cloned()
        .into_iter()
        .collect())
}

fn build_token_reuses(
    round: &RoundGroup,
    step: &StepAdvance<'_>,
    ties: &mut Ties,
    keys: &mut BTreeMap<Key, u32>,
    work: &mut VecDeque<Key>,
    analysis: &Analysis<'_>,
    edges: &mut Vec<Edge>,
) -> Result<(), Refusal> {
    let &StepAdvance {
        token,
        call,
        advanced,
    } = step;
    // A probe may end at an existing byte/scanner cursor, or introduce a
    // new cursor. Compile every equality case; runtime selects exactly
    // one using canonical snapshot identity, never byte equality alone.
    let reuses = std::iter::once(None).chain((0..round.output).map(Some));
    for reuse in reuses {
        if token.is_none() && reuse.is_some() {
            continue;
        }
        if reuse == Some(round.cursor) && token.is_some_and(|s| analysis.lexical.nonempty(s)) {
            continue;
        }
        analysis.copy_configs(&round.keep)?;
        analysis.copy_configs(advanced)?;
        let mut next = Key {
            configs: round.keep.clone(),
        };
        for mut c in advanced.iter().cloned() {
            c.cursor = if token.is_none() {
                round.cursor
            } else {
                reuse.unwrap_or(round.output)
            };
            c.pending = false;
            next.configs.push(c);
        }
        if next.configs.is_empty() {
            continue;
        }
        let round_end = !next.configs.iter().any(|c| c.pending);
        let cursors = canonicalize(&mut next, ties, analysis)?;
        if next.configs.is_empty() {
            continue;
        }
        let target = intern(next, keys, work, analysis)?;
        analysis.retain::<Edge>(1)?;
        edges.push(Edge {
            token,
            reuse,
            target: call.map_or(target, |c| c.summary),
            cursors,
            round_end,
            group: call.map_or(crate::parse::deferred::GroupOp::None, |c| {
                crate::parse::deferred::GroupOp::Call {
                    return_to: target,
                    summary: c.summary,
                }
            }),
        });
    }
    Ok(())
}

fn classify_mechanism(
    nodes: &[Node],
    grouped: bool,
    bounded: Option<u8>,
    ties: &Ties,
) -> Mechanism {
    if grouped {
        Mechanism::BalancedGroups
    } else if nodes[0].winner.is_some() && ties.dynamic {
        Mechanism::DynamicPrecedence
    } else if nodes[0].winner.is_some() && ties.rule_order {
        Mechanism::RuleOrder
    } else if let Some(tokens) = bounded {
        Mechanism::Lookahead(tokens)
    } else {
        Mechanism::CombinedStates
    }
}

// Multiple mode components in one round examine the same token ordinal in
// different streams. Count rounds, not micro-probes, for the lookahead summary.
fn bounded_rounds(nodes: &[Node], analysis: &Analysis<'_>) -> Result<Option<u8>, Refusal> {
    analysis.retain::<usize>(nodes.len().saturating_mul(2))?;
    analysis.retain::<u8>(nodes.len())?;
    let mut incoming = vec![0usize; nodes.len()];
    for node in nodes {
        for edge in &node.edges {
            analysis.budget.work("resolve", 1)?;
            incoming[edge.continuation() as usize] += 1;
        }
    }
    let mut ready = incoming
        .iter()
        .enumerate()
        .filter(|e| *e.1 == 0)
        .map(|e| e.0)
        .collect::<VecDeque<_>>();
    let mut depths = vec![1u8; nodes.len()];
    let mut removed = 0;
    let mut largest = 1u8;
    while let Some(id) = ready.pop_front() {
        removed += 1;
        if nodes[id].winner.is_none() {
            largest = largest.max(depths[id].saturating_add(1));
        }
        for edge in &nodes[id].edges {
            analysis.budget.work("resolve", 1)?;
            let target = edge.continuation() as usize;
            depths[target] =
                depths[target].max(depths[id].saturating_add(u8::from(edge.round_end)));
            incoming[target] -= 1;
            if incoming[target] == 0 {
                ready.push_back(target);
            }
        }
    }
    Ok((removed == nodes.len() && largest <= 3).then_some(largest))
}

fn reject_stationary_cycles(
    analysis: &Analysis<'_>,
    state: u32,
    nodes: &[Node],
) -> Result<(), Refusal> {
    analysis.retain::<usize>(nodes.len().saturating_mul(3))?;
    let stationary = |e: &Edge| e.token.is_none_or(|s| !analysis.lexical.nonempty(s));
    let mut incoming = vec![0usize; nodes.len()];
    for node in nodes {
        for edge in &node.edges {
            analysis.budget.work("resolve", 1)?;
            if stationary(edge) {
                incoming[edge.continuation() as usize] += 1;
            }
        }
    }
    let mut ready = incoming
        .iter()
        .enumerate()
        .filter(|e| *e.1 == 0)
        .map(|e| e.0)
        .collect::<VecDeque<_>>();
    let mut removed = 0;
    while let Some(id) = ready.pop_front() {
        removed += 1;
        for edge in &nodes[id].edges {
            analysis.budget.work("resolve", 1)?;
            if stationary(edge) {
                incoming[edge.continuation() as usize] -= 1;
                if incoming[edge.continuation() as usize] == 0 {
                    ready.push_back(edge.continuation() as usize);
                }
            }
        }
    }
    if removed == nodes.len() {
        Ok(())
    } else {
        let states = incoming
            .iter()
            .enumerate()
            .filter(|e| *e.1 > 0)
            .map(|e| e.0)
            .collect::<Vec<_>>();
        Err(Refusal::Unproved(format!(
            "decision for state {state}: potentially zero-width token cycle; decision states {states:?}"
        )))
    }
}
