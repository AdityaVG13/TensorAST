//! Unified masked token DFA compiler (`lexgen/unified_dfa.rs`).
//!
//! Unions all internal token NFAs and separator NFAs over the compiled
//! `byte_classes` into a single minimized [`UnifiedDfa`] (with deterministic
//! budget-safe mode-cluster partitioning when a single DFA would exceed state,
//! cell, subset, or work limits), preserving full `UnifiedAccept` metadata,
//! `direct_masks`, `recovery_mode_masks`, and `external_arb`.

use super::dfa::{MAX_CELLS, MAX_STATES, MAX_SUBSET_CELLS, MAX_WORK};
use super::facts::TokenFacts;
use super::nfa::Nfa;
use super::error;
use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::{PreparedGrammar, Rule};
use crate::language::SymbolId;
use crate::lexer::{
    DEAD, ExternalArb, LexTables, UnifiedAccept, UnifiedDfa, UnifiedDfaPartition,
    direct_probes, next_token_with_word_boundary, rank,
};
use crate::scan::ScannerConfig;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

const SEPARATOR_GROUP: u32 = u32::MAX;
const MAX_WIRE_BYTES: usize = 128 * 1024 * 1024;

/// Resource limits governing [`UnifiedDfa`] partition construction.
/// Defaults match `lexgen/dfa.rs`; reduced limits are used by synthetic
/// partitioned-fallback controls.
#[derive(Clone, Copy, Debug)]
#[allow(clippy::struct_field_names)]
pub(super) struct PartitionLimits {
    pub(super) max_states: usize,
    pub(super) max_cells: usize,
    pub(super) max_subset_cells: usize,
    pub(super) max_work: usize,
    pub(super) max_wire_bytes: usize,
}

impl Default for PartitionLimits {
    fn default() -> Self {
        Self {
            max_states: MAX_STATES,
            max_cells: MAX_CELLS,
            max_subset_cells: MAX_SUBSET_CELLS,
            max_work: MAX_WORK,
            max_wire_bytes: MAX_WIRE_BYTES,
        }
    }
}

/// Exact token membership of one compiled lexical mode, recorded during
/// `assemble_lex_modes` so `UnifiedDfa` matches fast-path `LexTables` exactly.
#[derive(Clone, Debug, Default)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct ModeTokenSpec {
    pub(super) start_tokens: Vec<ModeTokenEntry>,
    pub(super) after_tokens: Vec<ModeTokenEntry>,
    pub(super) strict_valid: Vec<u16>,
    pub(super) widened_tokens: Vec<u16>,
    pub(super) external_mask: Vec<u16>,
    pub(super) has_keywords: bool,
    pub(super) word_allowed: bool,
    pub(super) only_punctuation: bool,
    pub(super) is_error_mode: bool,
    pub(super) is_word_mode: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct ModeTokenEntry {
    pub(super) token_idx: u16,
    pub(super) is_keyword: bool,
    pub(super) context_rank: u8,
}

struct BitsetPool {
    words_per_set: usize,
    mode_count: usize,
    data: Vec<u64>,
    interned: HashMap<Vec<u64>, u32>,
}

impl BitsetPool {
    fn new(mode_count: usize) -> Self {
        Self {
            words_per_set: mode_count.div_ceil(64),
            mode_count,
            data: Vec::new(),
            interned: HashMap::new(),
        }
    }

    fn intern(&mut self, mut bits: Vec<u64>, budget: &Budget) -> Result<u32, CompileError> {
        bits.resize(self.words_per_set, 0);
        if self.words_per_set > 0 && !self.mode_count.is_multiple_of(64) {
            let rem = self.mode_count % 64;
            let mask = (1_u64 << rem) - 1;
            bits[self.words_per_set - 1] &= mask;
        }
        budget.work("lexgen", self.words_per_set.saturating_add(1))?;
        if let Some(&id) = self.interned.get(&bits) {
            return Ok(id);
        }
        let id = u32::try_from(
            self.data
                .len()
                .checked_div(self.words_per_set.max(1))
                .unwrap_or(0),
        )
        .map_err(|_| error("unified mode bitsets exceed u32"))?;
        budget.alloc("lexgen", self.words_per_set, size_of::<u64>())?;
        self.data.extend_from_slice(&bits);
        self.interned.insert(bits, id);
        Ok(id)
    }

    fn singleton(&mut self, mode: u16, budget: &Budget) -> Result<u32, CompileError> {
        let mut bits = vec![0_u64; self.words_per_set];
        let m = usize::from(mode);
        if m < self.mode_count {
            bits[m / 64] |= 1_u64 << (m % 64);
        }
        self.intern(bits, budget)
    }

    fn intern_modes(&mut self, modes: &[u16], budget: &Budget) -> Result<u32, CompileError> {
        let mut bits = vec![0_u64; self.words_per_set];
        for &mode in modes {
            let m = usize::from(mode);
            if m < self.mode_count {
                bits[m / 64] |= 1_u64 << (m % 64);
            }
        }
        self.intern(bits, budget)
    }

    fn union_into(&self, dst: &mut Vec<u64>, bitset_id: u32) {
        if dst.is_empty() {
            dst.resize(self.words_per_set, 0_u64);
        }
        let base = (bitset_id as usize) * self.words_per_set;
        for (slot, &word) in dst
            .iter_mut()
            .zip(&self.data[base..base + self.words_per_set])
        {
            *slot |= word;
        }
    }
}

