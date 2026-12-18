//! Bounded distributive flattening, with lexical atoms already extracted.

use super::{Builder, Context, Expr, ExprId, Production, Result, Sym, accounting};
use crate::compile::{CompileError, control::Budget};

// Factoring adds a public helper symbol and can add conflicts (js
// `_for_header` at 128), so the reference's full expansion is the norm and this
// is only a blow-up guard.
const PRODUCT_LIMIT: usize = crate::language::MAX_IDS;

fn arithmetic() -> CompileError {
    CompileError::resource("prepare", "production expansion arithmetic")
}

/// What follows a flattened expression's rows, which decides whether a
/// precedence block's closing step keeps its own reduction precedence.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Tail {
    /// Syntactically last in its rule: the block's step keeps its precedence.
    End,
    /// Not syntactically last, yet every later member is empty in this row,
    /// so the block's step is the row's final step: it reduces at the
    /// enclosing precedence (CLI 0.25.10 builds `seq('return', choice(_expr,
    /// prec.left(100, seq('(', _expr, ')'))), blank())` without a conflict and
    /// parses `return (a)` with `(a)` as the inner rule).
    Cut,
    /// A nonempty step follows in this row: the step is not a reduction point
    /// and keeps its precedence for shifts/ranking (`seq(prec.right(7, '!'),
    /// '?')` inside prec.left(5) keeps 7/right on `!`).
    Followed,
}

