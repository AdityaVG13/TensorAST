//! Runtime parse table keyed by caller-observable symbol ids.

use crate::langfile::PackedTable;
use crate::language::SymbolId;

/// Parse state index.
pub type StateId = u32;

/// One parse action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Shift the lookahead and go to `state`.
    Shift {
        /// Target state.
        state: StateId,
        /// The lookahead is an extra.
        extra: bool,
    },
    /// Reduce by `Language::productions[production]`.
    Reduce {
        /// Production index.
        production: u32,
        /// Number of non-extra children popped.
        child_count: u16,
    },
    /// Execute one compiled conflict decision, without runtime branching.
    Deferred {
        /// Index into the language's deferred-decision programs.
        decision: u32,
    },
    /// Accept (inside an extra entry frame, finish that extra instead).
    Accept,
}

/// How a parse state may resolve `END` reductions during error recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum EndBorrowClass {
    /// State has direct `END` action(s) in the parse table.
    Direct,
    /// State MUST NEVER borrow `END` via `PublicState` (unclosed mandatory delimiter,
    /// missing local reduction membership, or conflicting caller/self-nesting).
    Forbidden,
    /// State may borrow `END` ONLY from deduplicated `MaterializedEndCell` `cell_id`,
    /// subject to bounded stack caller verification.
    MaterializedCell(u16),
}

impl EndBorrowClass {
    pub(crate) const DIRECT_POLICY: u16 = u16::MAX;
    pub(crate) const FORBIDDEN_POLICY: u16 = u16::MAX - 1;

    #[inline]
    pub(crate) const fn from_policy(policy: u16) -> Self {
        match policy {
            Self::DIRECT_POLICY => Self::Direct,
            Self::FORBIDDEN_POLICY => Self::Forbidden,
            cell_id => Self::MaterializedCell(cell_id),
        }
    }

    #[inline]
    pub(crate) const fn to_policy(self) -> u16 {
        match self {
            Self::Direct => Self::DIRECT_POLICY,
            Self::Forbidden => Self::FORBIDDEN_POLICY,
            Self::MaterializedCell(cell_id) => cell_id,
        }
    }
}

/// Deduplicated compile-time `END` reduction cell for safe caller-verified borrowing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MaterializedEndCell {
    pub(crate) prod_id: u32,
    pub(crate) arity: u16,
    pub(crate) lhs: SymbolId,
    pub(crate) flags: u8,
    pub(crate) _pad: u8,
}

impl MaterializedEndCell {
    pub(crate) const FLAG_FORBID_SELF_NESTED: u8 = 1 << 0;
    pub(crate) const FLAG_REQUIRES_GOTO_MATCH: u8 = 1 << 1;
    pub(crate) const KNOWN_FLAGS: u8 =
        Self::FLAG_FORBID_SELF_NESTED | Self::FLAG_REQUIRES_GOTO_MATCH;

    #[inline]
    pub(crate) const fn forbid_self_nested(self) -> bool {
        self.flags & Self::FLAG_FORBID_SELF_NESTED != 0
    }

    #[inline]
    pub(crate) const fn requires_goto_match(self) -> bool {
        self.flags & Self::FLAG_REQUIRES_GOTO_MATCH != 0
    }
}

/// One parse state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParseState {
    /// Terminal/external/end actions sorted by symbol.
    pub actions: Vec<(SymbolId, Box<[Action]>)>,
    /// Non-terminal gotos sorted by symbol.
    pub gotos: Vec<(SymbolId, StateId)>,
    /// Lex mode index into the lexer tables.
    pub lex_mode: u16,
    /// Index into [`ParseTable::external_valid`].
    pub external_mode: u16,
}

