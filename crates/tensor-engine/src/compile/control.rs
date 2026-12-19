//! Call-local compiler accounting. No cache or permission survives a call.
//!
//! Allocation charges are cumulative requested storage, not allocator/RSS samples.
//! A charge precedes the associated growth; dropping scratch does not refund it.
//! Standard-library/regex internals and deallocation remain cooperative boundaries.

use super::CompileError;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Stable indexing for per-stage permissions and accounting.
pub const STAGES: [&str; 8] = [
    "load", "prepare", "vocab", "lr", "resolve", "lexgen", "scan", "assemble",
];

/// Limits for one complete compiler invocation, including nested preparations.
#[derive(Clone, Copy, Debug)]
pub struct CompileLimits {
    /// Combined grammar/scanner JSON bytes, checked before decoding.
    pub max_input_bytes: usize,
    /// Maximum nesting of grammar rules and JSON containers.
    pub max_depth: usize,
    /// Aggregate charged visits/copies; existing local stage caps still apply.
    pub max_work: usize,
    /// Per-stage work limits indexed by [`STAGES`], in addition to the total.
    pub max_stage_work: [usize; 8],
    /// Cumulative charged allocation bytes; this is not a process RSS quota.
    pub max_allocation_bytes: usize,
    /// Aggregate derived table cells; local state/cardinality caps still apply.
    pub max_table_cells: usize,
    /// Cooperative elapsed-time limit, checked at accounting boundaries.
    pub max_duration: Duration,
}

impl Default for CompileLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 16 * 1024 * 1024,
            max_depth: 96,
            // Aggregate full-pipeline permission, distinct from the unchanged
            // resolver-local proof-work cap. LR construction is charged too.
            // Every stage is separately capped at 2^31 below; an aggregate equal
            // to one stage cap refused pipelines whose stages each fit (scala:
            // lr 2.06e9 + lexgen 0.49e9 + resolve 0.17e9 = 2.76e9), so the
            // aggregate is four stage caps.
            max_work: 8_589_934_592,
            max_stage_work: [2_147_483_648; 8],
            // Cumulative scratch across stages, not peak memory. Canonical repetition
            // states use about 9.1e9 charged bytes for the Scala pin.
            max_allocation_bytes: 12 * 1024 * 1024 * 1024,
            max_table_cells: 134_217_728,
            max_duration: Duration::from_secs(180),
        }
    }
}

/// Per-stage charged work/storage, not a profile or allocator measurement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StageUsage {
    /// Compiler stage name.
    pub stage: &'static str,
    /// Charged visits and copies.
    pub work: usize,
    /// Cumulative charged allocation bytes.
    pub allocation_bytes: usize,
    /// Derived table cells.
    pub table_cells: usize,
}

/// Accounting for a successful complete compilation. Peak RSS is measured outside.
#[derive(Clone, Debug)]
pub struct CompileStats {
    /// Total decoded input bytes.
    pub input_bytes: usize,
    /// Sum of the stage work charges.
    pub work: usize,
    /// Sum of cumulative storage charges, without refunds.
    pub allocation_bytes: usize,
    /// Sum of charged derived table cells.
    pub table_cells: usize,
    /// Every stage in pipeline order, including zero-charge stages.
    pub stages: Vec<StageUsage>,
    /// Elapsed time including destruction of intermediate compiler values.
    pub elapsed: Duration,
}

struct State {
    limits: CompileLimits,
    start: Instant,
    input: Cell<usize>,
    usage: RefCell<[StageUsage; 8]>,
    totals: Cell<[usize; 3]>,
    // Charges since the last clock read. Reading the clock on every charge
    // dominated LR construction (macOS sample: ~70% in mach_absolute_time).
    polls: Cell<u32>,
    failed: RefCell<Option<CompileError>>,
}

/// Charges between elapsed-time polls; the first charge always polls.
const CLOCK_STRIDE: u32 = 4096;

/// Shared permission for one compilation. Clones share counters, never reset them.
#[derive(Clone)]
pub struct Budget(Rc<State>);

impl Default for Budget {
    fn default() -> Self {
        Self::new(CompileLimits::default())
    }
}