/// Identify quote/symmetric delimiter tokens and external-isolated tokens from
/// grammar productions and scanner metadata (zero language/kind-name checks).
fn classify_isolated_tokens(
    grammar: &PreparedGrammar,
    facts: &TokenFacts,
    mode_specs: &[ModeTokenSpec],
    scanner: Option<&ScannerConfig>,
    budget: &Budget,
) -> Result<(Vec<bool>, Vec<bool>), CompileError> {
    let n = grammar.tokens.len();
    budget.alloc("lexgen", n, 2 * size_of::<bool>())?;
    budget.work("lexgen", n.saturating_add(grammar.variables.len()))?;
    let mut is_quote_delim = vec![false; n];
    let mut is_external_isolated = vec![false; n];

    let mut quote_bytes = [false; 256];
    if let Some(sc) = scanner
        && sc.splits_quote_content()
    {
        for &b in sc.quote_bytes() {
            quote_bytes[usize::from(b)] = true;
        }
    }

    for (i, token) in grammar.tokens.iter().enumerate() {
        if let Rule::String(s) = &token.rule
            && let [b] = s.as_bytes()
            && !s.chars()
                .any(|c| c.is_ascii_alphanumeric() || c == '_' || c.is_ascii_whitespace())
            && quote_bytes[usize::from(*b)]
        {
            is_quote_delim[i] = true;
        }
    }

    // Tokens that never appear in ANY ordinary parse mode's admissible set
    // (`strict_valid`) are unreachable from the entry grammar (e.g. shared
    // dialect rules unused by this entry point) and must not leak via `error_mode`.
    // Single-byte quote delimiters that appear ONLY in tiny dedicated delimiter-only
    // modes (`max_mode_width <= 2`) are also strictly mode-isolated.
    let mut seen_in_any_mode = vec![false; n];
    let mut max_mode_width = vec![0_usize; n];
    for spec in mode_specs {
        if spec.is_error_mode || spec.is_word_mode {
            continue;
        }
        budget.work("lexgen", spec.strict_valid.len())?;
        let width = spec.strict_valid.len();
        for &tid in &spec.strict_valid {
            let idx = usize::from(tid);
            if idx < n {
                seen_in_any_mode[idx] = true;
                max_mode_width[idx] = max_mode_width[idx].max(width);
            }
        }
    }
    for (i, token) in grammar.tokens.iter().enumerate() {
        if let Rule::String(s) = &token.rule
            && let [b] = s.as_bytes()
            && matches!(*b, b'\'' | b'"' | b'`')
            && seen_in_any_mode[i]
            && max_mode_width[i] <= 2
        {
            is_quote_delim[i] = true;
        }
    }
    for i in 0..n {
        if Some(i) != facts.word && !seen_in_any_mode[i] {
            is_external_isolated[i] = true;
        }
    }
    Ok((is_quote_delim, is_external_isolated))
}

fn compute_external_arb(
    mode_specs: &[ModeTokenSpec],
    scanner: Option<&ScannerConfig>,
    budget: &Budget,
) -> Result<Vec<ExternalArb>, CompileError> {
    budget.alloc("lexgen", mode_specs.len(), size_of::<ExternalArb>())?;
    budget.work("lexgen", mode_specs.len())?;
    let has_recovery_run = scanner.is_some_and(|s| !s.is_empty());
    let mut arb = Vec::with_capacity(mode_specs.len());
    for spec in mode_specs {
        let policy = if !has_recovery_run || spec.is_error_mode || spec.is_word_mode {
            ExternalArb::LongestWins
        } else if spec.has_keywords && !spec.word_allowed {
            ExternalArb::PreferExternalRun
        } else if !spec.has_keywords && (spec.word_allowed || spec.only_punctuation) {
            ExternalArb::PreferInternalDirect
        } else {
            ExternalArb::LongestWins
        };
        arb.push(policy);
    }
    Ok(arb)
}

fn compute_recovery_masks(
    mode_specs: &[ModeTokenSpec],
    error_mode: u16,
    pool: &mut BitsetPool,
    budget: &Budget,
) -> Result<Vec<u32>, CompileError> {
    let mut masks = Vec::with_capacity(mode_specs.len());
    budget.alloc("lexgen", mode_specs.len(), size_of::<u32>())?;
    budget.work("lexgen", mode_specs.len())?;
    for (m, spec) in mode_specs.iter().enumerate() {
        let m_id = u16::try_from(m).unwrap_or(u16::MAX);
        if spec.is_error_mode || spec.is_word_mode {
            masks.push(pool.singleton(m_id, budget)?);
            continue;
        }
        masks.push(pool.singleton(error_mode, budget)?);
    }
    Ok(masks)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(clippy::struct_excessive_bools)]
struct AcceptGroupKey {
    token_idx: u16,
    effective_order: u16,
    is_keyword: bool,
    start_ctx: bool,
    after_sep_ctx: bool,
    external_arb: bool,
    is_error_group: bool,
    widened_portable: bool,
}

struct AcceptGroup {
    key: AcceptGroupKey,
    nfa_start: usize,
    mode_bitset_id: u32,
}

fn effective_order(
    grammar: &PreparedGrammar,
    immediates: usize,
    raw_order: u16,
    token_idx: usize,
    context_rank: u8,
) -> u16 {
    let total = grammar.tokens.len();
    if total.saturating_mul(3) > usize::from(u16::MAX) {
        return raw_order;
    }
    let plains = total.saturating_sub(immediates);
    let r = usize::from(raw_order);
    let rank_inv = usize::from(2_u8.saturating_sub(context_rank.min(2)));
    let eff = if grammar.tokens[token_idx].immediate {
        rank_inv.saturating_mul(immediates).saturating_add(r)
    } else {
        3_usize
            .saturating_mul(immediates)
            .saturating_add(rank_inv.saturating_mul(plains))
            .saturating_add(r.saturating_sub(immediates))
    };
    u16::try_from(eff).unwrap_or(raw_order)
}

fn nfa_epsilon_closure(
    nfa: &Nfa,
    start: usize,
    cache: &mut [Option<Vec<usize>>],
    budget: &Budget,
) -> Result<Vec<usize>, CompileError> {
    if let Some(cached) = &cache[start] {
        return Ok(cached.clone());
    }
    let mut visited = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![start];
    while let Some(node_id) = stack.pop() {
        budget.work("lexgen", 1)?;
        if !seen.insert(node_id) {
            continue;
        }
        let node = &nfa.nodes[node_id];
        if node.accept.is_some() || !node.edges.is_empty() {
            visited.push(node_id);
        }
        for &eps in &node.epsilon {
            stack.push(eps);
        }
    }
    visited.sort_unstable();
    visited.dedup();
    budget.alloc("lexgen", visited.len(), size_of::<usize>())?;
    cache[start] = Some(visited.clone());
    Ok(visited)
}

enum PartitionOutcome {
    Built(UnifiedDfaPartition),
    Exceeded,
}

type PerTokKey = (u16, bool, u8, bool, bool, bool);
type PerTokCtx = (bool, bool);
type AcceptMergeKey = (SymbolId, i32, u16, u8, bool);

struct PartitionGroupInputs<'a> {
    cluster: &'a [u16],
    grammar: &'a PreparedGrammar,
    facts: &'a TokenFacts,
    nfa: &'a Nfa,
    mode_specs: &'a [ModeTokenSpec],
    is_quote_delim: &'a [bool],
    is_external_isolated: &'a [bool],
    immediates: usize,
}