impl Builder<'_> {
    pub(super) fn flatten(
        &mut self,
        id: ExprId,
        context: &Context,
        owner: &str,
    ) -> Result<Vec<Production>> {
        self.flatten_at(id, context, owner, Tail::End)
    }

    #[allow(clippy::too_many_lines)]
    fn flatten_at(
        &mut self,
        id: ExprId,
        context: &Context,
        owner: &str,
        tail: Tail,
    ) -> Result<Vec<Production>> {
        self.budget.depth("prepare", self.arena_depth[id])?;
        context.charge(self.budget)?;
        let key = (id, context.clone(), tail);
        if let Some(productions) = self.flat_cache.get(&key) {
            accounting::productions(self.budget, productions)?;
            return Ok(productions.clone());
        }
        self.charge_expr(&self.arena[id])?;
        let productions = match self.arena[id].clone() {
            Expr::Empty => {
                accounting::storage::<Production>(self.budget, "prepare", 1)?;
                vec![Production::default()]
            }
            Expr::Atom(symbol) => {
                accounting::storage::<Production>(self.budget, "prepare", 1)?;
                vec![Production {
                    steps: vec![context.step(symbol, self.budget)?],
                    dynamic_prec: 0,
                }]
            }
            Expr::Inline(body) => {
                context.charge(self.budget)?;
                let mut nested = context.clone();
                nested.caller_field = context.field.is_some();
                self.flatten(body, &nested, owner)?
            }
            Expr::Choice(members) => {
                let mut alternatives = Vec::new();
                for member in members {
                    let rows = self.flatten_at(member, context, owner, tail)?;
                    accounting::storage::<Production>(self.budget, "prepare", rows.len())?;
                    alternatives.extend(rows);
                }
                alternatives
            }
            Expr::Seq(members) => {
                accounting::storage::<Production>(self.budget, "prepare", 1)?;
                accounting::storage::<ExprId>(self.budget, "prepare", members.len())?;
                // Rows are kept twice, aligned: `prefixes` assumes a nonempty
                // step follows them, `ends` that the rest of this SEQ is empty.
                let mut prefixes = vec![Production::default()];
                let mut ends = vec![Production::default()];
                let mut prefix_ids = Vec::new();
                let last = members.len().saturating_sub(1);
                for (index, member) in members.into_iter().enumerate() {
                    let end_tail = match tail {
                        Tail::End if index != last => Tail::Cut,
                        other => other,
                    };
                    let mut suffixes = self.flatten_at(member, context, owner, Tail::Followed)?;
                    let mut suffix_ends = self.flatten_at(member, context, owner, end_tail)?;
                    debug_assert_eq!(suffixes.len(), suffix_ends.len());
                    self.budget.work("prepare", prefixes.len())?;
                    self.budget.work("prepare", suffixes.len())?;
                    let prefix_width = prefixes.iter().map(|p| p.steps.len()).max().unwrap_or(0);
                    let suffix_width = suffixes.iter().map(|p| p.steps.len()).max().unwrap_or(0);
                    if prefix_width
                        .checked_add(suffix_width)
                        .ok_or_else(arithmetic)?
                        > PRODUCT_LIMIT
                        && !prefix_ids.is_empty()
                    {
                        accounting::storage::<ExprId>(self.budget, "prepare", prefix_ids.len())?;
                        let prefix_id = self.intern(Expr::Seq(prefix_ids.clone()))?;
                        let symbol = self.factor(prefix_id, context, owner, std::mem::take(&mut ends))?;
                        accounting::storage::<Production>(self.budget, "prepare", 1)?;
                        prefixes = vec![Production {
                            steps: vec![boundary(context, symbol, self.budget)?],
                            dynamic_prec: 0,
                        }];
                        prefixes.clone_into(&mut ends);
                    }
                    if prefixes
                        .len()
                        .checked_mul(suffixes.len())
                        .ok_or_else(arithmetic)?
                        > PRODUCT_LIMIT
                    {
                        let symbol = self.factor(member, context, owner, std::mem::take(&mut suffix_ends))?;
                        accounting::storage::<Production>(self.budget, "prepare", 1)?;
                        suffixes = vec![Production {
                            steps: vec![boundary(context, symbol, self.budget)?],
                            dynamic_prec: 0,
                        }];
                        suffixes.clone_into(&mut suffix_ends);
                    }
                    let count = prefixes
                        .len()
                        .checked_mul(suffixes.len())
                        .ok_or_else(arithmetic)?;
                    accounting::storage::<Production>(self.budget, "prepare", count)?;
                    accounting::storage::<Production>(self.budget, "prepare", count)?;
                    let mut product = Vec::with_capacity(count);
                    let mut product_ends = Vec::with_capacity(count);
                    for (prefix, prefix_end) in prefixes.iter().zip(&ends) {
                        for (suffix, suffix_end) in suffixes.iter().zip(&suffix_ends) {
                            let head = if suffix.steps.is_empty() {
                                prefix_end
                            } else {
                                prefix
                            };
                            product.push(concat(prefix, suffix, self.budget)?);
                            product_ends.push(concat(head, suffix_end, self.budget)?);
                        }
                    }
                    prefixes = product;
                    ends = product_ends;
                    prefix_ids.push(member);
                }
                ends
            }
            Expr::Repeat(expr, required) => {
                let symbol = self.repetition(expr, owner)?;
                accounting::storage::<Production>(
                    self.budget,
                    "prepare",
                    if required { 1 } else { 2 },
                )?;
                let mut alternatives = vec![Production {
                    steps: vec![context.step(symbol, self.budget)?],
                    dynamic_prec: 0,
                }];
                if !required {
                    alternatives.push(Production::default());
                }
                alternatives
            }
            Expr::Annotate(mut annotation, expr) => {
                if tail == Tail::Cut && matches!(self.arena[expr], Expr::Inline(_)) {
                    annotation.prec = None;
                    annotation.assoc = None;
                }
                let nested = context.annotated(&annotation, self.budget)?;
                let mut productions = self.flatten_at(expr, &nested, owner, tail)?;
                self.budget.work("prepare", productions.len())?;
                for production in &mut productions {
                    if let Some(last) = production.steps.last_mut() {
                        // The last step keeps its innermost reduction precedence
                        // (directly nested wrappers were merged when lowering);
                        // at a shift boundary this scope has already closed.
                        if annotation.prec.is_some() {
                            accounting::prec(self.budget, &context.prec)?;
                            last.shift_prec = context.prec.clone();
                            // A scope that is not at the rule's end never
                            // controls the enclosing production's reduction.
                            if tail == Tail::Cut {
                                last.prec = context.prec.clone();
                                last.assoc = context.assoc;
                            }
                        }
                    }
                    if let Some(dynamic) = annotation.dynamic {
                        production.dynamic_prec = dynamic;
                    }
                }
                productions
            }
        };
        accounting::productions(self.budget, &productions)?;
        self.budget.alloc("prepare", 1, 128)?;
        self.flat_cache.insert(key, productions.clone());
        Ok(productions)
    }

    pub(super) fn repetition(&mut self, expr: ExprId, owner: &str) -> Result<Sym> {
        // Repetition is extracted before its outer annotations. Aliases make
        // a group at the use site; fields inherit through an unaliased helper.
        let context = Context::default();
        context.charge(self.budget)?;
        let key = (expr, context.clone());
        if let Some(symbol) = self.repeats.get(&key) {
            return Ok(*symbol);
        }
        let symbol = self.generated(owner, "repeat")?;
        self.budget.alloc("prepare", 1, 128)?;
        self.repeats.insert(key, symbol);
        let productions = self.recursive(expr, symbol, owner)?;
        self.out.variables[usize::from(symbol.index)].productions = productions;
        Ok(symbol)
    }

    pub(super) fn recursive(
        &mut self,
        expr: ExprId,
        symbol: Sym,
        owner: &str,
    ) -> Result<Vec<Production>> {
        let context = Context::default();
        let mut productions = self.flatten(expr, &context, owner)?;
        self.budget.work("prepare", productions.len())?;
        productions.retain(|production| !production.steps.is_empty());
        dedup(&mut productions, self.budget)?;
        if !productions.is_empty() {
            // Concatenate complete units, rather than duplicating the content at each
            // recursive boundary. Helper-only shift/reduce resolution in `lr::conflicts`
            // selects the left-recursive fold without suppressing outer-rule shifts.
            let left = boundary(&context, symbol, self.budget)?;
            let right = boundary(&context, symbol, self.budget)?;
            accounting::storage::<Production>(self.budget, "prepare", 1)?;
            accounting::storage::<crate::grammar::Step>(self.budget, "prepare", 2)?;
            productions.push(Production {
                steps: vec![left, right],
                dynamic_prec: 0,
            });
        }
        Ok(productions)
    }

    fn factor(
        &mut self,
        expr: ExprId,
        context: &Context,
        owner: &str,
        productions: Vec<Production>,
    ) -> Result<Sym> {
        context.charge(self.budget)?;
        let key = (expr, context.clone());
        if let Some(symbol) = self.factors.get(&key) {
            return Ok(*symbol);
        }
        let symbol = self.generated(owner, "choice")?;
        let mut productions = productions;
        dedup(&mut productions, self.budget)?;
        self.out.variables[usize::from(symbol.index)].productions = productions;
        self.budget.alloc("prepare", 1, 128)?;
        self.factors.insert(key, symbol);
        Ok(symbol)
    }
}