impl Budget {
    /// Start a fresh compilation; never reuse a failed budget for a retry.
    #[must_use]
    pub fn new(limits: CompileLimits) -> Self {
        Self(Rc::new(State {
            limits,
            start: Instant::now(),
            input: Cell::new(0),
            usage: RefCell::new(STAGES.map(|stage| StageUsage {
                stage,
                ..StageUsage::default()
            })),
            totals: Cell::new([0; 3]),
            polls: Cell::new(0),
            failed: RefCell::new(None),
        }))
    }

    fn refuse(&self, stage: &'static str, limit: &str) -> CompileError {
        let mut failed = self.0.failed.borrow_mut();
        failed
            .get_or_insert_with(|| CompileError::resource(stage, limit))
            .clone()
    }

    /// Propagate the first refusal even if an optional proof caught its error.
    ///
    /// # Errors
    /// Returns [`CompileError`] if a prior limit was refused or elapsed time expired.
    pub(crate) fn check(&self, stage: &'static str) -> Result<(), CompileError> {
        if let Some(error) = self.0.failed.borrow().as_ref() {
            return Err(error.clone());
        }
        if self.0.start.elapsed() >= self.0.limits.max_duration {
            return Err(self.refuse(stage, "elapsed time"));
        }
        Ok(())
    }

    #[track_caller]
    fn charge(&self, stage: &'static str, amount: usize, kind: u8) -> Result<(), CompileError> {
        let polls = self.0.polls.get();
        self.0.polls.set(if polls + 1 == CLOCK_STRIDE {
            0
        } else {
            polls + 1
        });
        if polls == 0 {
            self.check(stage)?;
        } else if let Some(error) = self.0.failed.borrow().as_ref() {
            return Err(error.clone());
        }
        let mut usage = self.0.usage.borrow_mut();
        let Some(index) = STAGES
            .iter()
            .position(|&name| std::ptr::eq(name, stage))
            .or_else(|| STAGES.iter().position(|&name| name == stage))
        else {
            drop(usage);
            return Err(self.refuse(stage, "compiler stage"));
        };
        if kind == 0
            && usage[index]
                .work
                .checked_add(amount)
                .is_none_or(|work| work > self.0.limits.max_stage_work[index])
        {
            drop(usage);
            return Err(self.refuse(stage, "stage work"));
        }
        let limit = match kind {
            0 => self.0.limits.max_work,
            1 => self.0.limits.max_allocation_bytes,
            _ => self.0.limits.max_table_cells,
        };
        let mut totals = self.0.totals.get();
        let total = totals[usize::from(kind.min(2))].checked_add(amount);
        if total.is_none_or(|total| total > limit) {
            drop(usage);
            return Err(self.refuse(
                stage,
                match kind {
                    0 => "work",
                    1 => "allocation bytes",
                    _ => "table cells",
                },
            ));
        }
        match kind {
            0 => usage[index].work += amount,
            1 => usage[index].allocation_bytes += amount,
            _ => usage[index].table_cells += amount,
        }
        totals[usize::from(kind.min(2))] = total.unwrap_or(usize::MAX);
        self.0.totals.set(totals);
        Ok(())
    }

    /// Charge traversal/copy work before performing it.
    ///
    /// # Errors
    /// Returns [`CompileError`] if stage or aggregate work limits are exceeded.
    #[track_caller]
    pub(crate) fn work(&self, stage: &'static str, amount: usize) -> Result<(), CompileError> {
        self.charge(stage, amount, 0)
    }

    /// Charge requested storage before allocation/copy; arithmetic is checked.
    ///
    /// # Errors
    /// Returns [`CompileError`] on multiplication overflow or allocation limit refusal.
    #[track_caller]
    pub(crate) fn alloc(
        &self,
        stage: &'static str,
        count: usize,
        width: usize,
    ) -> Result<(), CompileError> {
        let bytes = count
            .checked_mul(width)
            .ok_or_else(|| self.refuse(stage, "allocation arithmetic"))?;
        self.charge(stage, bytes, 1)
    }

    /// Charge derived parser/lexer table cells before retaining them.
    ///
    /// # Errors
    /// Returns [`CompileError`] if the table-cell budget is exceeded.
    #[track_caller]
    pub(crate) fn cells(&self, stage: &'static str, amount: usize) -> Result<(), CompileError> {
        self.charge(stage, amount, 2)
    }

