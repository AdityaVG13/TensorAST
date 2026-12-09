//! Token owners and promotion, token extraction in declaration order, external
//! bindings and reserved-set declarations.

use super::lexical::{self, TokenKey};
use super::{Builder, Result, error, index};
use crate::compile::{CompileError, control::Budget};
use crate::grammar::{External, Rule, Sym, TokenRule, Visibility, accounting};
use std::collections::{HashMap, HashSet};

/// Owner of the token a PATTERN external gets when it is also an extra but no
/// rule-level token spells it. Oracle (haskell --symbols): the token is the
/// hidden `_token<N>`, numbered after every rule-level token.
const ORPHAN_EXTRA_PATTERN: &str = "";

impl Builder<'_> {
    /// Rules promoted to named terminals. A unique named owner promotes a
    /// token. If a token is also used anonymously or owned by several rules,
    /// those rules remain wrappers.
    pub(super) fn promoted(&self, reachable: &[bool]) -> Result<HashSet<Box<str>>> {
        let mut owners = HashMap::<TokenKey, usize>::new();
        let mut anonymous = HashSet::new();
        for (i, (name, body)) in self.input.rules.iter().enumerate() {
            self.budget.work("prepare", 1)?;
            if !reachable[i] {
                continue;
            }
            if self.promotable(i, name, body) {
                self.budget.alloc("prepare", 1, 128)?;
                *owners
                    .entry(lexical::key(body, name, self.budget)?)
                    .or_default() += 1;
            } else {
                anonymous_keys(body, name, &mut anonymous, self.budget)?;
            }
        }
        for external in &self.input.externals {
            self.budget.work("prepare", 1)?;
            if matches!(external, Rule::String(_)) {
                self.budget.alloc("prepare", 1, 128)?;
                anonymous.insert(lexical::key(external, "externals", self.budget)?);
            }
        }
        let mut promoted = HashSet::new();
        for (i, (name, body)) in self.input.rules.iter().enumerate() {
            self.budget.work("prepare", 1)?;
            if !reachable[i] || !self.promotable(i, name, body) {
                continue;
            }
            let key = lexical::key(body, name, self.budget)?;
            // CLI e1lex1/e1lex2: a hidden rule whose token is a literal string
            // stays a wrapper around the anonymous string token; hidden
            // pattern tokens and visible rules are promoted. A pre-`$schema`
            // description promotes the literal too (see Generator).
            let hidden_literal = !self.input.generator.hidden_literal_terminals()
                && self.rule_visibility(name)? == Visibility::Hidden
                && lexical::parts(body, name, self.budget)?.from_string;
            if owners.get(&key) == Some(&1) && !anonymous.contains(&key) && !hidden_literal {
                self.name_entry(name)?;
                promoted.insert(name.clone());
            }
        }
        Ok(promoted)
    }

