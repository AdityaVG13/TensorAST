//! Global subset interning shares prefixes/suffixes across lexical modes.
//! All construction has explicit state/cell/work budgets. The optional Moore
//! refinement is bounded too: if it is expensive we keep the correct, shared
//! DFA, never an incompletely refined (and therefore incorrect) quotient.

use super::{facts, nfa::Nfa};
use crate::compile::CompileError;
use crate::lexer::{Accept, DEAD};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

pub(super) const MAX_STATES: usize = 131_072;
pub(super) const MAX_CELLS: usize = 16_777_216;
pub(super) const MAX_WORK: usize = 100_000_000;
const MAX_CACHED_CLOSURE: usize = 2_000_000;
pub(super) const MAX_SUBSET_CELLS: usize = 4_194_304;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Config {
    pub(super) node: usize,
    pub(super) token: crate::language::SymbolId,
    // Tie priority within a lexical context; never changes precedence or length.
    pub(super) preference: u8,
    pub(super) keyword: bool,
    // Separator copies restart only their own mode's non-immediate tokens.
    pub(super) separator: Option<u16>,
    // Recovery starts suppress nullable acceptance until a token byte is read.
    pub(super) nonempty: bool,
    // True only until the first token byte after an extra. Such a path cannot
    // replace an already accepted different token without consuming its prefix.
    pub(super) restart: bool,
}

/// What a product walk does with a newly reached state pair.
pub(super) enum Visit {
    Skip,
    Enter,
    Found,
}

/// Reused per-state scratch for [`Dfa::finish_within`]: one push buffer per
/// byte class plus the deduplicated classes written this state, so no
/// per-state `vec![...; width]` allocation happens after the first state.
/// `marked` and `epoch` deduplicate touches; `touched` makes clearing O(touched).
struct FinishScratch {
    moves: Vec<Vec<Config>>,
    consuming: Vec<bool>,
    ordinary: Vec<bool>,
    touched: Vec<usize>,
    marked: Vec<u32>,
    epoch: u32,
}

impl FinishScratch {
    fn mark(&mut self, class: usize) {
        if self.marked[class] != self.epoch {
            self.marked[class] = self.epoch;
            self.touched.push(class);
        }
    }
}

pub(super) struct Dfa {
    nfa: Nfa,
    pub(super) classes: [u8; 256],
    pub(super) width: usize,
    pub(super) rows: Vec<Vec<u32>>,
    pub(super) accepts: Vec<Option<Accept>>,
    pub(super) skips: Vec<Vec<bool>>,
    restarts: Vec<Vec<Config>>,
    /// Highest precedence each token symbol accepts with.
    precedence: HashMap<crate::language::SymbolId, i32>,
    /// States returned by [`Dfa::start`]: a token begins there, so an accept
    /// in one of them is an empty match.
    initial: HashSet<u32>,
    /// Each subset is stored once; both maps share it, so interning costs one
    /// buffer instead of a retained copy plus a key clone. `Dfa` is single-threaded
    /// (`Budget` is `Rc`-based), so `Rc` adds no new requirement.
    subsets: Vec<Rc<[Config]>>,
    interned: HashMap<Rc<[Config]>, u32>,
    closures: HashMap<Config, Vec<Config>>,
    /// Reused `closure_one` scratch: empty on every return, so reuse is
    /// unobservable outside `closures`.
    closure_visited: HashSet<Config>,
    closure_stack: Vec<Config>,
    cached_cells: usize,
    subset_cells: usize,
    cursor: usize,
    work: usize,
    finish_scratch: FinishScratch,
    /// Memoized [`Dfa::intersects`] and [`Dfa::subset_of`] results across
    /// unchanged DFA states. Every `&mut self` mutation clears this map so
    /// hits stay identical to fresh deterministic walks (tag 0 = symmetric
    /// `intersects`, tag 1 = ordered `subset_of`).
    pair_walks: RefCell<HashMap<(u32, u32, u8), bool>>,
}

fn error(detail: impl Into<String>) -> CompileError {
    CompileError::new("lexgen", detail)
}

/// Exact byte coverage, including both endpoints, split across four words.
fn byte_words(edge: &super::nfa::Edge) -> impl Iterator<Item = (usize, u64)> {
    let lo = usize::from(edge.lo);
    let hi = usize::from(edge.hi);
    (lo / 64..=hi / 64).map(move |word| {
        let start = lo.saturating_sub(word * 64);
        let end = hi.min(word * 64 + 63) - word * 64;
        (word, (u64::MAX << start) & (u64::MAX >> (63 - end)))
    })
}