    /// Bound aggregate input before parsing/allocating its decoded representation.
    ///
    /// # Errors
    /// Returns [`CompileError`] if aggregate input, work, or allocation limits are exceeded.
    pub(crate) fn input(&self, stage: &'static str, bytes: usize) -> Result<(), CompileError> {
        self.check(stage)?;
        let input = self
            .0
            .input
            .get()
            .checked_add(bytes)
            .filter(|&input| input <= self.0.limits.max_input_bytes)
            .ok_or_else(|| self.refuse(stage, "input bytes"))?;
        self.0.input.set(input);
        self.work(stage, bytes)?;
        // JSON strings/objects and the owned rule representation are bounded by
        // the input envelope before JSON decoding.
        self.alloc(stage, bytes, 32)
    }

    /// Check a combined input envelope without consuming it a second time.
    ///
    /// # Errors
    /// Returns [`CompileError`] if `bytes` overflows or exceeds `max_input_bytes`.
    pub(super) fn input_bound(
        &self,
        stage: &'static str,
        bytes: Option<usize>,
    ) -> Result<(), CompileError> {
        self.check(stage)?;
        if bytes.is_none_or(|bytes| bytes > self.0.limits.max_input_bytes) {
            return Err(self.refuse(stage, "input bytes"));
        }
        Ok(())
    }

    /// Parse JSON once under the caller's byte, nesting-depth, and work limits.
    ///
    /// # Errors
    /// Returns [`CompileError`] with [`crate::compile::CompileErrorKind::Resource`]
    /// if byte, depth, value, work, or time limits are exceeded, or a syntax
    /// refusal if the JSON is malformed.
    pub(crate) fn parse_json(
        &self,
        stage: &'static str,
        json: &str,
    ) -> Result<tensor_json::Value, CompileError> {
        self.work(stage, json.len())?;
        let Some(index) = STAGES
            .iter()
            .position(|&name| std::ptr::eq(name, stage))
            .or_else(|| STAGES.iter().position(|&name| name == stage))
        else {
            return Err(self.refuse(stage, "compiler stage"));
        };
        let remaining_total = self
            .0
            .limits
            .max_work
            .saturating_sub(self.0.totals.get()[0]);
        let remaining_stage = self.0.limits.max_stage_work[index]
            .saturating_sub(self.0.usage.borrow()[index].work);
        let limits = tensor_json::Limits {
            max_bytes: self.0.limits.max_input_bytes,
            max_depth: self.0.limits.max_depth,
            max_values: remaining_total.min(remaining_stage),
        };
        let value = tensor_json::from_str_with_limits(json, limits).map_err(|error| {
            match error.kind() {
                tensor_json::ErrorKind::MaxBytes => self.refuse(stage, "input bytes"),
                tensor_json::ErrorKind::MaxDepth => self.refuse(stage, "nesting depth"),
                tensor_json::ErrorKind::MaxValues => {
                    if remaining_stage <= remaining_total {
                        self.refuse(stage, "stage work")
                    } else {
                        self.refuse(stage, "work")
                    }
                }
                _ => CompileError::new(stage, error.to_string()),
            }
        })?;
        self.check(stage)?;
        Ok(value)
    }

    /// Bound recursive rule/container traversal, including programmatic grammars.
    ///
    /// # Errors
    /// Returns [`CompileError`] if `depth` exceeds `max_depth` or work/time limits expire.
    pub(crate) fn depth(&self, stage: &'static str, depth: usize) -> Result<(), CompileError> {
        self.check(stage)?;
        if depth > self.0.limits.max_depth {
            return Err(self.refuse(stage, "nesting depth"));
        }
        self.work(stage, 1)
    }

    /// Successful charged totals. This does not publish any intermediate language.
    #[must_use]
    pub(crate) fn stats(&self) -> CompileStats {
        let stages = self.0.usage.borrow().to_vec();
        CompileStats {
            input_bytes: self.0.input.get(),
            work: stages.iter().map(|row| row.work).sum(),
            allocation_bytes: stages.iter().map(|row| row.allocation_bytes).sum(),
            table_cells: stages.iter().map(|row| row.table_cells).sum(),
            stages,
            elapsed: self.0.start.elapsed(),
        }
    }
}
