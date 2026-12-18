//! Ordered grammar normalization. Repetitions concatenate complete units with
//! `H -> content | H H`, left-associative at precedence zero; REPEAT offers BLANK at
//! the use site. Helpers are Auxiliary, so their children splice into the tree.
//! Sequences expand fully, as in the reference; only products above the id
//! space (`MAX_IDS` alternatives) are factored through Auxiliary choice helpers
//! (a blow-up guard that keeps the language but not the reference's symbol
//! table).
//!
//! Stages: `promote` (token owners, promotion, externals, reserved sets),
//! `lower` (rule bodies to the interned expression arena, inlining), `flatten`
//! (bounded distributive flattening), `finish` (metadata, pruning).

mod alias_uses;
mod finish;
mod flatten;
mod lexical;
mod lower;
mod promote;
mod reachability;

use super::{
    Alias, Assoc, InputGrammar, Prec, PreparedGrammar, Production, Rule, Step, Sym, Variable,
    Visibility, accounting,
};
use crate::compile::{CompileError, control::Budget};
use crate::language::MAX_IDS;
use std::collections::{HashMap, HashSet};

use crate::compile::CompileResult as Result;
type ExprId = usize;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Expr {
    Empty,
    Atom(Sym),
    Seq(Vec<ExprId>),
    Choice(Vec<ExprId>),
    Repeat(ExprId, bool),
    Inline(ExprId),
    Annotate(Annotation, ExprId),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Annotation {
    prec: Option<Prec>,
    assoc: Option<Assoc>,
    alias: Option<Alias>,
    field: Option<Box<str>>,
    reserved: Option<u16>,
    dynamic: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Context {
    prec: Prec,
    assoc: Option<Assoc>,
    alias: Option<Alias>,
    field: Option<Box<str>>,
    caller_field: bool,
    reserved: u16,
}

fn charge_fields<T>(
    budget: &Budget,
    prec: Option<&Prec>,
    alias: Option<&Alias>,
    field: Option<&str>,
) -> Result<()> {
    accounting::storage::<T>(budget, "prepare", 1)?;
    if let Some(prec) = prec {
        accounting::prec(budget, prec)?;
    }
    if let Some(alias) = alias {
        accounting::text(budget, &alias.value)?;
    }
    if let Some(field) = field {
        accounting::text(budget, field)?;
    }
    Ok(())
}

impl Annotation {
    fn charge(&self, budget: &Budget) -> Result<()> {
        charge_fields::<Self>(
            budget,
            self.prec.as_ref(),
            self.alias.as_ref(),
            self.field.as_deref(),
        )
    }

    fn over(&self, inner: &Self, budget: &Budget) -> Result<Self> {
        self.charge(budget)?;
        inner.charge(budget)?;
        Ok(Self {
            prec: self.prec.clone().or_else(|| inner.prec.clone()),
            assoc: self.assoc.or(inner.assoc),
            alias: self.alias.clone().or_else(|| inner.alias.clone()),
            field: self.field.clone().or_else(|| inner.field.clone()),
            reserved: self.reserved.or(inner.reserved),
            dynamic: self.dynamic.or(inner.dynamic),
        })
    }
}

impl Context {
    fn charge(&self, budget: &Budget) -> Result<()> {
        charge_fields::<Self>(
            budget,
            Some(&self.prec),
            self.alias.as_ref(),
            self.field.as_deref(),
        )
    }

    fn annotated(&self, annotation: &Annotation, budget: &Budget) -> Result<Self> {
        self.charge(budget)?;
        annotation.charge(budget)?;
        Ok(Self {
            prec: annotation.prec.clone().unwrap_or_else(|| self.prec.clone()),
            assoc: annotation.assoc.or(self.assoc),
            alias: self.alias.clone().or_else(|| annotation.alias.clone()),
            field: if self.caller_field {
                self.field.clone()
            } else {
                annotation.field.clone().or_else(|| self.field.clone())
            },
            caller_field: self.caller_field,
            reserved: annotation.reserved.unwrap_or(self.reserved),
        })
    }

    fn step(&self, symbol: Sym, budget: &Budget) -> Result<Step> {
        self.charge(budget)?;
        accounting::prec(budget, &self.prec)?;
        accounting::storage::<Step>(budget, "prepare", 1)?;
        Ok(Step {
            symbol,
            prec: self.prec.clone(),
            shift_prec: self.prec.clone(),
            assoc: self.assoc,
            alias: self.alias.clone(),
            field: self.field.clone(),
            reserved: self.reserved,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InlineMode {
    Expand,
    Preserve,
}

struct Builder<'a> {
    reachable_rules: Vec<bool>,
    repeat_occurrences: HashMap<usize, usize>,
    inline_mode: InlineMode,
    budget: &'a Budget,
    lowering_depth: usize,
    arena_depth: Vec<usize>,
    input: &'a InputGrammar,
    out: PreparedGrammar,
    rules: HashMap<Box<str>, usize>,
    symbols: HashMap<Box<str>, Sym>,
    inline: HashSet<Box<str>>,
    inline_cache: HashMap<usize, ExprId>,
    inline_stack: Vec<usize>,
    declarations: HashMap<Rule, Sym>,
    external_for: HashMap<Sym, Sym>,
    reserved: HashMap<Box<str>, u16>,
    arena: Vec<Expr>,
    interned: HashMap<Expr, ExprId>,
    repeats: HashMap<(ExprId, Context), Sym>,
    factors: HashMap<(ExprId, Context), Sym>,
    flat_cache: HashMap<(ExprId, Context, flatten::Tail), Vec<Production>>,
    counters: HashMap<(Box<str>, &'static str), usize>,
}

/// Prepare a loaded grammar deterministically under the permission shared by
/// the complete compilation, without expanding sequence choices exponentially.
/// Declaration order, not hash-map iteration, drives IR.
///
/// # Errors
/// Undefined names, invalid lexical content, recursive inlining, or symbol-space
/// overflow are reported with the responsible rule or grammar property.
/// Resource refusals for programmatic/derived nesting, traversal, expansion and
/// copies come before recursive normalization begins.
pub fn prepare(input: &InputGrammar, budget: &Budget) -> Result<PreparedGrammar> {
    let mut prepared = prepare_mode(input, budget, InlineMode::Expand)?;
    if input.inline.is_empty() {
        prepared.subtype_members = alias_uses::direct_members(&prepared, Some, budget)?;
    } else {
        let declarations = prepare_mode(input, budget, InlineMode::Preserve)?;
        prepared.declared_alias_uses = Some(alias_uses::collect(&declarations, &mut prepared, budget)?);
    }
    Ok(prepared)
}

fn prepare_mode(
    input: &InputGrammar,
    budget: &Budget,
    mode: InlineMode,
) -> Result<PreparedGrammar> {
    accounting::input(budget, input)?;
    if input.rules.is_empty() {
        return Err(error("rules must contain a start rule"));
    }
    budget.alloc("prepare", input.inline.len(), 64)?;
    let mut builder = Builder {
        reachable_rules: Vec::new(),
        repeat_occurrences: HashMap::new(),
        inline_mode: mode,
        budget,
        lowering_depth: 0,
        arena_depth: Vec::new(),
        input,
        out: PreparedGrammar {
            name: input.name.clone(),
            metadata: input.metadata,
            precedence_orders: input.precedences.clone(),
            generator: input.generator,
            ..PreparedGrammar::default()
        },
        rules: HashMap::new(),
        symbols: HashMap::new(),
        inline: input.inline.iter().cloned().collect(),
        inline_cache: HashMap::new(),
        inline_stack: Vec::new(),
        declarations: HashMap::new(),
        external_for: HashMap::new(),
        reserved: HashMap::new(),
        arena: Vec::new(),
        interned: HashMap::new(),
        repeats: HashMap::new(),
        factors: HashMap::new(),
        flat_cache: HashMap::new(),
        counters: HashMap::new(),
    };
    builder.run()?;
    finish::prune(&mut builder.out, budget)?;
    builder.assign_helper_names()?;
    budget.check("prepare")?;
    Ok(builder.out)
}

fn error(message: impl Into<String>) -> CompileError {
    CompileError::new("prepare", message)
}

fn index(len: usize, space: &str) -> Result<u16> {
    u16::try_from(len).map_err(|_| error(format!("too many {space} (maximum {MAX_IDS})")))
}

impl Builder<'_> {
    fn assign_helper_names(&mut self) -> Result<()> {
        let mut order = Vec::new();
        for (slot, variable) in self.out.variables.iter().enumerate() {
            self.budget.work("prepare", 1)?;
            if let Some(origin) = variable.helper_origin {
                accounting::storage::<(usize, crate::grammar::HelperOrigin)>(
                    self.budget,
                    "prepare",
                    1,
                )?;
                order.push((slot, origin));
            }
        }
        let levels = (usize::BITS - order.len().leading_zeros()) as usize;
        self.budget
            .work("prepare", order.len().saturating_mul(levels.max(1)))?;
        order.sort_by_key(|&(slot, origin)| (origin, slot));
        let mut occupied = HashSet::new();
        for (name, _) in &self.input.rules {
            self.budget.alloc("prepare", 1, name.len() + 64)?;
            occupied.insert(name.clone());
        }
        for variable in &self.out.variables {
            if variable.helper_origin.is_none() {
                self.budget.alloc("prepare", 1, variable.name.len() + 64)?;
                occupied.insert(variable.name.clone());
            }
        }
        let mut counters = std::collections::BTreeMap::<usize, usize>::new();
        for (slot, origin) in order {
            let owner = &self.input.rules[origin.rule].0;
            let count = counters.entry(origin.rule).or_default();
            loop {
                *count += 1;
                self.budget.work("prepare", owner.len() + 1)?;
                self.budget.alloc("prepare", 1, owner.len() + 96)?;
                let name: Box<str> = format!("{owner}_repeat{count}").into();
                if occupied.insert(name.clone()) {
                    self.out.variables[slot].name = name;
                    break;
                }
            }
        }
        Ok(())
    }

    fn retain_helper_origin(&mut self, symbol: Sym, owner: &str) -> Result<()> {
        let rule = self
            .rules
            .get(owner)
            .copied()
            .ok_or_else(|| error("repeat owner is not a declared rule"))?;
        self.budget.work("prepare", 1)?;
        let counter = self.repeat_occurrences.entry(rule).or_default();
        let origin = crate::grammar::HelperOrigin {
            rule,
            occurrence: *counter,
        };
        *counter += 1;
        let slot = &mut self.out.variables[usize::from(symbol.index)].helper_origin;
        let rank = |origin: crate::grammar::HelperOrigin| {
            (
                !self.reachable_rules[origin.rule],
                origin.rule,
                origin.occurrence,
            )
        };
        if slot.is_none_or(|old| rank(origin) < rank(old)) {
            *slot = Some(origin);
        }
        Ok(())
    }

    fn expands_inline(&self, name: &str) -> bool {
        self.inline_mode == InlineMode::Expand && self.inline.contains(name)
    }

    fn run(&mut self) -> Result<()> {
        for (i, (name, _)) in self.input.rules.iter().enumerate() {
            self.name_entry(name)?;
            if self.rules.insert(name.clone(), i).is_some() {
                return Err(error(format!("duplicate rule {name:?}")));
            }
        }
        for name in &self.input.inline {
            self.budget.work("prepare", 1)?;
            if !self.rules.contains_key(name) {
                return Err(error(format!("inline: undefined rule {name:?}")));
            }
            if name == &self.input.rules[0].0 {
                return Err(error(format!("cannot inline start rule {name:?}")));
            }
            let body = &self.input.rules[self.rules[name]].1;
            // A whole hidden repetition owns recursion and keeps its symbol.
            if self.rule_visibility(name)? == Visibility::Hidden
                && matches!(body, Rule::Repeat1(_))
                && !lexical::whole_token(body)
            {
                self.inline.remove(name);
            }
        }
        let reachable = reachability::rules(self.input, &self.rules, self.budget)?;
        accounting::storage::<bool>(self.budget, "prepare", reachable.len())?;
        reachable.clone_into(&mut self.reachable_rules);
        let promoted = self.promoted(&reachable)?;
        for (name, _) in &self.input.rules {
            self.budget.work("prepare", 1)?;
            if self.expands_inline(name) {
                continue;
            }
            if !promoted.contains(name) {
                self.name_entry(name)?;
                self.name_entry(name)?;
                let symbol = self.variable(name.clone(), self.rule_visibility(name)?)?;
                self.symbols.insert(name.clone(), symbol);
            }
        }
        self.extract_tokens(&reachable, &promoted)?;
        self.externals()?;
        self.reserved_sets()?;
        self.lower_rules(&reachable)?;
        self.metadata()
    }

    fn name_entry(&self, name: &str) -> Result<()> {
        accounting::text(self.budget, name)?;
        self.budget.alloc("prepare", 1, 128)
    }

    fn charge_expr(&self, expression: &Expr) -> Result<()> {
        accounting::storage::<Expr>(self.budget, "prepare", 1)?;
        match expression {
            Expr::Seq(members) | Expr::Choice(members) => {
                accounting::storage::<ExprId>(self.budget, "prepare", members.len())?;
            }
            Expr::Annotate(annotation, _) => annotation.charge(self.budget)?,
            Expr::Empty | Expr::Atom(_) | Expr::Repeat(..) | Expr::Inline(_) => {}
        }
        Ok(())
    }

    /// Rule `i` is wholly one token and may become a terminal of its own.
    fn promotable(&self, i: usize, name: &str, body: &Rule) -> bool {
        i != 0 && !self.inline.contains(name) && lexical::whole_token(body)
    }

    fn rule_visibility(&self, name: &str) -> Result<Visibility> {
        self.budget.work("prepare", self.input.supertypes.len())?;
        Ok(if self.input.supertypes.iter().any(|n| &**n == name) {
            Visibility::Hidden
        } else {
            lexical::visibility(name)
        })
    }

    fn variable(&mut self, name: Box<str>, visibility: Visibility) -> Result<Sym> {
        accounting::storage::<Variable>(self.budget, "prepare", 1)?;
        let symbol = Sym::non_terminal(index(self.out.variables.len(), "variables")?);
        self.out.variables.push(Variable {
            name,
            visibility,
            productions: Vec::new(),
            self_repeat: false,
            helper_origin: None,
        });
        Ok(symbol)
    }

    fn generated(&mut self, owner: &str, suffix: &'static str) -> Result<Sym> {
        self.name_entry(owner)?;
        self.budget.alloc(
            "prepare",
            owner
                .len()
                .checked_add(suffix.len())
                .and_then(|n| n.checked_add(32))
                .ok_or_else(|| CompileError::resource("prepare", "helper name arithmetic"))?,
            1,
        )?;
        let count = self.counters.entry((owner.into(), suffix)).or_default();
        *count += 1;
        let mut name: Box<str> = format!("{owner}_{suffix}{count}").into();
        // User-defined names never collide with helper identities.
        while self.rules.contains_key(&name) {
            self.budget.work("prepare", name.len())?;
            self.budget.alloc(
                "prepare",
                name.len()
                    .checked_add(32)
                    .ok_or_else(|| CompileError::resource("prepare", "helper name arithmetic"))?,
                1,
            )?;
            *count += 1;
            name = format!("{owner}_{suffix}{count}").into();
        }
        self.variable(name, Visibility::Auxiliary)
    }
}