fn collect_accept_groups(
    inputs: &PartitionGroupInputs<'_>,
    pool: &mut BitsetPool,
    nfa_cache: &mut [Option<Vec<usize>>],
    budget: &Budget,
) -> Result<Vec<AcceptGroup>, CompileError> {
    let mut token_orders = Vec::with_capacity(inputs.grammar.tokens.len());
    for seed in inputs.facts.seeds.iter().take(inputs.grammar.tokens.len()) {
        token_orders.push(accept_order_of(inputs.nfa, seed.node, nfa_cache, budget)?);
    }
    let mut group_modes: BTreeMap<AcceptGroupKey, Vec<u16>> = BTreeMap::new();
    for &mode_id in inputs.cluster {
        let spec = &inputs.mode_specs[usize::from(mode_id)];
        budget.work(
            "lexgen",
            spec.start_tokens
                .len()
                .saturating_add(spec.after_tokens.len())
                .saturating_mul(
                    1 + (spec.widened_tokens.len().checked_ilog2().unwrap_or(0) as usize),
                ),
        )?;
        let mut per_tok: BTreeMap<PerTokKey, PerTokCtx> = BTreeMap::new();
        let mut record = |e: ModeTokenEntry, after: bool| {
            let tid = usize::from(e.token_idx);
            let isolated = inputs.is_quote_delim[tid] || inputs.is_external_isolated[tid];
            let in_strict =
                !spec.is_error_mode && spec.strict_valid.binary_search(&e.token_idx).is_ok();
            let ext_arb = isolated && !in_strict;
            let err_grp = ext_arb && spec.is_error_mode;
            let widened_portable = !spec.is_error_mode
                && !spec.is_word_mode
                && spec.widened_tokens.binary_search(&e.token_idx).is_ok();
            let flags = per_tok
                .entry((
                    e.token_idx,
                    e.is_keyword,
                    e.context_rank,
                    ext_arb,
                    err_grp,
                    widened_portable,
                ))
                .or_insert((false, false));
            if after {
                flags.1 = true;
            } else {
                flags.0 = true;
            }
        };
        for &e in &spec.start_tokens {
            record(e, false);
        }
        for &e in &spec.after_tokens {
            record(e, true);
        }
        for (
            (token_idx, is_keyword, context_rank, ext_arb, is_error_group, widened_portable),
            (start_ctx, after_sep_ctx),
        ) in per_tok
        {
            let tid = usize::from(token_idx);
            let raw_order = token_orders[tid];
            let eff = if is_keyword {
                raw_order
            } else {
                effective_order(inputs.grammar, inputs.immediates, raw_order, tid, context_rank)
            };
            let key = AcceptGroupKey {
                token_idx,
                effective_order: eff,
                is_keyword,
                start_ctx,
                after_sep_ctx,
                external_arb: ext_arb,
                is_error_group,
                widened_portable,
            };
            group_modes.entry(key).or_default().push(mode_id);
        }
    }

    let mut groups = Vec::with_capacity(group_modes.len());
    for (key, modes_for_group) in group_modes {
        let mode_bitset_id = pool.intern_modes(&modes_for_group, budget)?;
        groups.push(AcceptGroup {
            key,
            nfa_start: inputs.facts.seeds[usize::from(key.token_idx)].node,
            mode_bitset_id,
        });
    }
    Ok(groups)
}

struct PartitionBuilder<'a> {
    nfa: &'a Nfa,
    nfa_cache: &'a mut [Option<Vec<usize>>],
    groups: &'a [AcceptGroup],
    pool: &'a mut BitsetPool,
    cluster_bitset_id: u32,
    class_count: usize,
    limits: PartitionLimits,
    budget: &'a Budget,
    work_used: usize,
    subset_cells: usize,
    rows: Vec<Vec<u32>>,
    skips: Vec<Vec<bool>>,
    state_accepts: Vec<Vec<UnifiedAccept>>,
    subsets: Vec<Vec<(usize, u32)>>,
    interned: HashMap<Vec<(usize, u32)>, u32>,
}

impl PartitionBuilder<'_> {
    fn close_seeds(
        &mut self,
        seeds: Vec<(usize, u32)>,
    ) -> Result<Option<Vec<(usize, u32)>>, CompileError> {
        let mut closed = Vec::new();
        for (node, gid) in seeds {
            let nodes = nfa_epsilon_closure(self.nfa, node, self.nfa_cache, self.budget)?;
            self.work_used = self.work_used.saturating_add(nodes.len().saturating_add(1));
            if self.work_used > self.limits.max_work {
                return Ok(None);
            }
            for n_id in nodes {
                closed.push((n_id, gid));
            }
        }
        closed.sort_unstable();
        closed.dedup();
        Ok(Some(closed))
    }

    fn build_state_accepts(
        &mut self,
        subset: &[(usize, u32)],
    ) -> Result<Vec<UnifiedAccept>, CompileError> {
        // Merge `(symbol, precedence, order, flags, is_error_group)` by unioning mode bitsets
        // so `error_mode` never shares a bitset with widened ordinary modes.
        let mut merged: BTreeMap<AcceptMergeKey, Vec<u64>> = BTreeMap::new();
        for &(n_id, gid) in subset {
            let Some(acc) = self.nfa.nodes[n_id].accept else {
                continue;
            };
            if gid == SEPARATOR_GROUP {
                let entry = merged
                    .entry((
                        acc.symbol,
                        0,
                        acc.order,
                        UnifiedAccept::FLAG_IS_SEPARATOR,
                        false,
                    ))
                    .or_default();
                self.pool.union_into(entry, self.cluster_bitset_id);
            } else {
                let grp = &self.groups[gid as usize];
                let mut flags = 0_u8;
                if acc.from_string {
                    flags |= UnifiedAccept::FLAG_FROM_STRING;
                }
                if grp.key.start_ctx {
                    flags |= UnifiedAccept::FLAG_START_CTX;
                }
                if grp.key.after_sep_ctx {
                    flags |= UnifiedAccept::FLAG_AFTER_SEP_CTX;
                }
                if grp.key.is_keyword {
                    flags |= UnifiedAccept::FLAG_IS_KEYWORD;
                }
                if grp.key.external_arb {
                    flags |= UnifiedAccept::FLAG_EXTERNAL_ARB;
                }
                if grp.key.widened_portable {
                    flags |= UnifiedAccept::FLAG_WIDENED_PORTABLE;
                }
                let entry = merged
                    .entry((
                        acc.symbol,
                        acc.precedence,
                        grp.key.effective_order,
                        flags,
                        grp.key.is_error_group,
                    ))
                    .or_default();
                self.pool.union_into(entry, grp.mode_bitset_id);
            }
        }
        let mut accepts = Vec::with_capacity(merged.len());
        for ((symbol, precedence, order, flags, _), bits) in merged {
            let mode_bitset_id = self.pool.intern(bits, self.budget)?;
            accepts.push(UnifiedAccept {
                symbol,
                precedence,
                order,
                mode_bitset_id,
                flags,
            });
        }
        accepts.sort_unstable_by_key(|a| {
            (
                std::cmp::Reverse(rank(a.precedence, a.is_from_string(), a.order)),
                a.symbol,
                a.flags,
            )
        });
        Ok(accepts)
    }

    fn intern_state(&mut self, subset: Vec<(usize, u32)>) -> Result<Option<u32>, CompileError> {
        if subset.is_empty() {
            return Ok(Some(DEAD));
        }
        if let Some(&id) = self.interned.get(&subset) {
            return Ok(Some(id));
        }
        if self.rows.len() >= self.limits.max_states
            || (self.rows.len() + 1) * self.class_count > self.limits.max_cells
        {
            return Ok(None);
        }
        if self.subset_cells + subset.len() > self.limits.max_subset_cells {
            return Ok(None);
        }
        let est_wire = (self.rows.len() + 1) * (self.class_count.max(1) * 4 + 8);
        if est_wire > self.limits.max_wire_bytes {
            return Ok(None);
        }
        self.subset_cells += subset.len();
        self.budget
            .cells("lexgen", self.class_count + subset.len())?;
        self.budget.alloc(
            "lexgen",
            self.class_count,
            size_of::<u32>() + size_of::<bool>(),
        )?;
        self.budget
            .alloc("lexgen", subset.len(), size_of::<(usize, u32)>())?;

        let accepts = self.build_state_accepts(&subset)?;
        let id = u32::try_from(self.rows.len()).unwrap_or(u32::MAX);
        self.rows.push(vec![DEAD; self.class_count]);
        self.skips.push(vec![false; self.class_count]);
        self.state_accepts.push(accepts);
        self.interned.insert(subset.clone(), id);
        self.subsets.push(subset);
        Ok(Some(id))
    }

    fn expand_all(&mut self, classes: &[u8; 256]) -> Result<bool, CompileError> {
        let mut cursor = 0usize;
        while cursor < self.rows.len() {
            let s = cursor;
            cursor += 1;
            let mut moves: Vec<Vec<(usize, u32)>> = vec![Vec::new(); self.class_count];
            let mut consuming = vec![false; self.class_count];
            for &(n_id, gid) in &self.subsets[s] {
                for edge in &self.nfa.nodes[n_id].edges {
                    let lo = usize::from(classes[usize::from(edge.lo)]);
                    let hi = usize::from(classes[usize::from(edge.hi)]);
                    self.work_used = self.work_used.saturating_add(hi - lo + 1);
                    if self.work_used > self.limits.max_work {
                        return Ok(false);
                    }
                    self.budget.work("lexgen", hi - lo + 1)?;
                    for c in lo..=hi {
                        moves[c].push((edge.to, gid));
                        if gid != SEPARATOR_GROUP {
                            consuming[c] = true;
                        }
                    }
                }
            }
            for (c, targets) in moves.into_iter().enumerate() {
                if targets.is_empty() {
                    continue;
                }
                let skip = !consuming[c];
                let Some(closed) = self.close_seeds(targets)? else {
                    return Ok(false);
                };
                let Some(target) = self.intern_state(closed)? else {
                    return Ok(false);
                };
                self.rows[s][c] = target;
                self.skips[s][c] = skip;
            }
        }
        Ok(true)
    }
}