/// The parse table: compiled rows served through lookup indices built once by
/// [`Self::indexed`], or a language file's packed rows. Read states only
/// through the accessors, which serve both backings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParseTable {
    /// Compiled rows under construction (empty for a language file table).
    pub(crate) states: Vec<ParseState>,
    pub(crate) start: StateId,
    /// Valid-external sets (one bool per declared external, in declaration order).
    pub(crate) external_valid: Vec<Box<[bool]>>,
    /// Deduplicated `MaterializedEndCell` records (empty for packed tables).
    pub(crate) end_cells: Vec<MaterializedEndCell>,
    /// Per-state `EndBorrowClass` policy code (`0xFFFF` = Direct, `0xFFFE` = Forbidden,
    /// else `cell_id`). Empty when not populated from v11 or before M2 assembly.
    pub(crate) state_end_policy: Vec<u16>,
    /// Per-state bitset (1 bit per state, LSB-first) allowing misplaced-layout
    /// recovery fallback without consulting `supertypes` at runtime.
    pub(crate) layout_fallback: Vec<u64>,
    indices: Vec<StateIndex>,
    packed: Option<std::sync::Arc<PackedTable>>,
}

impl ParseTable {
    /// A language file table: its rows are proven on first read.
    pub(crate) fn packed(
        start: StateId,
        external_valid: Vec<Box<[bool]>>,
        packed: PackedTable,
    ) -> Self {
        Self {
            start,
            external_valid,
            packed: Some(std::sync::Arc::new(packed)),
            ..Self::default()
        }
    }