pub(super) fn extract_tokens(
    &mut self,
    reachable: &[bool],
    promoted: &HashSet<Box<str>>,
) -> Result<()> {
    let prune_anonymous = self.input.word.is_some()
        && self.input.generator.prunes_unreachable_tokens();
    for (i, (name, body)) in self.input.rules.iter().enumerate() {
        self.budget.work("prepare", 1)?;
        if !reachable[i] && (prune_anonymous || self.promotable(i, name, body)) {
            continue;
        }
        if promoted.contains(name) {
            let token = self.add_token(body, Some(name), name)?;
            self.name_entry(name)?;
            self.symbols.insert(name.clone(), token);
        } else if self.promotable(i, name, body) {
            self.add_token(body, None, name)?;
        } else {
            self.extract(body, name)?;
        }
    }
    Ok(())
}

    pub(super) fn add_token(
        &mut self,
        body: &Rule,
        named: Option<&str>,
        owner: &str,
    ) -> Result<Sym> {
        let token = lexical::parts(body, owner, self.budget)?;
        let key = token.key(self.budget)?;
        if named.is_none()
            && let Some(symbol) = self.anonymous.get(&key) {
                return Ok(*symbol);
            }
        let (name, visibility) = if let Some(name) = named {
            self.name_entry(name)?;
            (Box::<str>::from(name), self.rule_visibility(name)?)
        } else if let Rule::String(text) = &token.rule {
            self.name_entry(text)?;
            (text.clone(), Visibility::Anonymous)
        } else {
            self.name_entry(owner)?;
            self.budget.alloc(
                "prepare",
                owner
                    .len()
                    .checked_add(32)
                    .ok_or_else(|| CompileError::resource("prepare", "token name arithmetic"))?,
                1,
            )?;
            let count = self.counters.entry((owner.into(), "token")).or_default();
            *count += 1;
            (
                format!("{owner}_token{count}").into(),
                Visibility::Auxiliary,
            )
        };
        let symbol = Sym::terminal(index(self.out.tokens.len(), "tokens")?);
        accounting::storage::<TokenRule>(self.budget, "prepare", 1)?;
        self.out.tokens.push(TokenRule {
            name,
            visibility,
            rule: token.rule,
            precedence: token.precedence,
            immediate: token.immediate,
            from_string: token.from_string,
        });
        if named.is_none() {
            self.budget.alloc("prepare", 1, 128)?;
            self.anonymous.insert(key, symbol);
        }
        Ok(symbol)
    }

    fn extract(&mut self, rule: &Rule, owner: &str) -> Result<()> {
        self.budget.work("prepare", 1)?;
        if lexical::whole_token(rule) {
            self.add_token(rule, None, owner)?;
            return Ok(());
        }
        for child in rule.children() {
            self.extract(child, owner)?;
        }
        Ok(())
    }

    pub(super) fn externals(&mut self) -> Result<()> {
        let mut names = HashSet::new();
        for declaration in &self.input.externals {
            accounting::rule(self.budget, declaration)?;
            let (name, visibility, internal) = match declaration {
                Rule::Symbol(name) => (
                    name.clone(),
                    self.rule_visibility(name)?,
                    self.symbols.get(name).copied(),
                ),
                Rule::String(name) => (
                    name.clone(),
                    Visibility::Anonymous,
                    self.anonymous
                        .get(&lexical::key(declaration, "externals", self.budget)?)
                        .copied(),
                ),
                // Oracle (bash 0.25.1 --symbols): a PATTERN external gets no
                // symbol of its own; it binds the identical rule-level pattern
                // token (`/\n/` -> `heredoc_redirect_token1`).
                Rule::Pattern { .. } => {
                    let key = lexical::key(declaration, "externals", self.budget)?;
                    let internal = match self.anonymous.get(&key).copied() {
                        Some(internal) => internal,
                        None if self.input.extras.iter().any(|extra| extra == declaration) => {
                            self.add_token(declaration, None, ORPHAN_EXTRA_PATTERN)?
                        }
                        None => {
                            return Err(error(format!(
                                "externals: pattern {declaration:?} matches no rule-level token"
                            )));
                        }
                    };
                    let token = usize::from(internal.index);
                    let row = self.out.tokens.get(token).ok_or_else(|| {
                        error(format!(
                            "externals: pattern {declaration:?} has no token row"
                        ))
                    })?;
                    self.name_entry(&row.name)?;
                    (row.name.clone(), row.visibility, Some(internal))
                }
                _ => {
                    return Err(error(format!(
                        "externals: expected SYMBOL, STRING or PATTERN, got {declaration:?}"
                    )));
                }
            };
            self.name_entry(&name)?;
            self.name_entry(&name)?;
            accounting::storage::<External>(self.budget, "prepare", 1)?;
            if !names.insert((name.clone(), visibility)) {
                return Err(error(format!("duplicate external {name:?}")));
            }
            let symbol = Sym::external(index(self.out.externals.len(), "externals")?);
            self.out.externals.push(External {
                name: name.clone(),
                visibility,
                internal,
            });
            if let Some(internal) = internal {
                self.budget.alloc("prepare", 1, 64)?;
                self.external_for.insert(internal, symbol);
            }
            if matches!(declaration, Rule::Symbol(_)) && internal.is_none() {
                self.budget.alloc("prepare", 1, 128)?;
                self.symbols.insert(name, symbol);
            }
        }
        Ok(())
    }

    /// ABI15 CLI w2d-reserved-scope: the FIRST declared set is default, even
    /// if a later property is named `global`. Zero means unannotated; explicit
    /// contexts are encoded as index+1 for the LR word steps.
    pub(super) fn reserved_sets(&mut self) -> Result<()> {
        if self.input.reserved.is_empty() {
            self.name_entry("global")?;
            self.out.reserved_sets.push(("global".into(), Vec::new()));
            return Ok(());
        }
        for (i, (name, _)) in self.input.reserved.iter().enumerate() {
            self.name_entry(name)?;
            self.name_entry(name)?;
            if self
                .reserved
                .insert(name.clone(), index(i + 1, "reserved sets")?)
                .is_some()
            {
                return Err(error(format!("duplicate reserved set {name:?}")));
            }
            self.out.reserved_sets.push((name.clone(), Vec::new()));
        }
        Ok(())
    }
}

fn anonymous_keys(
    rule: &Rule,
    owner: &str,
    keys: &mut HashSet<TokenKey>,
    budget: &Budget,
) -> Result<()> {
    budget.work("prepare", 1)?;
    if lexical::whole_token(rule) {
        budget.alloc("prepare", 1, 128)?;
        keys.insert(lexical::key(rule, owner, budget)?);
        return Ok(());
    }
    for child in rule.children() {
        anonymous_keys(child, owner, keys, budget)?;
    }
    Ok(())
}