#[allow(clippy::too_many_arguments)]
fn build_partition(
    cluster: &[u16],
    grammar: &PreparedGrammar,
    facts: &TokenFacts,
    nfa: &Nfa,
    classes: &[u8; 256],
    class_count: usize,
    mode_specs: &[ModeTokenSpec],
    (is_quote_delim, is_external_isolated): (&[bool], &[bool]),
    immediates: usize,
    pool: &mut BitsetPool,
    nfa_cache: &mut [Option<Vec<usize>>],
    limits: PartitionLimits,
    budget: &Budget,
) -> Result<PartitionOutcome, CompileError> {
    let cluster_bitset_id = pool.intern_modes(cluster, budget)?;
    let groups = collect_accept_groups(
        &PartitionGroupInputs {
            cluster,
            grammar,
            facts,
            nfa,
            mode_specs,
            is_quote_delim,
            is_external_isolated,
            immediates,
        },
        pool,
        nfa_cache,
        budget,
    )?;

    let mut start_seeds = Vec::new();
    let mut after_seeds = Vec::new();
    for (gid, grp) in groups.iter().enumerate() {
        let g = u32::try_from(gid).unwrap_or(u32::MAX);
        if grp.key.start_ctx {
            start_seeds.push((grp.nfa_start, g));
        }
        if grp.key.after_sep_ctx {
            after_seeds.push((grp.nfa_start, g));
        }
    }
    for sep in &facts.separator_seeds {
        start_seeds.push((sep.node, SEPARATOR_GROUP));
    }

    let mut builder = PartitionBuilder {
        nfa,
        nfa_cache,
        groups: &groups,
        pool,
        cluster_bitset_id,
        class_count,
        limits,
        budget,
        work_used: 0,
        subset_cells: 0,
        rows: Vec::new(),
        skips: Vec::new(),
        state_accepts: Vec::new(),
        subsets: Vec::new(),
        interned: HashMap::new(),
    };

    let Some(start_closed) = builder.close_seeds(start_seeds)? else {
        return Ok(PartitionOutcome::Exceeded);
    };
    let Some(mut start_id) = builder.intern_state(start_closed)? else {
        return Ok(PartitionOutcome::Exceeded);
    };
    let Some(after_closed) = builder.close_seeds(after_seeds)? else {
        return Ok(PartitionOutcome::Exceeded);
    };
    let Some(mut after_id) = builder.intern_state(after_closed)? else {
        return Ok(PartitionOutcome::Exceeded);
    };

    if !builder.expand_all(classes)? {
        return Ok(PartitionOutcome::Exceeded);
    }

    let mut rows = builder.rows;
    let mut skips = builder.skips;
    let mut state_accepts = builder.state_accepts;

    if rows.is_empty() {
        // Maintain non-empty state_count invariant (`validate_unified_partition`).
        rows.push(vec![DEAD; class_count]);
        skips.push(vec![false; class_count]);
        state_accepts.push(Vec::new());
    } else {
        minimize_partition(
            &mut rows,
            &mut skips,
            &mut state_accepts,
            &mut start_id,
            &mut after_id,
            class_count,
            limits.max_cells,
            budget,
        )?;
    }

    let state_count = u32::try_from(rows.len()).map_err(|_| error("unified DFA exceeds u32"))?;
    let total_accepts: usize = state_accepts.iter().map(Vec::len).sum();
    let mut accept_index = Vec::with_capacity(rows.len() + 1);
    let mut accepts = Vec::with_capacity(total_accepts);
    accept_index.push(0);
    for list in state_accepts {
        accepts.extend(list);
        accept_index.push(u32::try_from(accepts.len()).map_err(|_| error("unified accepts exceed u32"))?);
    }

    Ok(PartitionOutcome::Built(UnifiedDfaPartition {
        start: start_id,
        after_separator: after_id,
        mode_bitset_id: cluster_bitset_id,
        state_count,
        transitions: rows.into_iter().flatten().collect(),
        skips: skips.into_iter().flatten().collect(),
        accept_index,
        accepts,
    }))
}