impl Dfa {
    pub(super) fn new(nfa: Nfa) -> Result<Self, CompileError> {
        let mut boundaries = [false; 257];
        boundaries[0] = true;
        boundaries[256] = true;
        for node in &nfa.nodes {
            nfa.budget.work(nfa.stage, 1 + node.edges.len())?;
            for edge in &node.edges {
                boundaries[usize::from(edge.lo)] = true;
                boundaries[usize::from(edge.hi) + 1] = true;
            }
        }
        let mut classes = [0; 256];
        let mut width = 0usize;
        for byte in 0..256 {
            if boundaries[byte] {
                width += 1;
            }
            classes[byte] = u8::try_from(width - 1).unwrap_or(u8::MAX);
        }
        let mut precedence = HashMap::new();
        for node in &nfa.nodes {
            if let Some(accept) = node.accept {
                let entry = precedence.entry(accept.symbol).or_insert(accept.precedence);
                *entry = (*entry).max(accept.precedence);
            }
        }
        Ok(Self {
            nfa,
            precedence,
            classes,
            width,
            rows: Vec::new(),
            accepts: Vec::new(),
            skips: Vec::new(),
            restarts: Vec::new(),
            initial: HashSet::new(),
            subsets: Vec::new(),
            interned: HashMap::new(),
            closures: HashMap::new(),
            closure_visited: HashSet::new(),
            closure_stack: Vec::new(),
            cached_cells: 0,
            subset_cells: 0,
            cursor: 0,
            work: 0,
            finish_scratch: FinishScratch {
                moves: Vec::new(),
                consuming: Vec::new(),
                ordinary: Vec::new(),
                touched: Vec::new(),
                marked: Vec::new(),
                epoch: 1,
            },
            pair_walks: RefCell::new(HashMap::new()),
        })
    }

    pub(super) fn nfa(&self) -> &Nfa {
        &self.nfa
    }

    fn spend(&mut self, amount: usize) -> Result<(), CompileError> {
        Self::spend_on(&self.nfa, &mut self.work, amount)
    }

    fn spend_on(nfa: &Nfa, work: &mut usize, amount: usize) -> Result<(), CompileError> {
        nfa.budget.work(nfa.stage, amount)?;
        *work = work.saturating_add(amount);
        if *work > MAX_WORK {
            return Err(error(format!(
                "DFA construction exceeds {MAX_WORK} work units"
            )));
        }
        Ok(())
    }

    fn closure_one(&mut self, seed: Config) -> Result<Vec<Config>, CompileError> {
        if let Some(result) = self.closures.get(&seed) {
            self.nfa.budget.work(self.nfa.stage, result.len())?;
            self.nfa
                .budget
                .alloc(self.nfa.stage, result.len(), size_of::<Config>())?;
            return Ok(result.clone());
        }
        self.nfa
            .budget
            .alloc(self.nfa.stage, 1, size_of::<Config>())?;
        let mut visited = std::mem::take(&mut self.closure_visited);
        let mut stack = std::mem::take(&mut self.closure_stack);
        visited.clear();
        stack.clear();
        stack.push(seed);
        let mut result = Vec::new();
        while let Some(config) = stack.pop() {
            self.nfa.budget.work(self.nfa.stage, 1)?;
            self.nfa
                .budget
                .alloc(self.nfa.stage, 1, size_of::<Config>() * 3)?;
            if !visited.insert(config) {
                continue;
            }
            self.spend(1)?;
            let node = &self.nfa.nodes[config.node];
            if node.accept.is_some() || !node.edges.is_empty() {
                result.push(config);
            }
            if let Some(mode) = config.separator
                && node.accept.is_some()
            {
                self.nfa.budget.alloc(
                    self.nfa.stage,
                    self.restarts[usize::from(mode)].len(),
                    size_of::<Config>(),
                )?;
                stack.extend(self.restarts[usize::from(mode)].iter().copied());
            }
            for &target in &node.epsilon {
                self.nfa
                    .budget
                    .alloc(self.nfa.stage, 1, size_of::<Config>())?;
                stack.push(Config {
                    node: target,
                    ..config
                });
            }
        }
        visited.clear();
        self.closure_visited = visited;
        self.closure_stack = stack;
        self.nfa.budget.work(
            self.nfa.stage,
            result
                .len()
                .saturating_mul(result.len().checked_ilog2().unwrap_or(0) as usize + 1),
        )?;
        result.sort_unstable();
        if self.cached_cells + result.len() <= MAX_CACHED_CLOSURE {
            self.cached_cells += result.len();
            self.nfa
                .budget
                .alloc(self.nfa.stage, result.len(), size_of::<Config>())?;
            self.nfa
                .budget
                .alloc(self.nfa.stage, 1, size_of::<(Config, Vec<Config>)>() * 2)?;
            self.nfa.budget.cells(self.nfa.stage, result.len())?;
            self.closures.insert(seed, result.clone());
        }
        Ok(result)
    }

    fn closure(&mut self, mut seeds: Vec<Config>) -> Result<Vec<Config>, CompileError> {
        self.nfa.budget.work(
            self.nfa.stage,
            seeds
                .len()
                .saturating_mul(seeds.len().checked_ilog2().unwrap_or(0) as usize + 1),
        )?;
        seeds.sort_unstable();
        seeds.dedup();
        let mut result = Vec::new();
        for seed in seeds {
            let closed = self.closure_one(seed)?;
            self.nfa
                .budget
                .alloc(self.nfa.stage, closed.len(), size_of::<Config>())?;
            result.extend(closed);
        }
        self.nfa.budget.work(
            self.nfa.stage,
            result
                .len()
                .saturating_mul(result.len().checked_ilog2().unwrap_or(0) as usize + 1),
        )?;
        result.sort_unstable();
        result.dedup();
        Ok(result)
    }