    /// Finish compiled rows: sort them and compile compact, immutable lookup
    /// indices once, not per parse. Rows shorter than `IndexRow::INDEXED` stay
    /// searched; longer rows use a dense span or a sparse open-addressed index.
    /// No states-by-symbols matrix is allocated.
    #[must_use]
    #[cfg_attr(
        not(feature = "compiler"),
        expect(
            dead_code,
            reason = "Only compiler assembly constructs native row indices; packed runtime tables retain the shared layout."
        )
    )]
    pub(crate) fn indexed(mut self) -> Self {
        self.indices = Vec::with_capacity(self.states.len());
        for state in &mut self.states {
            state.actions.sort_unstable_by_key(|entry| entry.0);
            state.gotos.sort_unstable_by_key(|entry| entry.0);
            self.indices.push(StateIndex {
                actions: IndexRow::build(state.actions.iter().map(|entry| entry.0)),
                gotos: IndexRow::build(state.gotos.iter().map(|entry| entry.0)),
            });
        }
        self
    }

    pub(crate) fn packed_rows(&self) -> Option<&PackedTable> {
        self.packed.as_deref()
    }

    pub(crate) fn packed_rows_mut(&mut self) -> Option<&mut PackedTable> {
        self.packed.as_mut().and_then(std::sync::Arc::get_mut)
    }

    pub(crate) fn packed_rows_arc(&self) -> Option<std::sync::Arc<PackedTable>> {
        self.packed.clone()
    }

    /// Start state.
    #[must_use]
    pub fn start(&self) -> StateId {
        self.start
    }

    /// The valid-external set `mode` names (one bool per declared external, in
    /// declaration order); `mode` is the second value of [`Self::modes`].
    #[must_use]
    pub fn valid_externals(&self, mode: u16) -> Option<&[bool]> {
        self.external_valid.get(usize::from(mode)).map(|set| &**set)
    }

    /// Number of parse states, for either backing.
    #[must_use]
    pub fn state_count(&self) -> usize {
        match &self.packed {
            Some(packed) => packed.state_count(),
            None => self.states.len(),
        }
    }

    /// `(lex_mode, external_mode)` of `state`: the lexer mode index and the
    /// index of [`Self::valid_externals`]. `None` for a state that does not
    /// exist or whose language file record fails its bounds (never served).
    #[must_use]
    pub fn modes(&self, state: StateId) -> Option<(u16, u16)> {
        match &self.packed {
            Some(packed) => packed.modes(state),
            None => self
                .states
                .get(state as usize)
                .map(|s| (s.lex_mode, s.external_mode)),
        }
    }

    /// Actions for `symbol` in `state` (empty: syntax error).
    #[must_use]
    pub fn actions(&self, state: StateId, symbol: SymbolId) -> &[Action] {
        if let Some(packed) = &self.packed {
            return packed.actions(state, symbol);
        }
        let (Some(st), Some(index)) = (
            self.states.get(state as usize),
            self.indices.get(state as usize),
        ) else {
            return &[];
        };
        index
            .actions
            .lookup(&st.actions, symbol)
            .and_then(|i| st.actions.get(i))
            .filter(|entry| entry.0 == symbol)
            .map_or(&[], |entry| &entry.1)
    }

    /// Goto target for non-terminal `symbol` from `state`.
    #[must_use]
    pub fn goto(&self, state: StateId, symbol: SymbolId) -> Option<StateId> {
        if let Some(packed) = &self.packed {
            return packed.goto(state, symbol);
        }
        let st = self.states.get(state as usize)?;
        self.indices
            .get(state as usize)?
            .gotos
            .lookup(&st.gotos, symbol)
            .and_then(|i| st.gotos.get(i))
            .filter(|entry| entry.0 == symbol)
            .map(|entry| entry.1)
    }

    /// The state's only non-extra action is one Reduce, or none. Metered
    /// callers charge the row scan for either table backing.
    pub(crate) fn eager_candidate(
        &self,
        state: StateId,
        charge: Option<&dyn Fn(usize) -> bool>,
    ) -> Option<Action> {
        if let Some(packed) = &self.packed
            && charge.is_none()
        {
            return packed.eager_candidate(state);
        }
        scan_eager_cells(self.action_cells(state), charge)
    }

    /// Enumerate a state's valid action cells without allocating or exposing storage.
    pub fn action_cells(&self, state: StateId) -> impl Iterator<Item = (SymbolId, &[Action])> {
        let native = self
            .states
            .get(state as usize)
            .filter(|_| self.packed.is_none())
            .into_iter()
            .flat_map(|s| s.actions.iter().map(|(k, v)| (*k, v.as_ref())));
        let packed = self
            .packed
            .as_ref()
            .into_iter()
            .flat_map(move |p| p.action_cells(state));
        native.chain(packed)
    }

    /// Enumerate valid nonterminal gotos, including byte-backed language file rows.
    pub fn goto_cells(&self, state: StateId) -> impl Iterator<Item = (SymbolId, StateId)> + '_ {
        let native = self
            .states
            .get(state as usize)
            .filter(|_| self.packed.is_none())
            .into_iter()
            .flat_map(|s| s.gotos.iter().copied());
        let packed = self
            .packed
            .as_ref()
            .into_iter()
            .flat_map(move |p| p.goto_cells(state));
        native.chain(packed)
    }

    /// Per-state `END`-borrowing policy, serving both compiled and byte-backed tables.
    #[must_use]
    pub(crate) fn end_borrow_class(&self, state: StateId) -> EndBorrowClass {
        if let Some(packed) = &self.packed {
            return packed.end_borrow_class(state);
        }
        self.state_end_policy
            .get(state as usize)
            .copied()
            .map_or(EndBorrowClass::Forbidden, EndBorrowClass::from_policy)
    }

    /// Number of deduplicated `MaterializedEndCell` records.
    #[must_use]
    pub(crate) fn end_cells_count(&self) -> usize {
        self.packed
            .as_deref()
            .map_or(self.end_cells.len(), PackedTable::end_cells_count)
    }

    /// Retrieve `MaterializedEndCell` by index.
    #[must_use]
    pub(crate) fn end_cell(&self, cell_id: u16) -> Option<MaterializedEndCell> {
        if let Some(packed) = &self.packed {
            return packed.end_cell(cell_id);
        }
        self.end_cells.get(usize::from(cell_id)).copied()
    }

    /// Whether explicit v11 `end_cells` / `state_end_policy` metadata is attached.
    #[must_use]
    pub(crate) fn has_v11_end_policy(&self) -> bool {
        self.packed
            .as_deref()
            .map_or(!self.state_end_policy.is_empty() || !self.end_cells.is_empty(), PackedTable::has_v11_tail)
    }

    /// Whether misplaced-layout recovery fallback is allowed in `state`.
    #[must_use]
    pub(crate) fn allows_misplaced_layout_fallback(&self, state: StateId) -> bool {
        if let Some(packed) = &self.packed {
            return packed.allows_misplaced_layout_fallback(state);
        }
        let idx = state as usize;
        self.layout_fallback
            .get(idx / 64)
            .is_some_and(|&word| (word >> (idx % 64)) & 1 != 0)
    }
}