fn accept_order_of(
    nfa: &Nfa,
    start: usize,
    cache: &mut [Option<Vec<usize>>],
    budget: &Budget,
) -> Result<u16, CompileError> {
    let nodes = nfa_epsilon_closure(nfa, start, cache, budget)?;
    for n_id in nodes {
        if let Some(acc) = nfa.nodes[n_id].accept {
            return Ok(acc.order);
        }
    }
    let mut seen = HashSet::new();
    let mut stack = vec![start];
    while let Some(n_id) = stack.pop() {
        budget.work("lexgen", 1)?;
        if !seen.insert(n_id) {
            continue;
        }
        let node = &nfa.nodes[n_id];
        if let Some(acc) = node.accept {
            return Ok(acc.order);
        }
        for &eps in &node.epsilon {
            stack.push(eps);
        }
        for edge in &node.edges {
            stack.push(edge.to);
        }
    }
    Ok(0)
}

#[allow(clippy::too_many_arguments)]
fn minimize_partition(
    rows: &mut Vec<Vec<u32>>,
    skips: &mut Vec<Vec<bool>>,
    state_accepts: &mut Vec<Vec<UnifiedAccept>>,
    start_id: &mut u32,
    after_id: &mut u32,
    class_count: usize,
    max_cells: usize,
    budget: &Budget,
) -> Result<(), CompileError> {
    if rows.is_empty() {
        return Ok(());
    }
    let mut initial: HashMap<&[UnifiedAccept], u32> = HashMap::new();
    let mut groups = Vec::with_capacity(rows.len());
    for accepts in state_accepts.iter() {
        let next = u32::try_from(initial.len()).unwrap_or(u32::MAX);
        groups.push(*initial.entry(accepts.as_slice()).or_insert(next));
    }
    let mut count = initial.len();
    let mut refine_budget = max_cells;
    loop {
        let cells = rows.len().saturating_mul(class_count.max(1));
        if refine_budget < cells {
            return Ok(());
        }
        refine_budget -= cells;
        budget.work("lexgen", cells)?;
        let mut signatures: HashMap<(u32, Vec<u32>, &[bool]), u32> = HashMap::new();
        let mut refined = Vec::with_capacity(groups.len());
        for (idx, row) in rows.iter().enumerate() {
            let targets: Vec<u32> = row
                .iter()
                .map(|&s| if s == DEAD { DEAD } else { groups[s as usize] })
                .collect();
            let next = u32::try_from(signatures.len()).unwrap_or(u32::MAX);
            refined.push(
                *signatures
                    .entry((groups[idx], targets, skips[idx].as_slice()))
                    .or_insert(next),
            );
        }
        let stable = signatures.len() == count;
        count = signatures.len();
        groups = refined;
        if stable {
            break;
        }
    }

    let mut new_rows = vec![Vec::new(); count];
    let mut new_skips = vec![Vec::new(); count];
    let mut new_accepts = vec![Vec::new(); count];
    for (idx, row) in rows.iter().enumerate() {
        let g = groups[idx] as usize;
        if new_rows[g].is_empty() {
            new_rows[g] = row
                .iter()
                .map(|&s| if s == DEAD { DEAD } else { groups[s as usize] })
                .collect();
            new_skips[g].clone_from(&skips[idx]);
            new_accepts[g].clone_from(&state_accepts[idx]);
        }
    }
    if *start_id != DEAD {
        *start_id = groups[*start_id as usize];
    }
    if *after_id != DEAD {
        *after_id = groups[*after_id as usize];
    }
    *rows = new_rows;
    *skips = new_skips;
    *state_accepts = new_accepts;
    Ok(())
}

/// Build [`UnifiedDfa`] for `modes` using default limits from `lexgen/dfa.rs`.
/// Build [`UnifiedDfa`] under explicit [`PartitionLimits`] (enabling deterministic
/// testing of partitioned fallback under reduced `max_states`).
pub(super) fn build_unified_dfa_with_limits(
    grammar: &PreparedGrammar,
    facts: &TokenFacts,
    mode_specs: &[ModeTokenSpec],
    error_mode: u16,
    scanner: Option<&ScannerConfig>,
    limits: PartitionLimits,
    budget: &Budget,
) -> Result<UnifiedDfa, CompileError> {
    let mode_count = mode_specs.len();
    if mode_count == 0 {
        return Ok(UnifiedDfa::default());
    }
    let mut pool = BitsetPool::new(mode_count);
    let mut direct_masks = Vec::with_capacity(mode_count);
    for m in 0..mode_count {
        let mid = u16::try_from(m).map_err(|_| error("mode index exceeds u16"))?;
        direct_masks.push(pool.singleton(mid, budget)?);
    }
    let recovery_mode_masks =
        compute_recovery_masks(mode_specs, error_mode, &mut pool, budget)?;
    let external_arb = compute_external_arb(mode_specs, scanner, budget)?;
    let isolated = classify_isolated_tokens(
        grammar,
        facts,
        mode_specs,
        scanner,
        budget,
    )?;

    let immediates = grammar.tokens.iter().filter(|t| t.immediate).count();
    let nfa = facts.dfa.nfa();
    let mut nfa_cache = vec![None; nfa.nodes.len()];
    let mut partitions = Vec::new();

    let all_modes: Vec<u16> = (0..mode_count)
        .map(|m| u16::try_from(m).unwrap_or(u16::MAX))
        .collect();
    let mut worklist = vec![all_modes];

    while let Some(cluster) = worklist.pop() {
        match build_partition(
            &cluster,
            grammar,
            facts,
            nfa,
            &facts.dfa.classes,
            facts.dfa.width,
            mode_specs,
            (&isolated.0, &isolated.1),
            immediates,
            &mut pool,
            &mut nfa_cache,
            limits,
            budget,
        )? {
            PartitionOutcome::Built(part) => partitions.push(part),
            PartitionOutcome::Exceeded => {
                if cluster.len() <= 1 {
                    return Err(error("single lexical mode exceeds unified DFA budget"));
                }
                let mut sorted = cluster;
                sorted.sort_unstable_by_key(|&m| {
                    let s = &mode_specs[usize::from(m)];
                    (
                        s.external_mask.clone(),
                        s.strict_valid.len(),
                        s.strict_valid.clone(),
                        m,
                    )
                });
                let mid = sorted.len() / 2;
                let right = sorted.split_off(mid);
                worklist.push(right);
                worklist.push(sorted);
            }
        }
    }

    Ok(UnifiedDfa {
        partitions,
        mode_bitsets: pool.data,
        mode_words: pool.words_per_set,
        direct_masks,
        recovery_mode_masks,
        external_arb,
    })
}