    /// Pure extras are alternative prefix paths, not an unconditional pre-pass.
    /// CLI w2d-separators/nullable: even a negative-priority or empty token can
    /// stop a skip-only continuation; overlapping token/extra paths stay live.
    pub(super) fn separated_start(
        &mut self,
        mut ordinary: Vec<Config>,
        after: Vec<Config>,
        separators: &[Config],
    ) -> Result<u32, CompileError> {
        if separators.is_empty() {
            return self.start(ordinary);
        }
        let mode = u16::try_from(self.restarts.len())
            .map_err(|_| error("more than 65536 separator contexts"))?;
        self.nfa
            .budget
            .work(self.nfa.stage, after.len().saturating_add(separators.len()))?;
        self.nfa
            .budget
            .alloc(self.nfa.stage, separators.len(), size_of::<Config>() * 3)?;
        self.nfa
            .budget
            .alloc(self.nfa.stage, after.len(), size_of::<Config>())?;
        self.nfa
            .budget
            .alloc(self.nfa.stage, 1, size_of::<Vec<Config>>())?;
        let separators: Vec<_> = separators
            .iter()
            .map(|&seed| Config {
                separator: Some(mode),
                ..seed
            })
            .collect();
        let mut restart: Vec<_> = after
            .into_iter()
            .map(|config| Config {
                restart: true,
                ..config
            })
            .collect();
        restart.extend(separators.iter().copied());
        self.restarts.push(restart);
        ordinary.extend(separators);
        self.start(ordinary)
    }

    pub(super) fn start(&mut self, seeds: Vec<Config>) -> Result<u32, CompileError> {
        let state = self.state(seeds)?;
        if state != DEAD {
            self.nfa
                .budget
                .alloc(self.nfa.stage, 1, size_of::<u32>() * 2)?;
            self.initial.insert(state);
        }
        Ok(state)
    }

