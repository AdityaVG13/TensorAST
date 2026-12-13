//! Rule bodies to the interned expression arena, with inline rules expanded
//! at their references, then flattened into each variable's productions.

use super::{error, flatten, Annotation, Builder, Context, Expr, ExprId, Result};
use crate::compile::CompileError;
use crate::grammar::{accounting, Alias, Rule, SymKind, Visibility};

impl Builder<'_> {
    /// Reachable bodies claim token/helper names first. Still validate dead
    /// definitions, without letting them influence promotion or ordering.
    pub(super) fn lower_rules(&mut self, reachable: &[bool]) -> Result<()> {
        for pass in [true, false] {
            for (i, (name, body)) in self.input.rules.iter().enumerate() {
                self.budget.work("prepare", 1)?;
                if reachable[i] != pass {
                    continue;
                }
                if self.expands_inline(name) {
                    self.inline_expr(i)?;
                    continue;
                }
                let Some(symbol) = self.symbols.get(name).copied() else {
                    continue;
                };
                if symbol.kind != SymKind::NonTerminal {
                    continue;
                }
                let slot = usize::from(symbol.index);
                let hidden_repeat = match body {
                    Rule::Repeat1(content)
                        if self.out.variables[slot].visibility == Visibility::Hidden =>
                    {
                        Some(content)
                    }
                    _ => None,
                };
                self.out.variables[slot].self_repeat = hidden_repeat.is_some();
                let mut productions = if let Some(content) = hidden_repeat {
                    // A hidden rule that is wholly REPEAT1 recurses on itself; its
                    // splice hides the nesting, so no helper symbol exists
                    // (oracle tables: lua/r `_*_string_content`).
                    let content = self.lower(content, name)?;
                    self.recursive(content, symbol, name)?
                } else {
                    let expression = if self.promotable(i, name, body) {
                        let atom = self.token_atom(body, name)?;
                        self.intern(atom)?
                    } else {
                        self.lower(body, name)?
                    };
                    self.flatten(expression, &Context::default(), name)?
                };
                flatten::dedup(&mut productions, self.budget)?;
                self.out.variables[slot].productions = productions;
            }
        }
        Ok(())
    }

    pub(super) fn intern(&mut self, expression: Expr) -> Result<ExprId> {
        self.charge_expr(&expression)?;
        if let Some(id) = self.interned.get(&expression) {
            return Ok(*id);
        }
        let nested = match &expression {
            Expr::Seq(members) | Expr::Choice(members) => members
                .iter()
                .map(|id| self.arena_depth[*id])
                .max()
                .unwrap_or(0),
            Expr::Repeat(id, _) | Expr::Annotate(_, id) | Expr::Inline(id) => self.arena_depth[*id],
            Expr::Empty | Expr::Atom(_) => 0,
        };
        let depth = nested
            .checked_add(1)
            .ok_or_else(|| CompileError::resource("prepare", "expression depth arithmetic"))?;
        self.budget.depth("prepare", depth)?;
        self.charge_expr(&expression)?;
        accounting::storage::<usize>(self.budget, "prepare", 1)?;
        self.budget.alloc("prepare", 1, 128)?;
        let id = self.arena.len();
        self.arena.push(expression.clone());
        self.arena_depth.push(depth);
        self.interned.insert(expression, id);
        Ok(id)
    }

    pub(super) fn inline_expr(&mut self, i: usize) -> Result<ExprId> {
        self.budget
            .work("prepare", self.inline_stack.len().max(1))?;
        if let Some(id) = self.inline_cache.get(&i) {
            return Ok(*id);
        }
        let (name, body) = &self.input.rules[i];
        if self.inline_stack.contains(&i) {
            return Err(error(format!("recursive inline rule {name:?}")));
        }
        self.budget.depth("prepare", self.inline_stack.len() + 1)?;
        accounting::storage::<usize>(self.budget, "prepare", 1)?;
        self.budget.alloc("prepare", 1, 64)?;
        self.inline_stack.push(i);
        let expression = self.lower(body, name)?;
        self.inline_stack.pop();
        let expression = match self.arena[expression] {
            Expr::Annotate(..) | Expr::Choice(_) | Expr::Seq(_) => {
                self.intern(Expr::Inline(expression))?
            }
            _ => expression,
        };
        self.inline_cache.insert(i, expression);
        Ok(expression)
    }

    fn token_atom(&mut self, rule: &Rule, owner: &str) -> Result<Expr> {
        let symbol = self.add_token(rule, None, owner)?;
        Ok(Expr::Atom(
            self.external_for.get(&symbol).copied().unwrap_or(symbol),
        ))
    }

    fn lower(&mut self, rule: &Rule, owner: &str) -> Result<ExprId> {
        self.lower_context(rule, owner, None, false)
    }

    // ABI15 w2d-reserved-shapes: distribute reservation over original syntax
    // steps BEFORE inlining. An annotation on an inline reference does not
    // enter that rule, unlike one on a literal sequence/choice of words.
    fn lower_context(
        &mut self,
        rule: &Rule,
        owner: &str,
        reserved: Option<u16>,
        direct: bool,
    ) -> Result<ExprId> {
        self.budget.depth("prepare", self.lowering_depth + 1)?;
        self.lowering_depth += 1;
        let result = self.lower_context_inner(rule, owner, reserved, direct);
        self.lowering_depth -= 1;
        result
    }

    #[allow(clippy::too_many_lines)]
    fn lower_context_inner(
        &mut self,
        rule: &Rule,
        owner: &str,
        reserved: Option<u16>,
        direct: bool,
    ) -> Result<ExprId> {
        let mut annotation = Annotation::default();
        let expression = match rule {
            Rule::Blank => Expr::Empty,
            Rule::Symbol(name) => {
                if self.expands_inline(name) {
                    let i = self.rules.get(name).copied().ok_or_else(|| {
                        error(format!("rule {owner:?}: undefined symbol {name:?}"))
                    })?;
                    return self.inline_expr(i);
                }
                let symbol =
                    self.symbols.get(name).copied().ok_or_else(|| {
                        error(format!("rule {owner:?}: undefined symbol {name:?}"))
                    })?;
                Expr::Atom(self.external_for.get(&symbol).copied().unwrap_or(symbol))
            }
            Rule::String(_) | Rule::Pattern { .. } | Rule::Token { .. } => {
                self.token_atom(rule, owner)?
            }
            Rule::Seq(members) | Rule::Choice(members) => {
                accounting::storage::<ExprId>(self.budget, "prepare", members.len())?;
                let mut ids = Vec::new();
                for member in members {
                    let id = self.lower_context(member, owner, reserved, false)?;
                    self.budget.work(
                        "prepare",
                        if matches!(rule, Rule::Seq(_)) {
                            1
                        } else {
                            ids.len()
                        },
                    )?;
                    if matches!(rule, Rule::Seq(_)) || !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                if matches!(rule, Rule::Seq(_)) {
                    Expr::Seq(ids)
                } else {
                    Expr::Choice(ids)
                }
            }
            Rule::Repeat(content) | Rule::Repeat1(content) => {
                let content = self.lower_context(content, owner, reserved, false)?;
                self.budget
                    .depth("prepare", self.lowering_depth + self.arena_depth[content])?;
                let helper = self.repetition(content, owner)?;
                self.retain_helper_origin(helper, owner)?;
                Expr::Repeat(content, matches!(rule, Rule::Repeat1(_)))
            }
            Rule::Prec {
                assoc,
                value,
                content,
            } => {
                accounting::prec(self.budget, value)?;
                annotation.prec = Some(value.clone());
                annotation.assoc = *assoc;
                Expr::Annotate(
                    annotation,
                    self.lower_context(content, owner, reserved, direct)?,
                )
            }
            Rule::DynamicPrec { value, content } => {
                annotation.dynamic = Some(*value);
                Expr::Annotate(
                    annotation,
                    self.lower_context(content, owner, reserved, direct)?,
                )
            }
            Rule::Field { name, content } => {
                accounting::text(self.budget, name)?;
                annotation.field = Some(name.clone());
                Expr::Annotate(
                    annotation,
                    self.lower_context(content, owner, reserved, direct)?,
                )
            }
            Rule::Alias {
                value,
                named,
                content,
            } => {
                accounting::text(self.budget, value)?;
                annotation.alias = Some(Alias {
                    value: value.clone(),
                    named: *named,
                });
                Expr::Annotate(
                    annotation,
                    self.lower_context(content, owner, reserved, direct)?,
                )
            }
            Rule::Reserved { context, content } => {
                let selected = self.reserved.get(context).copied().ok_or_else(|| {
                    error(format!(
                        "rule {owner:?}: undefined reserved set {context:?}"
                    ))
                })?;
                // Direct metadata chains keep the outer value; a combinator
                // boundary lets a nested reservation override its inherited set.
                let selected = if direct {
                    reserved.unwrap_or(selected)
                } else {
                    selected
                };
                return self.lower_context(content, owner, Some(selected), true);
            }
        };
        let expression = if matches!(&expression, Expr::Atom(_)) {
            if let Some(reserved) = reserved {
                let content = self.intern(expression)?;
                Expr::Annotate(
                    Annotation {
                        reserved: Some(reserved),
                        ..Annotation::default()
                    },
                    content,
                )
            } else {
                expression
            }
        } else {
            expression
        };
        // Directly nested metadata is one node; the outer wrapper's values win.
        // CLI e1rrf: prec(1, prec(3, seq)) reduces at 1, while e1rre's
        // prec(1, seq(p, prec(3, seq))) keeps 3 at the shared last step.
        let expression = match expression {
            Expr::Annotate(outer, content) => match &self.arena[content] {
                Expr::Annotate(inner, nested) => {
                    Expr::Annotate(outer.over(inner, self.budget)?, *nested)
                }
                _ => Expr::Annotate(outer, content),
            },
            other => other,
        };
        self.intern(expression)
    }
}