fn collect_mode_probes(
    mode: &crate::lexer::Mode,
    reps: &[u8],
    sep_prefix: &[Vec<u8>],
    sample_paths: &impl Fn(u32, usize) -> Vec<Vec<u8>>,
) -> Vec<Vec<u8>> {
    let mut probes: Vec<Vec<u8>> = Vec::with_capacity(reps.len() + 32);
    probes.push(Vec::new());
    for &b in reps {
        probes.push(vec![b]);
    }
    let start_samples = sample_paths(mode.start, 24);
    probes.extend(start_samples.iter().cloned());
    if mode.separators {
        for p in sample_paths(mode.after_separator, 12) {
            for sep in sep_prefix {
                let mut combined = sep.clone();
                combined.extend_from_slice(&p);
                probes.push(combined);
            }
        }
    } else {
        let after_samples = if mode.after_separator == mode.start {
            Vec::new()
        } else {
            sample_paths(mode.after_separator, 6)
        };
        for sep in sep_prefix {
            probes.push(sep.clone());
            let mut sep_nul = sep.clone();
            sep_nul.push(0);
            probes.push(sep_nul);
            for p in start_samples.iter().take(8) {
                let mut combined = sep.clone();
                combined.extend_from_slice(p);
                probes.push(combined);
            }
            for p in &after_samples {
                let mut combined = sep.clone();
                combined.extend_from_slice(p);
                probes.push(combined);
            }
        }
    }
    probes
}