pub(crate) fn scan_eager_cells<'a>(
    cells: impl IntoIterator<Item = (SymbolId, &'a [Action])>,
    charge: Option<&dyn Fn(usize) -> bool>,
) -> Option<Action> {
    let mut found = None;
    for (_, actions) in cells {
        if charge.is_some_and(|charge| !charge(actions.len() + 1)) {
            return None;
        }
        for &action in actions {
            match action {
                Action::Shift { extra: true, .. } => {}
                Action::Reduce { .. } => {
                    if found.is_some_and(|prior| prior != action) {
                        return None;
                    }
                    found = Some(action);
                }
                _ => return None,
            }
        }
    }
    found
}

/// Lookup acceleration for one compiled parse state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct StateIndex {
    actions: IndexRow,
    gotos: IndexRow,
}

#[cfg_attr(
    not(feature = "compiler"),
    expect(
        dead_code,
        reason = "Only compiler assembly constructs native row indices; packed runtime tables retain the shared layout."
    )
)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum IndexRow {
    #[default]
    Small,
    Dense {
        first: SymbolId,
        entries: Box<[u32]>,
    },
    Sparse {
        entries: Box<[(SymbolId, u32)]>,
    },
}

#[cfg_attr(
    not(feature = "compiler"),
    expect(
        dead_code,
        reason = "Only compiler assembly constructs native row indices; packed runtime tables retain the shared layout."
    )
)]
impl IndexRow {
    /// Rows with at least this many keys get a compiled index.
    const INDEXED: usize = 12;
    /// A dense span may hold at most this many slots per key.
    const DENSE_SLOTS_PER_KEY: usize = 4;
    /// Unindexed rows up to this length are scanned linearly, longer ones bisected.
    const LINEAR_SCAN: usize = 4;

    fn build(keys: impl ExactSizeIterator<Item = SymbolId>) -> Self {
        if keys.len() < Self::INDEXED {
            return Self::Small;
        }
        let keys: Vec<_> = keys.collect();
        let first = keys[0];
        let span = usize::from(keys[keys.len() - 1]) + 1 - usize::from(first);
        if span <= keys.len().saturating_mul(Self::DENSE_SLOTS_PER_KEY) {
            let mut entries = vec![u32::MAX; span];
            for (i, key) in keys.iter().enumerate() {
                entries[usize::from(*key - first)] = u32::try_from(i).unwrap_or(u32::MAX);
            }
            Self::Dense {
                first,
                entries: entries.into_boxed_slice(),
            }
        } else {
            let capacity = keys.len().saturating_mul(2).next_power_of_two();
            let mut entries = vec![(0, u32::MAX); capacity];
            for (i, key) in keys.iter().enumerate() {
                let mut slot = Self::slot(*key, capacity);
                while entries[slot].1 != u32::MAX {
                    slot = (slot + 1) & (capacity - 1);
                }
                entries[slot] = (*key, u32::try_from(i).unwrap_or(u32::MAX));
            }
            Self::Sparse {
                entries: entries.into_boxed_slice(),
            }
        }
    }

    fn slot(key: SymbolId, capacity: usize) -> usize {
        let hash = u32::from(key).wrapping_mul(0x9e37_79b9);
        (hash >> (32 - capacity.trailing_zeros())) as usize
    }

    fn lookup<T>(&self, rows: &[(SymbolId, T)], key: SymbolId) -> Option<usize> {
        match self {
            Self::Small if rows.len() <= Self::LINEAR_SCAN => {
                rows.iter().position(|row| row.0 == key)
            }
            Self::Small => rows.binary_search_by_key(&key, |row| row.0).ok(),
            _ => self.get(key),
        }
    }

    fn get(&self, key: SymbolId) -> Option<usize> {
        let value = match self {
            Self::Small => return None,
            Self::Dense { first, entries } => {
                *entries.get(usize::from(key.checked_sub(*first)?))?
            }
            Self::Sparse { entries } => {
                let mut slot = Self::slot(key, entries.len());
                loop {
                    let (candidate, value) = entries[slot];
                    if value == u32::MAX || candidate == key {
                        break value;
                    }
                    slot = (slot + 1) & (entries.len() - 1);
                }
            }
        };
        (value != u32::MAX).then_some(value as usize)
    }
}