fn concat(prefix: &Production, suffix: &Production, budget: &Budget) -> Result<Production> {
    let width = prefix
        .steps
        .len()
        .checked_add(suffix.steps.len())
        .ok_or_else(arithmetic)?;
    for step in prefix.steps.iter().chain(&suffix.steps) {
        accounting::step(budget, step)?;
    }
    let mut steps = Vec::with_capacity(width);
    steps.extend_from_slice(&prefix.steps);
    steps.extend_from_slice(&suffix.steps);
    Ok(Production {
        steps,
        dynamic_prec: stronger_dynamic(prefix.dynamic_prec, suffix.dynamic_prec),
    })
}

fn boundary(context: &Context, symbol: Sym, budget: &Budget) -> Result<crate::grammar::Step> {
    let mut step = context.step(symbol, budget)?;
    // Factoring a sequence must not turn its per-child aliases into a group.
    // Repeat use sites instead retain aliases explicitly (see Expr::Repeat).
    step.alias = None;
    Ok(step)
}

/// Identical alternatives (lua `_block`: `statement+ return` twice) are one
/// production; keeping both would be a reduce/reduce conflict with itself.
pub(super) fn dedup(productions: &mut Vec<Production>, budget: &Budget) -> Result<()> {
    accounting::productions(budget, productions)?;
    budget.alloc(
        "prepare",
        productions.len(),
        std::mem::size_of::<Production>() + 16,
    )?;
    let mut seen = std::collections::HashSet::with_capacity(productions.len());
    productions.retain(|production| seen.insert(production.clone()));
    budget.check("prepare")
}

fn stronger_dynamic(left: i32, right: i32) -> i32 {
    if right.unsigned_abs() > left.unsigned_abs() {
        right
    } else {
        left
    }
}