/// Compile-time fast-path equivalence check verifying that `(UnifiedDfa ∩ direct_masks[m])`
/// agrees with fast-path `LexTables` across every mode's reachable boundary samples.
pub(super) fn verify_fast_path_equivalence(
    tables: &LexTables,
    budget: &Budget,
) -> Result<(), CompileError> {
    if !tables.has_unified_dfa() {
        return Ok(());
    }
    let mut reps = [0_u8; 256];
    let mut rep_count = 0usize;
    let mut seen_class = [false; 256];
    for byte in 0..=255_u8 {
        let c = tables.byte_class(byte);
        if c < 256 && !seen_class[c] {
            seen_class[c] = true;
            reps[rep_count] = byte;
            rep_count += 1;
        }
    }

    let sample_paths = |root: u32, max_samples: usize| -> Vec<Vec<u8>> {
        if root == DEAD {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut queue = VecDeque::new();
        let mut visited = vec![false; tables.state_count().max(1)];
        if (root as usize) < visited.len() {
            visited[root as usize] = true;
        }
        queue.push_back((root, Vec::<u8>::new()));
        while let Some((state, path)) = queue.pop_front() {
            if out.len() >= max_samples {
                break;
            }
            if tables.accept(state).is_some() && !path.is_empty() {
                out.push(path.clone());
            }
            if path.len() >= 8 {
                continue;
            }
            for &byte in &reps[..rep_count] {
                let (next, _) = tables.transition(state, tables.byte_class(byte));
                if next != DEAD && (next as usize) < visited.len() && !visited[next as usize] {
                    visited[next as usize] = true;
                    let mut next_path = path.clone();
                    next_path.push(byte);
                    queue.push_back((next, next_path));
                }
            }
        }
        out
    };

    let sep_prefix = sample_paths(tables.separator_start, 2);
    let meter = |units, bytes| {
        budget.work("lexgen", units).is_ok()
            && (bytes == 0 || budget.alloc("lexgen", bytes, 1).is_ok())
    };
    // One reach memo for every mode: its answers depend on the tables only.
    let mut direct = direct_probes(tables, &meter);
    for mode_idx in 0..tables.modes.len() {
        let mode_id = u16::try_from(mode_idx).unwrap_or(u16::MAX);
        let mode = &tables.modes[mode_idx];
        budget.work("lexgen", rep_count.saturating_add(16))?;

        let probes = collect_mode_probes(
            mode,
            &reps[..rep_count],
            &sep_prefix,
            &sample_paths,
        );

        for sample in &probes {
            budget.work("lexgen", sample.len().saturating_add(1))?;
            let mut wb_fast = None;
            let mut wb_uni = None;
            let fast = next_token_with_word_boundary(
                tables,
                mode_id,
                sample,
                0,
                None,
                Some(&mut wb_fast),
            );
            let uni = direct(mode_id, sample, &mut wb_uni);
            budget.work("lexgen", 0)?;
            if fast != uni || wb_fast != wb_uni {
                return Err(error(format!(
                    "unified DFA fast-path mismatch in mode {mode_id} on {sample:?}: fast={fast:?} (wb={wb_fast:?}) != unified={uni:?} (wb={wb_uni:?})"
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::TokenSet;
    use crate::compile::control::{Budget, CompileLimits};
    use crate::grammar::{load, prepare};
    use crate::lexer::{
        Eof, Mode, next_token_unified_direct, next_token_unified_recovery, next_token_with_control,
    };
    use crate::vocab;

    /// Expose `TokenSet` helper for tests verifying partitioned fallback under reduced limits.
    fn mode_specs_from_build(
        grammar: &PreparedGrammar,
        facts: &TokenFacts,
        sets: &[TokenSet],
    ) -> Vec<ModeTokenSpec> {
        let mut specs = Vec::with_capacity(sets.len());
        for (valid, reserved, externals) in sets {
            let mut start_tokens = Vec::new();
            let mut after_tokens = Vec::new();
            let mut has_kw = false;
            let mut word_allowed = false;
            for &t in valid.iter().chain(reserved.iter().filter(|x| !valid.contains(x))) {
                let tid = usize::from(t);
                let is_kw = facts.keywords[tid];
                has_kw |= is_kw;
                if Some(tid) == facts.word {
                    word_allowed = true;
                }
                let ctx = if valid.contains(&t) { 2 } else { 1 };
                start_tokens.push(ModeTokenEntry {
                    token_idx: t,
                    is_keyword: is_kw,
                    context_rank: ctx,
                });
                if !grammar.tokens[tid].immediate {
                    after_tokens.push(ModeTokenEntry {
                        token_idx: t,
                        is_keyword: is_kw,
                        context_rank: ctx,
                    });
                }
            }
            if has_kw
                && !word_allowed
                && let Some(w) = facts.word
                && let Ok(wt) = u16::try_from(w)
            {
                start_tokens.push(ModeTokenEntry {
                    token_idx: wt,
                    is_keyword: false,
                    context_rank: 2,
                });
                if !grammar.tokens[w].immediate {
                    after_tokens.push(ModeTokenEntry {
                        token_idx: wt,
                        is_keyword: false,
                        context_rank: 2,
                    });
                }
            }
            specs.push(ModeTokenSpec {
                start_tokens,
                after_tokens,
                strict_valid: valid.clone(),
                widened_tokens: Vec::new(),
                external_mask: externals.clone(),
                has_keywords: has_kw,
                word_allowed,
                only_punctuation: false,
                is_error_mode: false,
                is_word_mode: false,
            });
        }
        specs
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn partitioned_fallback_splits_modes_under_reduced_max_states() {
        let grammar_json = r#"{
            "name": "partition_ctrl",
            "rules": {
                "root": {
                    "type": "CHOICE",
                    "members": [
                        {"type": "STRING", "value": "aa"},
                        {"type": "STRING", "value": "bb"},
                        {"type": "STRING", "value": "dd"},
                        {"type": "STRING", "value": "ee"}
                    ]
                }
            }
        }"#;
        let budget = Budget::new(CompileLimits::default());
        let Ok(input) = load::from_json(grammar_json, &budget) else {
            panic!("load failed");
        };
        let Ok(grammar) = prepare::prepare(&input, &budget) else {
            panic!("prepare failed");
        };
        let Ok(vocab) = vocab::number(&grammar, &budget) else {
            panic!("vocab failed");
        };
        let Ok((automaton, _)) = crate::resolve::build_with_vocab(&grammar, &vocab, &budget) else {
            panic!("resolve failed");
        };
        let end = vocab.id(crate::grammar::Sym::END).unwrap_or(crate::language::END);
        let Ok(facts) = TokenFacts::new(
            &grammar,
            &budget,
            "lexgen",
            |i| {
                vocab
                    .id(crate::grammar::Sym::terminal(u16::try_from(i).unwrap_or(0)))
                    .ok_or_else(|| error("absent terminal symbol"))
            },
            end,
        ) else {
            panic!("facts failed");
        };
        let token_count = facts.starts.len().min(4);
        assert_eq!(token_count, 4);
        let mut sets: Vec<TokenSet> = (0..token_count)
            .map(|i| (vec![u16::try_from(i).unwrap_or(0)], Vec::new(), Vec::new()))
            .collect();
        let err_tokens: Vec<u16> = vec![0, 1];
        sets.push((err_tokens, Vec::new(), Vec::new()));
        let mut specs = mode_specs_from_build(&grammar, &facts, &sets);
        let err_idx = u16::try_from(token_count).unwrap_or(4);
        specs[token_count].is_error_mode = true;
        let limits = PartitionLimits {
            max_states: 6,
            max_cells: 64,
            ..PartitionLimits::default()
        };
        let Ok(unified) = build_unified_dfa_with_limits(
            &grammar,
            &facts,
            &specs,
            err_idx,
            None,
            limits,
            &budget,
        ) else {
            panic!("partitioned build failed");
        };
        assert!(unified.partitions.len() >= 2);
        for part in &unified.partitions {
            assert!(part.state_count <= 6);
        }

        let Ok(built) = super::super::build(&grammar, &automaton, &vocab, None, None, &budget)
        else {
            panic!("lexgen build failed");
        };
        let mut tables = built.tables;
        assert!(tables.has_unified_dfa());
        assert_eq!(tables.unified.partitions.len(), 1);
        let fast = next_token_with_control(&tables, 0, b"aa", 0, None);
        let direct = next_token_unified_direct(&tables, 0, b"aa", 0, None, None).map(|(t, _)| t);
        assert_eq!(fast, direct);

        // Install the multi-partition UnifiedDfa and verify partitioned direct lookup
        // across modes landing in distinct partitions.
        tables.unified = unified;
        tables.modes = (0..=4)
            .map(|_| Mode {
                start: DEAD,
                after_separator: DEAD,
                word_allowed: false,
                word_allowed_after_separator: false,
                separators: false,
                eof: Eof::Reject,
                keywords: DEAD,
                keywords_after_separator: DEAD,
                invalid_atoms: true,
                recheck_rejected: false,
            })
            .collect();
        tables.error_mode = err_idx;
        for (mode_id, sample) in [(0_u16, b"aa"), (1, b"bb"), (2, b"dd"), (3, b"ee")] {
            let sym_idx = usize::from(mode_id);
            let tok = next_token_unified_direct(&tables, mode_id, sample, 0, None, None);
            assert_eq!(tok.map(|(t, _)| t.symbol), Some(facts.symbols[sym_idx]));
        }
        // Prefix-blocked check: mode 0 has "aa", recovery mask includes mode 1's "bb".
        let rec = next_token_unified_recovery(
            &tables,
            0,
            b"bb",
            0,
            |_| false,
            false,
            None,
            &mut crate::lexer::ReachMemo::default(),
        );
        assert_eq!(rec.map(|m| m.token.symbol), Some(facts.symbols[1]));
    }

    #[test]
    #[allow(clippy::expect_used, clippy::too_many_lines)]
    fn widened_portable_flags_stay_distinct_across_shared_symbol_modes_and_partitions() {
        let grammar_json = r#"{
            "name": "widened_portable_distinct",
            "word": "id",
            "extras": [{"type": "PATTERN", "value": "[ \\t]+"}],
            "rules": {
                "doc": {
                    "type": "CHOICE",
                    "members": [
                        {
                            "type": "SEQ",
                            "members": [
                                {"type": "STRING", "value": "kk"},
                                {"type": "STRING", "value": "="},
                                {"type": "SYMBOL", "name": "id"}
                            ]
                        },
                        {
                            "type": "SEQ",
                            "members": [
                                {"type": "STRING", "value": "pp"},
                                {"type": "SYMBOL", "name": "id"},
                                {"type": "STRING", "value": ";"}
                            ]
                        },
                        {
                            "type": "SEQ",
                            "members": [
                                {"type": "STRING", "value": "qq"},
                                {"type": "SYMBOL", "name": "sep_a"}
                            ]
                        },
                        {
                            "type": "SEQ",
                            "members": [
                                {"type": "STRING", "value": "rr"},
                                {"type": "STRING", "value": "!"}
                            ]
                        },
                        {
                            "type": "SEQ",
                            "members": [
                                {"type": "STRING", "value": "ss"},
                                {"type": "SYMBOL", "name": "sep_b"}
                            ]
                        },
                        {
                            "type": "SEQ",
                            "members": [
                                {"type": "STRING", "value": "tt"},
                                {"type": "SYMBOL", "name": "rival"}
                            ]
                        }
                    ]
                },
                "rival": {"type": "PATTERN", "value": " @@@@@@| %%%%%%"},
                "sep_a": {"type": "STRING", "value": " @@@@@@"},
                "sep_b": {"type": "STRING", "value": " $$$$$$"},
                "id": {"type": "PATTERN", "value": "[a-z]+"}
            }
        }"#;
        let budget = Budget::new(CompileLimits::default());
        let input = load::from_json(grammar_json, &budget).expect("load");
        let grammar = prepare::prepare(&input, &budget).expect("prepare");
        let vocab = vocab::number(&grammar, &budget).expect("vocab");
        let (automaton, _) =
            crate::resolve::build_with_vocab(&grammar, &vocab, &budget).expect("resolve");

        // Compile full Language + roundtrip through Language::from_bytes to verify packed & unpacked agreement.
        let compiled = crate::compile_grammar_json(grammar_json, None).expect("compile");
        let loaded = crate::Language::from_bytes(&compiled.to_bytes()).expect("roundtrip");
        for (source, kind) in [(b"qq @@@@@@", "sep_a"), (b"tt @@@@@@", "rival")] {
            for language in [&compiled, &loaded] {
                let tree = crate::parse::parse(language, source);
                assert!(!tree.root().has_error());
                assert_eq!(tree.root().child(1).expect("spelling").kind(), kind);
            }
        }
        let eq_sym = (0..compiled.symbol_count())
            .find_map(|idx| {
                let id = u16::try_from(idx).ok()?;
                (compiled.symbol_name(id) == "=").then_some(id)
            })
            .expect("eq symbol");

        // Locate mode accepting `=` strictly (`strict_valid`) vs mode widening `=`.
        let mut native_mode = None;
        let mut widened_mode = None;
        for st in 0..compiled.table.state_count() {
            let Ok(sid) = u32::try_from(st) else {
                continue;
            };
            let Some((m, _)) = compiled.table.modes(sid) else {
                continue;
            };
            if let Some((tok, _)) = next_token_unified_direct(&compiled.lexer, m, b"=", 0, None, None)
                && tok.symbol == eq_sym
            {
                let is_widened = crate::lexer::unified_direct_is_widened_portable(
                    &compiled.lexer,
                    m,
                    b"=",
                    0,
                    tok,
                    None,
                    &mut crate::lexer::ReachMemo::default(),
                );
                if compiled.table.actions(sid, eq_sym).is_empty() {
                    widened_mode = Some((m, tok));
                    assert!(
                        is_widened,
                        "widened `=` mode {m} must preserve FLAG_WIDENED_PORTABLE distinctly"
                    );
                } else {
                    native_mode = Some((m, tok));
                    assert!(
                        !is_widened,
                        "native `=` mode {m} must not carry FLAG_WIDENED_PORTABLE"
                    );
                }
            }
        }
        let (n_mode, n_tok) = native_mode.expect("native eq mode");
        let (w_mode, w_tok) = widened_mode.expect("widened eq mode");
        assert!(!crate::lexer::unified_direct_is_widened_portable(
            &loaded.lexer,
            n_mode,
            b"=",
            0,
            n_tok,
            None,
            &mut crate::lexer::ReachMemo::default(),
        ));
        assert!(crate::lexer::unified_direct_is_widened_portable(
            &loaded.lexer,
            w_mode,
            b"=",
            0,
            w_tok,
            None,
            &mut crate::lexer::ReachMemo::default(),
        ));

        // Verify tight PartitionLimits preserves distinct flags when modes split across partitions.
        let total_states = compiled
            .lexer
            .unified
            .partitions
            .first()
            .map_or(16, |p| usize::try_from(p.state_count).unwrap_or(16));
        let part_built = (4..total_states.saturating_mul(4))
            .rev()
            .find_map(|cap| {
                super::super::build_with_unified_max_states(
                    &grammar,
                    &automaton,
                    &vocab,
                    None,
                    None,
                    cap,
                    &budget,
                )
                .ok()
                .filter(|b| b.tables.unified_partitions_len() >= 2)
            })
            .expect("partitioned build");
        assert!(part_built.tables.unified_partitions_len() >= 2);
        assert!(!crate::lexer::unified_direct_is_widened_portable(
            &part_built.tables,
            n_mode,
            b"=",
            0,
            n_tok,
            None,
            &mut crate::lexer::ReachMemo::default(),
        ));
        assert!(crate::lexer::unified_direct_is_widened_portable(
            &part_built.tables,
            w_mode,
            b"=",
            0,
            w_tok,
            None,
            &mut crate::lexer::ReachMemo::default(),
        ));

        let tight = Budget::new(CompileLimits {
            max_work: 1,
            ..CompileLimits::default()
        });
        assert!(super::super::build(&grammar, &automaton, &vocab, None, None, &tight).is_err());
    }

    #[test]
    fn masked_walk_stops_once_no_admitted_accept_is_reachable() {
        use crate::control::{Invocation, RefusalKind};
        let grammar = r#"{
            "name": "long_rival",
            "rules": {
                "root": { "type": "REPEAT", "content": { "type": "CHOICE", "members": [
                    { "type": "SEQ", "members": [{ "type": "STRING", "value": "a" }, { "type": "SYMBOL", "name": "id" }] },
                    { "type": "SEQ", "members": [{ "type": "STRING", "value": "b" }, { "type": "SYMBOL", "name": "blob" }] }
                ] } },
                "id": { "type": "PATTERN", "value": "[x-z]+" },
                "blob": { "type": "PATTERN", "value": "x[^;]*;" }
            }
        }"#;
        let Ok(compiled) = crate::compile_grammar_json(grammar, None) else {
            panic!("compile failed");
        };
        let Ok(reloaded) = crate::Language::from_bytes(&compiled.to_bytes()) else {
            panic!("reload failed");
        };
        let src = format!("xy{}", " q".repeat(16_384));
        let fuel = 4096;
        for language in [&compiled, &reloaded] {
            let lexer = &language.lexer;
            let (mut short, mut refused) = (0, 0);
            let modes = u16::try_from(lexer.modes.len()).unwrap_or(u16::MAX);
            for mode in 0..modes {
                let starved = Invocation::new(fuel);
                let bounded =
                    next_token_unified_direct(lexer, mode, src.as_bytes(), 0, Some(&starved), None);
                let unlimited = next_token_unified_direct(lexer, mode, src.as_bytes(), 0, None, None);
                match starved.failure() {
                    None => {
                        assert_eq!(bounded, unlimited);
                        if let Some((token, _)) = unlimited {
                            assert_eq!((token.start, token.end), (0, 2));
                            short += 1;
                        }
                    }
                    Some(refusal) => {
                        assert_eq!(refusal.kind, RefusalKind::Fuel);
                        assert_eq!(bounded, None);
                        refused += 1;
                    }
                }
            }
            assert!(short > 0, "a mode admitting only the short token stops early");
            assert!(refused > 0, "a mode admitting the long token walks on and refuses");
        }
    }
}