    fn state(&mut self, seeds: Vec<Config>) -> Result<u32, CompileError> {
        let mut subset = self.closure(seeds)?;
        self.nfa
            .budget
            .work(self.nfa.stage, subset.len().saturating_mul(3))?;
        if let Some((accepted, preference)) = self.best(&subset, true)
            && subset.iter().any(|c| c.restart)
        {
            // CLI token_origins/token_space: an accepted newline cannot become
            // the comment after it. A restarted path for the *same* token may
            // still extend it (e.g. / / overlapping a whitespace extra), and so
            // may a token of higher precedence, whose span then keeps the read
            // separators (bash oracle `" ${x} "`: `${` 6-9 and `"` 11-13 beat
            // the prec -1 string_content ` `; `${a%% }` keeps the prec 0
            // whitespace token before `}`).
            // A restarted path also survives while it reads the same byte as
            // a live ordinary token (lua `-- --`: the literal `--` 2-5 keeps
            // the space and ties comment_content ` --`; perl `# #`); a
            // restart-only continuation is cut in `finish_within`.
            // An immediate accept has claimed the would-be separator as a
            // token. A shared next byte alone cannot restart past that accept.
            let shares_prefix = !facts::is_immediate(preference);
            // Only restarted paths consume this intersection evidence. Most
            // subsets have none; copying their Unicode edges buys no evidence.
            // The union needs only 256 bits, not copies of every live edge.
            // Charge the extra restart-presence scan and every visited word.
            self.nfa.budget.work(self.nfa.stage, subset.len())?;
            let nodes = &self.nfa.nodes;
            let mut live = [0u64; 4];
            for c in subset
                .iter()
                .filter(|c| shares_prefix && c.separator.is_none() && !c.restart)
            {
                self.nfa
                    .budget
                    .work(self.nfa.stage, nodes[c.node].edges.len())?;
                for edge in &nodes[c.node].edges {
                    for (word, bits) in byte_words(edge) {
                        self.nfa.budget.work(self.nfa.stage, 1)?;
                        live[word] |= bits;
                    }
                }
            }
            let mut written = 0;
            for read in 0..subset.len() {
                let c = subset[read];
                let mut keep = !c.restart || self.outlives(&c, accepted);
                if !keep && shares_prefix {
                    'edges: for edge in &nodes[c.node].edges {
                        self.nfa.budget.work(self.nfa.stage, 1)?;
                        for (word, bits) in byte_words(edge) {
                            self.nfa.budget.work(self.nfa.stage, 1)?;
                            if live[word] & bits != 0 {
                                keep = true;
                                break 'edges;
                            }
                        }
                    }
                }
                if keep {
                    subset[written] = c;
                    written += 1;
                }
            }
            subset.truncate(written);
        }
        if subset.is_empty() {
            return Ok(DEAD);
        }
        if let Some(&index) = self.interned.get(subset.as_slice()) {
            return Ok(index);
        }
        if self.rows.len() >= MAX_STATES || (self.rows.len() + 1) * self.width > MAX_CELLS {
            return Err(error(format!(
                "DFA exceeds {MAX_STATES} states or {MAX_CELLS} dense cells"
            )));
        }
        if self.subset_cells + subset.len() > MAX_SUBSET_CELLS {
            return Err(error(format!(
                "DFA subsets exceed {MAX_SUBSET_CELLS} configurations"
            )));
        }
        self.pair_walks.get_mut().clear();
        self.subset_cells += subset.len();
        self.nfa
            .budget
            .cells(self.nfa.stage, self.width + subset.len())?;
        self.nfa.budget.alloc(
            self.nfa.stage,
            self.width,
            size_of::<u32>() + size_of::<bool>(),
        )?;
        self.nfa
            .budget
            .alloc(self.nfa.stage, subset.len(), size_of::<Config>())?;
        self.nfa.budget.alloc(
            self.nfa.stage,
            1,
            size_of::<Option<Accept>>()
                + size_of::<Vec<u32>>()
                + size_of::<Vec<bool>>()
                + size_of::<Vec<Config>>() * 3,
        )?;
        let index = u32::try_from(self.rows.len()).unwrap_or(u32::MAX);
        self.accepts
            .push(self.best(&subset, false).map(|(accept, _)| accept));
        self.rows.push(vec![DEAD; self.width]);
        self.skips.push(vec![false; self.width]);
        let shared: Rc<[Config]> = Rc::from(subset);
        self.interned.insert(Rc::clone(&shared), index);
        self.subsets.push(shared);
        Ok(index)
    }

    fn best(&self, subset: &[Config], ordinary: bool) -> Option<(Accept, u8)> {
        subset
            .iter()
            .filter(|c| c.separator.is_none() && !c.nonempty && (!ordinary || !c.restart))
            .filter_map(|c| {
                let mut accept = self.nfa.nodes[c.node].accept?;
                // Keyword extraction prefers patterns over literal keywords;
                // ordinary lexing retains string-over-pattern specificity.
                if c.keyword {
                    accept.from_string = !accept.from_string;
                }
                Some((accept, c.preference))
            })
            .reduce(|a, b| {
                let wins = if a.0.precedence == b.0.precedence
                    && a.0.from_string == b.0.from_string
                    && a.1 != b.1
                {
                    b.1 > a.1
                } else {
                    b.0.outranks(a.0)
                };
                if wins { b } else { a }
            })
    }

    /// A restarted path that may replace `accepted` on its own: the same token
    /// or a higher-precedence one.
    fn outlives(&self, config: &Config, accepted: Accept) -> bool {
        config.token == accepted.symbol
            || self
                .precedence
                .get(&config.token)
                .is_some_and(|&p| p > accepted.precedence)
    }

    pub(super) fn finish(&mut self) -> Result<(), CompileError> {
        self.finish_within(usize::MAX).map(drop)
    }

    /// [`Dfa::finish`], stopping with `false` while more than `limit` states exist.
    pub(super) fn finish_within(&mut self, limit: usize) -> Result<bool, CompileError> {
        self.pair_walks.get_mut().clear();
        if self.finish_scratch.moves.len() != self.width {
            let width = self.width;
            self.nfa
                .budget
                .alloc(self.nfa.stage, width, size_of::<Vec<Config>>())?;
            self.nfa.budget.alloc(
                self.nfa.stage,
                width,
                size_of::<bool>() * 2 + size_of::<u32>() + size_of::<usize>(),
            )?;
            let scratch = &mut self.finish_scratch;
            scratch.moves.resize_with(width, Vec::new);
            scratch.consuming.resize(width, false);
            scratch.ordinary.resize(width, false);
            scratch.marked.resize(width, 0);
            scratch.touched.clear();
            scratch.epoch = 1;
        }
        while self.cursor < self.rows.len() {
            if self.rows.len() > limit {
                return Ok(false);
            }
            self.nfa.budget.work(self.nfa.stage, 1)?;
            let index = self.cursor;
            self.cursor += 1;
            let width = self.width;
            // Classes an ordinary token path reads: elsewhere a restarted
            // path that cannot outlive the accepted token is cut.
            let accepted = self.best(&self.subsets[index], true);
            let scratch = &mut self.finish_scratch;
            scratch.epoch = scratch.epoch.wrapping_add(1);
            if scratch.epoch == 0 {
                scratch.epoch = 1;
                scratch.marked.fill(0);
                self.nfa.budget.work(self.nfa.stage, width)?;
            }
            for config in &*self.subsets[index] {
                if config.separator.is_some() || config.restart {
                    continue;
                }
                for edge in &self.nfa.nodes[config.node].edges {
                    let lo = usize::from(self.classes[usize::from(edge.lo)]);
                    let hi = usize::from(self.classes[usize::from(edge.hi)]);
                    Self::spend_on(&self.nfa, &mut self.work, hi - lo + 1)?;
                    for class in lo..=hi {
                        scratch.mark(class);
                        scratch.ordinary[class] = true;
                    }
                }
            }
            for config in &*self.subsets[index] {
                self.nfa.budget.work(self.nfa.stage, 1)?;
                let cut = config.restart
                    && accepted.is_some_and(|(accept, _)| !self.outlives(config, accept));
                for edge in &self.nfa.nodes[config.node].edges {
                    let lo = usize::from(self.classes[usize::from(edge.lo)]);
                    let hi = usize::from(self.classes[usize::from(edge.hi)]);
                    Self::spend_on(&self.nfa, &mut self.work, hi - lo + 1)?;
                    self.nfa
                        .budget
                        .alloc(self.nfa.stage, hi - lo + 1, size_of::<Config>())?;
                    let scratch = &mut self.finish_scratch;
                    for class in lo..=hi {
                        if cut && !scratch.ordinary[class] {
                            continue;
                        }
                        if scratch.moves[class].is_empty() {
                            scratch.mark(class);
                        }
                        scratch.moves[class].push(Config {
                            node: edge.to,
                            nonempty: false,
                            restart: false,
                            ..*config
                        });
                        scratch.consuming[class] |= config.separator.is_none();
                    }
                }
            }
            for class in 0..width {
                if self.finish_scratch.moves[class].is_empty() {
                    continue;
                }
                let targets = std::mem::take(&mut self.finish_scratch.moves[class]);
                let skip = !self.finish_scratch.consuming[class];
                // A recognized token wins before a skip-only continuation,
                // including nullable content before a line break or EOF.
                // For an empty match the separator really competes by
                // precedence (CLI 0.25.10 scratch, n = /[0-9]*/ after `$`:
                // `$ 12` gives n(1-1) with extras /\s/ or token(prec(-2, /\s/)),
                // but n(2-4) with n at prec -1 or the extra at prec 1). Separator
                // precedence is not kept by prepare, so it is taken as 0. The
                // same law holds for a non-empty match: C `#define A \` + newline
                // skips `\`+newline, never a prec -1 preproc_arg `\`.
                if skip && self.accepts[index].is_some_and(|a| a.precedence >= 0) {
                    self.finish_scratch.moves[class] = targets;
                    continue;
                }
                self.rows[index][class] = self.state(targets)?;
                self.skips[index][class] = skip;
            }
            let scratch = &mut self.finish_scratch;
            for &class in &scratch.touched {
                scratch.moves[class].clear();
                scratch.consuming[class] = false;
                scratch.ordinary[class] = false;
            }
            scratch.touched.clear();
        }
        Ok(true)
    }

    /// Depth-first search over state pairs advanced by one shared byte class,
    /// expanding `from` first. The left state must stay live; the right one
    /// may be DEAD. `Some(found)`, or `None` once more than `limit` pairs
    /// were reached.
    pub(super) fn walk(
        &self,
        from: Vec<(u32, u32)>,
        limit: usize,
        mut visit: impl FnMut(&Self, u32, u32) -> Result<Visit, CompileError>,
    ) -> Result<Option<bool>, CompileError> {
        let mut seen = HashSet::new();
        let mut stack = from;
        while let Some((a, b)) = stack.pop() {
            self.nfa.budget.work(self.nfa.stage, self.width)?;
            for class in 0..self.width {
                let next_a = self.rows[a as usize][class];
                if next_a == DEAD {
                    continue;
                }
                let next_b = if b == DEAD {
                    DEAD
                } else {
                    self.rows[b as usize][class]
                };
                if !seen.insert((next_a, next_b)) {
                    continue;
                }
                if seen.len() > limit {
                    return Ok(None);
                }
                self.nfa
                    .budget
                    .alloc(self.nfa.stage, 1, size_of::<(u32, u32)>() * 3)?;
                match visit(self, next_a, next_b)? {
                    Visit::Skip => {}
                    Visit::Enter => stack.push((next_a, next_b)),
                    Visit::Found => return Ok(Some(true)),
                }
            }
        }
        Ok(Some(false))
    }

    /// [`Dfa::walk`] capped at the DFA state limit; exceeding it refuses.
    pub(super) fn search(
        &self,
        from: Vec<(u32, u32)>,
        visit: impl FnMut(&Self, u32, u32) -> Result<Visit, CompileError>,
    ) -> Result<bool, CompileError> {
        self.walk(from, MAX_STATES, visit)?
            .ok_or_else(|| error(format!("DFA product walk exceeds {MAX_STATES} state pairs")))
    }

    /// The tokens with a live path through `state`, each with whether it
    /// accepts there.
    pub(super) fn members(
        &self,
        state: u32,
    ) -> impl Iterator<Item = (crate::language::SymbolId, bool)> + '_ {
        self.subsets[state as usize].iter().map(|c| {
            (
                c.token,
                !c.nonempty && self.nfa.nodes[c.node].accept.is_some(),
            )
        })
    }

    /// A complete separator run ends in `state`.
    pub(super) fn completes_separator(&self, state: u32) -> bool {
        self.subsets[state as usize]
            .iter()
            .any(|c| c.separator.is_some() && self.nfa.nodes[c.node].accept.is_some())
    }

    /// The bytes on which `state` has a successor.
    pub(super) fn first_bytes(&self, state: u32) -> [u64; 4] {
        let mut bytes = [0; 4];
        if state != DEAD {
            for byte in 0..256 {
                if self.rows[state as usize][usize::from(self.classes[byte])] != DEAD {
                    bytes[byte / 64] |= 1 << (byte % 64);
                }
            }
        }
        bytes
    }

    /// Inclusion, not just "has a word-like prefix": an extracted keyword's
    /// entire language must fit inside the word token's language. This also
    /// admits finite PATTERN alternatives, as observed with /if|else/.
    fn memoized_pair_walk(
        &self,
        key: (u32, u32, u8),
        walk: impl FnOnce() -> Result<bool, CompileError>,
    ) -> Result<bool, CompileError> {
        if let Ok(cache) = self.pair_walks.try_borrow()
            && let Some(&hit) = cache.get(&key)
        {
            return Ok(hit);
        }
        let found = walk()?;
        self.nfa
            .budget
            .alloc(self.nfa.stage, 1, size_of::<((u32, u32, u8), bool)>())?;
        if let Ok(mut cache) = self.pair_walks.try_borrow_mut() {
            cache.insert(key, found);
        }
        Ok(found)
    }

    pub(super) fn subset_of(&self, token: u32, word: u32) -> Result<bool, CompileError> {
        let escapes = |dfa: &Self, a: u32, b: u32| {
            dfa.accepts[a as usize].is_some() && (b == DEAD || dfa.accepts[b as usize].is_none())
        };
        if token == DEAD {
            return Ok(true);
        }
        if escapes(self, token, word) {
            return Ok(false);
        }
        self.memoized_pair_walk((token, word, 1), || {
            Ok(!self.search(vec![(token, word)], |dfa, a, b| {
                Ok(if escapes(dfa, a, b) {
                    Visit::Found
                } else {
                    Visit::Enter
                })
            })?)
        })
    }

    /// Whether two standalone token languages accept a common complete word.
    /// Used only before lexical pruning; aliases and token names are irrelevant.
    pub(super) fn intersects(&self, a: u32, b: u32) -> Result<bool, CompileError> {
        let both = |dfa: &Self, a: u32, b: u32| {
            dfa.accepts[a as usize].is_some() && dfa.accepts[b as usize].is_some()
        };
        if a == DEAD || b == DEAD {
            return Ok(false);
        }
        if both(self, a, b) {
            return Ok(true);
        }
        self.memoized_pair_walk((a.min(b), a.max(b), 0), || {
            self.search(vec![(a, b)], |dfa, a, b| {
                Ok(if b == DEAD {
                    Visit::Skip
                } else if both(dfa, a, b) {
                    Visit::Found
                } else {
                    Visit::Enter
                })
            })
        })
    }

    /// Whether a nonempty spelling and a token can share their whole shorter
    /// prefix. A successor may end inside the residual OR continue beyond it.
    /// Nullable acceptance alone cannot establish a consumed-token boundary.
    pub(super) fn overlaps_nonempty_prefix(
        &self,
        mut state: u32,
        bytes: &[u8],
    ) -> Result<bool, CompileError> {
        for &byte in bytes {
            self.nfa.budget.work(self.nfa.stage, 1)?;
            if state == DEAD {
                return Ok(false);
            }
            state = self.rows[state as usize][usize::from(self.classes[usize::from(byte)])];
            if state != DEAD && self.accepts[state as usize].is_some() {
                return Ok(true);
            }
        }
        if bytes.is_empty() {
            Ok(false)
        } else {
            // Reuse the charged DFA reachability search. A live prefix whose
            // remaining language is empty is not a possible following token.
            self.intersects(state, state)
        }
    }

    /// An empty match wins ties. Where a token can begin, a nullable token A
    /// that is accepted there beats every consuming edge that does not extend
    /// A itself and leads only to tokens of precedence <= A's. Evidence (bg-250
    /// scratch `sv2`, oracle): after `$`, `$ab` lexes the nullable special
    /// variable (empty) then ERROR, and `${ab}` lexes it empty then `{`;
    /// wrapping the nullable token in `token(prec(-1, ...))` restores the
    /// longer `ab` / `{` match. CSS `''` (nullable content before the closer)
    /// is the same law. A start state that is also reached by consuming bytes
    /// is left alone: its edges also serve nonempty matches.
    pub(super) fn prefer_empty(&mut self) -> Result<(), CompileError> {
        if self.initial.is_empty() {
            return Ok(());
        }
        self.pair_walks.get_mut().clear();
        let mut precedence: HashMap<crate::language::SymbolId, i32> = HashMap::new();
        for node in &self.nfa.nodes {
            self.nfa.budget.work(self.nfa.stage, 1)?;
            if let Some(accept) = node.accept {
                let entry = precedence.entry(accept.symbol).or_insert(accept.precedence);
                *entry = (*entry).max(accept.precedence);
            }
        }
        self.nfa
            .budget
            .alloc(self.nfa.stage, self.rows.len(), size_of::<bool>())?;
        let mut targeted = vec![false; self.rows.len()];
        for row in &self.rows {
            self.nfa.budget.work(self.nfa.stage, row.len())?;
            for &target in row {
                if target != DEAD {
                    targeted[target as usize] = true;
                }
            }
        }
        let mut initial: Vec<u32> = self.initial.iter().copied().collect();
        initial.sort_unstable();
        for state in initial {
            let state = state as usize;
            let Some(accept) = self.accepts[state] else {
                continue;
            };
            if targeted[state] || self.subsets[state].first().is_some_and(|c| c.keyword) {
                continue;
            }
            for class in 0..self.width {
                let target = self.rows[state][class];
                if target == DEAD || self.skips[state][class] {
                    continue;
                }
                let subset = &self.subsets[target as usize];
                self.nfa.budget.work(self.nfa.stage, subset.len())?;
                let loses = subset.iter().filter(|c| c.separator.is_none()).all(|c| {
                    c.token != accept.symbol
                        && precedence
                            .get(&c.token)
                            .is_none_or(|&p| p <= accept.precedence)
                });
                if loses {
                    self.rows[state][class] = DEAD;
                }
            }
        }
        Ok(())
    }

    pub(super) fn prune_priorities(&mut self) -> Result<(), CompileError> {
        // Once a high-priority token accepts, lower-priority continuations can
        // never improve it. Remove those edges at compile time, rather than
        // making the hot loop scan an arbitrarily long losing identifier.
        // Exact keyword matching must NOT prune a shorter keyword's suffixes.
        self.pair_walks.get_mut().clear();
        self.nfa.budget.alloc(
            self.nfa.stage,
            self.rows.len(),
            size_of::<Vec<usize>>() + size_of::<i32>() + size_of::<usize>(),
        )?;
        let mut predecessors = vec![Vec::new(); self.rows.len()];
        let mut seen_from = vec![usize::MAX; self.rows.len()];
        for (state, row) in self.rows.iter().enumerate() {
            self.nfa.budget.work(self.nfa.stage, row.len())?;
            self.nfa
                .budget
                .alloc(self.nfa.stage, row.len(), size_of::<usize>())?;

            for &target in row {
                if target != DEAD && seen_from[target as usize] != state {
                    seen_from[target as usize] = state;
                    predecessors[target as usize].push(state);
                }
            }
        }
        let mut maximum = vec![i32::MIN; self.rows.len()];
        let mut queue = VecDeque::new();
        for (state, accept) in self.accepts.iter().enumerate() {
            if let Some(accept) = accept {
                maximum[state] = accept.precedence;
                self.nfa
                    .budget
                    .alloc(self.nfa.stage, 1, size_of::<usize>())?;
                queue.push_back(state);
            }
        }
        let mut work = 0;
        while let Some(state) = queue.pop_front() {
            for &previous in &predecessors[state] {
                self.nfa.budget.work(self.nfa.stage, 1)?;
                work += 1;
                if work > MAX_CELLS {
                    return Ok(());
                } // Optional optimization only.
                if maximum[previous] < maximum[state] {
                    maximum[previous] = maximum[state];
                    self.nfa
                        .budget
                        .alloc(self.nfa.stage, 1, size_of::<usize>())?;
                    queue.push_back(previous);
                }
            }
        }
        for (state, row) in self.rows.iter_mut().enumerate() {
            self.nfa.budget.work(self.nfa.stage, row.len())?;
            if self.subsets[state].first().is_some_and(|c| c.keyword) {
                continue;
            }
            if let Some(accept) = self.accepts[state] {
                for (class, target) in row.iter_mut().enumerate() {
                    if *target != DEAD && maximum[*target as usize] < accept.precedence {
                        *target = DEAD;
                        self.skips[state][class] = false;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn compact(&mut self, roots: &mut [u32]) -> Result<(), CompileError> {
        self.pair_walks.get_mut().clear();
        self.nfa.budget.alloc(
            self.nfa.stage,
            self.rows.len(),
            size_of::<bool>() + size_of::<u32>(),
        )?;
        self.nfa
            .budget
            .alloc(self.nfa.stage, roots.len(), size_of::<u32>())?;
        let mut live = vec![false; self.rows.len()];
        let mut stack: Vec<u32> = roots.iter().copied().filter(|&s| s != DEAD).collect();
        while let Some(state) = stack.pop() {
            self.nfa.budget.work(self.nfa.stage, 1)?;
            if live[state as usize] {
                continue;
            }
            live[state as usize] = true;
            self.nfa.budget.work(self.nfa.stage, self.width)?;
            self.nfa
                .budget
                .alloc(self.nfa.stage, self.width, size_of::<u32>())?;
            stack.extend(
                self.rows[state as usize]
                    .iter()
                    .copied()
                    .filter(|&s| s != DEAD),
            );
        }
        let mut map = vec![DEAD; self.rows.len()];
        let mut rows = Vec::new();
        let mut accepts = Vec::new();
        let mut skips = Vec::new();
        for (index, row) in self.rows.iter().enumerate() {
            if live[index] {
                self.nfa.budget.work(self.nfa.stage, self.width * 2)?;
                self.nfa.budget.alloc(
                    self.nfa.stage,
                    self.width,
                    size_of::<u32>() + size_of::<bool>(),
                )?;
                self.nfa.budget.alloc(
                    self.nfa.stage,
                    1,
                    size_of::<Vec<u32>>() + size_of::<Vec<bool>>() + size_of::<Option<Accept>>(),
                )?;
                map[index] = u32::try_from(rows.len()).unwrap_or(u32::MAX);
                rows.push(row.clone());
                accepts.push(self.accepts[index]);
                skips.push(self.skips[index].clone());
            }
        }
        for row in &mut rows {
            for target in row {
                if *target != DEAD {
                    *target = map[*target as usize];
                }
            }
        }
        for root in roots.iter_mut() {
            if *root != DEAD {
                *root = map[*root as usize];
            }
        }
        self.rows = rows;
        self.accepts = accepts;
        self.skips = skips;
        self.minimize(roots)?;
        Ok(())
    }

    fn minimize(&mut self, roots: &mut [u32]) -> Result<(), CompileError> {
        self.pair_walks.get_mut().clear();
        if self.rows.is_empty() {
            return Ok(());
        }
        self.nfa.budget.work(self.nfa.stage, self.rows.len())?;
        self.nfa.budget.alloc(
            self.nfa.stage,
            self.rows.len(),
            size_of::<u32>() + size_of::<(Option<Accept>, u32)>() * 2,
        )?;
        let mut initial = HashMap::new();
        let mut groups = Vec::with_capacity(self.rows.len());
        for &accept in &self.accepts {
            let next = u32::try_from(initial.len()).unwrap_or(u32::MAX);
            groups.push(*initial.entry(accept).or_insert(next));
        }
        let mut count = initial.len();
        let mut budget = MAX_CELLS;
        loop {
            let cells = self.rows.len() * self.width;
            if budget < cells {
                return Ok(());
            }
            budget -= cells;
            self.nfa.budget.work(self.nfa.stage, cells)?;
            self.nfa
                .budget
                .alloc(self.nfa.stage, cells, size_of::<u32>())?;
            self.nfa.budget.alloc(
                self.nfa.stage,
                groups.len(),
                size_of::<u32>() + size_of::<(u32, Vec<u32>, &Vec<bool>)>() * 2,
            )?;
            let mut signatures = HashMap::new();
            let mut refined = Vec::with_capacity(groups.len());
            for (index, row) in self.rows.iter().enumerate() {
                let targets: Vec<u32> = row
                    .iter()
                    .map(|&s| if s == DEAD { DEAD } else { groups[s as usize] })
                    .collect();
                let next = u32::try_from(signatures.len()).unwrap_or(u32::MAX);
                refined.push(
                    *signatures
                        .entry((groups[index], targets, &self.skips[index]))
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
        self.nfa.budget.alloc(
            self.nfa.stage,
            count,
            size_of::<Vec<u32>>() + size_of::<Vec<bool>>() + size_of::<Option<Accept>>(),
        )?;
        let mut rows = vec![Vec::new(); count];
        let mut accepts = vec![None; count];
        let mut skips = vec![Vec::new(); count];
        for (index, row) in self.rows.iter().enumerate() {
            let group = groups[index] as usize;
            if rows[group].is_empty() {
                self.nfa.budget.work(self.nfa.stage, self.width)?;
                self.nfa.budget.alloc(
                    self.nfa.stage,
                    self.width,
                    size_of::<u32>() + size_of::<bool>(),
                )?;
                rows[group] = row
                    .iter()
                    .map(|&s| if s == DEAD { DEAD } else { groups[s as usize] })
                    .collect();
                accepts[group] = self.accepts[index];
                self.skips[index].clone_into(&mut skips[group]);
            }
        }
        for root in roots {
            if *root != DEAD {
                *root = groups[*root as usize];
            }
        }
        self.rows = rows;
        self.accepts = accepts;
        self.skips = skips;
        Ok(())
    }

    /// Reverse reachability keeps the no-separator runtime loop branch-free.
    pub(super) fn skipping_states(&self) -> Result<Vec<bool>, CompileError> {
        self.nfa.budget.alloc(
            self.nfa.stage,
            self.rows.len(),
            size_of::<Vec<usize>>() + size_of::<bool>() + size_of::<usize>(),
        )?;
        let mut predecessors = vec![Vec::new(); self.rows.len()];
        let mut skipping = vec![false; self.rows.len()];
        let mut queue = VecDeque::new();
        for (state, row) in self.rows.iter().enumerate() {
            self.nfa.budget.work(self.nfa.stage, row.len())?;
            for (class, &target) in row.iter().enumerate() {
                if target == DEAD {
                    continue;
                }
                self.nfa
                    .budget
                    .alloc(self.nfa.stage, 1, size_of::<usize>())?;
                predecessors[target as usize].push(state);
                if self.skips[state][class] && !skipping[state] {
                    self.nfa
                        .budget
                        .alloc(self.nfa.stage, 1, size_of::<usize>())?;
                    skipping[state] = true;
                    queue.push_back(state);
                }
            }
        }
        while let Some(state) = queue.pop_front() {
            for &previous in &predecessors[state] {
                self.nfa.budget.work(self.nfa.stage, 1)?;
                if !skipping[previous] {
                    self.nfa
                        .budget
                        .alloc(self.nfa.stage, 1, size_of::<usize>())?;
                    skipping[previous] = true;
                    queue.push_back(previous);
                }
            }
        }
        Ok(skipping)
    }
}
