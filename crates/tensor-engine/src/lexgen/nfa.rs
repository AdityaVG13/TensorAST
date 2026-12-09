//! Thompson construction over bytes. A Unicode class is lowered with the
//! public regex-syntax UTF-8 range iterator; suffix hash-consing keeps large
//! property classes compact. The prepared token's outer lexical precedence
//! belongs to its accept state; PREC below a combinator is transparent.

use super::pattern;
use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::Rule;
use crate::lexer::Accept;
use regex_syntax::hir::{Class, Hir, HirKind};
use regex_syntax::utf8::Utf8Sequences;
use std::collections::HashMap;

const MAX_NFA_STATES: usize = 262_144;
const MAX_REPEAT: u32 = 4096;

#[derive(Clone, Copy, Debug)]
pub(super) struct Edge {
    pub lo: u8,
    pub hi: u8,
    pub to: usize,
}

#[derive(Default)]
pub(super) struct Node {
    pub epsilon: Vec<usize>,
    pub edges: Vec<Edge>,
    pub accept: Option<Accept>,
}

#[derive(Clone, Copy)]
pub(super) struct Fragment {
    pub start: usize,
    pub end: usize,
}

pub(super) struct Nfa {
    pub nodes: Vec<Node>,
    pub budget: Budget,
    pub stage: &'static str,
}

fn error(detail: impl Into<String>) -> CompileError {
    CompileError::new("lexgen", detail)
}

impl Nfa {
    pub fn new(budget: &Budget, stage: &'static str) -> Self {
        Self {
            nodes: Vec::new(),
            budget: budget.clone(),
            stage,
        }
    }

    pub fn node(&mut self) -> Result<usize, CompileError> {
        self.budget.work(self.stage, 1)?;
        self.budget.alloc(self.stage, 1, size_of::<Node>())?;
        self.budget.cells(self.stage, 1)?;
        if self.nodes.len() >= MAX_NFA_STATES {
            return Err(error(format!("NFA exceeds {MAX_NFA_STATES} states")));
        }
        let index = self.nodes.len();
        self.nodes.push(Node::default());
        Ok(index)
    }

    fn empty(&mut self) -> Result<Fragment, CompileError> {
        let start = self.node()?;
        let end = self.node()?;
        self.link(start, end)?;
        Ok(Fragment { start, end })
    }

    fn link(&mut self, from: usize, to: usize) -> Result<(), CompileError> {
        self.budget.work(self.stage, 1)?;
        self.budget.alloc(self.stage, 1, size_of::<usize>())?;
        self.nodes[from].epsilon.push(to);
        Ok(())
    }

    fn edge(&mut self, from: usize, edge: Edge) -> Result<(), CompileError> {
        self.budget.work(self.stage, 1)?;
        self.budget.alloc(self.stage, 1, size_of::<Edge>())?;
        self.nodes[from].edges.push(edge);
        Ok(())
    }

    fn bytes(&mut self, bytes: &[u8]) -> Result<Fragment, CompileError> {
        let start = self.node()?;
        let mut end = start;
        for &byte in bytes {
            let next = self.node()?;
            self.edge(
                end,
                Edge {
                    lo: byte,
                    hi: byte,
                    to: next,
                },
            )?;
            end = next;
        }
        Ok(Fragment { start, end })
    }

    fn join(&mut self, a: Fragment, b: Fragment) -> Result<Fragment, CompileError> {
        self.link(a.end, b.start)?;
        Ok(Fragment {
            start: a.start,
            end: b.end,
        })
    }

    fn choice(&mut self, branches: Vec<Fragment>) -> Result<Fragment, CompileError> {
        let start = self.node()?;
        let end = self.node()?;
        for branch in branches {
            self.link(start, branch.start)?;
            self.link(branch.end, end)?;
        }
        Ok(Fragment { start, end })
    }

    fn repeat<F>(
        &mut self,
        min: u32,
        max: Option<u32>,
        mut make: F,
    ) -> Result<Fragment, CompileError>
    where
        F: FnMut(&mut Self) -> Result<Fragment, CompileError>,
    {
        if min > MAX_REPEAT || max.is_some_and(|n| n > MAX_REPEAT) {
            return Err(error(format!("pattern repetition exceeds {MAX_REPEAT}")));
        }
        let mut result = self.empty()?;
        for _ in 0..min {
            let part = make(self)?;
            result = self.join(result, part)?;
        }
        if let Some(max) = max {
            for _ in min..max {
                let part = make(self)?;
                let end = self.node()?;
                self.link(result.end, end)?;
                self.link(result.end, part.start)?;
                self.link(part.end, end)?;
                result.end = end;
            }
        } else {
            let part = make(self)?;
            let end = self.node()?;
            self.link(result.end, end)?;
            self.link(result.end, part.start)?;
            self.link(part.end, part.start)?;
            self.link(part.end, end)?;
            result.end = end;
        }
        Ok(result)
    }

    pub fn rule(&mut self, rule: &Rule) -> Result<Fragment, CompileError> {
        self.rule_at(rule, 0)
    }

    fn rule_at(&mut self, rule: &Rule, depth: usize) -> Result<Fragment, CompileError> {
        self.budget.depth(self.stage, depth)?;
        match rule {
            Rule::Blank => self.empty(),
            Rule::String(text) => self.bytes(text.as_bytes()),
            Rule::Pattern { value, flags } => {
                let hir = pattern::parse(value, flags, &self.budget, self.stage)?;
                self.hir_at::<true>(&hir, depth + 1)
            }
            Rule::Seq(members) => {
                let mut result = self.empty()?;
                for member in members {
                    let part = self.rule_at(member, depth + 1)?;
                    result = self.join(result, part)?;
                }
                Ok(result)
            }
            Rule::Choice(members) => {
                self.budget
                    .alloc(self.stage, members.len(), size_of::<Fragment>())?;
                let mut branches = Vec::with_capacity(members.len());
                for member in members {
                    branches.push(self.rule_at(member, depth + 1)?);
                }
                self.choice(branches)
            }
            Rule::Repeat(content) => self.repeat(0, None, |nfa| nfa.rule_at(content, depth + 1)),
            Rule::Repeat1(content) => self.repeat(1, None, |nfa| nfa.rule_at(content, depth + 1)),
            // These wrappers carry syntax metadata. They can occur when a
            // producer hands us an unstripped token wrapper; no separators are
            // ever consumed *within* a token.
            Rule::Prec { content, .. }
            | Rule::Token { content, .. }
            | Rule::Field { content, .. }
            | Rule::Alias { content, .. }
            | Rule::DynamicPrec { content, .. }
            | Rule::Reserved { content, .. } => self.rule_at(content, depth + 1),
            Rule::Symbol(name) => Err(error(format!("unexpanded symbol {name:?} inside token"))),
        }
    }

    pub(super) fn hir(&mut self, hir: &Hir) -> Result<Fragment, CompileError> {
        self.hir_at::<false>(hir, 0)
    }

    fn hir_at<const GRAMMAR: bool>(
        &mut self,
        hir: &Hir,
        depth: usize,
    ) -> Result<Fragment, CompileError> {
        self.budget.depth(self.stage, depth)?;
        match hir.kind() {
            HirKind::Empty => self.empty(),
            HirKind::Literal(literal) => self.bytes(&literal.0),
            HirKind::Concat(members) => {
                let mut result = self.empty()?;
                for member in members {
                    let part = self.hir_at::<GRAMMAR>(member, depth + 1)?;
                    result = self.join(result, part)?;
                }
                Ok(result)
            }
            HirKind::Alternation(members) => {
                self.budget
                    .alloc(self.stage, members.len(), size_of::<Fragment>())?;
                let mut branches = Vec::with_capacity(members.len());
                for member in members {
                    branches.push(self.hir_at::<GRAMMAR>(member, depth + 1)?);
                }
                self.choice(branches)
            }
            HirKind::Capture(capture) => self.hir_at::<GRAMMAR>(&capture.sub, depth + 1),
            HirKind::Repetition(repetition) => self.repeat(repetition.min, repetition.max, |nfa| {
                nfa.hir_at::<GRAMMAR>(&repetition.sub, depth + 1)
            }),
            HirKind::Look(look) => Err(error(format!(
                "zero-width assertion {look:?} is not a token atom"
            ))),
            HirKind::Class(class) => self.class::<GRAMMAR>(class),
        }
    }

    fn class<const GRAMMAR: bool>(&mut self, class: &Class) -> Result<Fragment, CompileError> {
        let start = self.node()?;
        let end = self.node()?;
        match class {
            Class::Bytes(class) => {
                for range in class.iter() {
                    self.edge(
                        start,
                        Edge {
                            lo: range.start(),
                            hi: range.end(),
                            to: end,
                        },
                    )?;
                }
            }
            Class::Unicode(class) => {
                // A default transition over the scalar alphabet is guarded by
                // nonzero lookahead. Explicit finite classes still accept NUL.
                // Query regexes see the caller's original scalar alphabet.
                let default_ascii = GRAMMAR
                    && class.ranges().last().is_some_and(|r| {
                        r.end() == char::MAX
                            && (u32::from(r.start()) <= 128
                                || r.start() == '\u{e000}'
                                    && class.ranges().iter().rev().nth(1).is_some_and(|p| {
                                        p.end() == '\u{d7ff}' && u32::from(p.start()) <= 128
                                    }))
                    });
                let mut suffixes = HashMap::<(u8, u8, usize), usize>::new();
                for range in class.iter() {
                    self.budget.work(self.stage, 1)?;
                    let lo = if default_ascii {
                        range.start().max('\u{1}')
                    } else {
                        range.start()
                    };
                    if lo > range.end() {
                        continue;
                    }
                    for sequence in Utf8Sequences::new(lo, range.end()) {
                        self.budget.work(self.stage, 1)?;
                        let ranges = sequence.as_slice();
                        let Some(first) = ranges.first() else {
                            continue;
                        };
                        let mut tail = end;
                        for range in ranges[1..].iter().rev() {
                            let key = (range.start, range.end, tail);
                            tail = if let Some(&node) = suffixes.get(&key) {
                                node
                            } else {
                                let node = self.node()?;
                                self.edge(
                                    node,
                                    Edge {
                                        lo: range.start,
                                        hi: range.end,
                                        to: tail,
                                    },
                                )?;
                                self.budget.alloc(
                                    self.stage,
                                    1,
                                    size_of::<((u8, u8, usize), usize)>() * 2,
                                )?;
                                suffixes.insert(key, node);
                                node
                            };
                        }
                        self.edge(
                            start,
                            Edge {
                                lo: first.start,
                                hi: first.end,
                                to: tail,
                            },
                        )?;
                    }
                }
                let edges = &mut self.nodes[start].edges;
                self.budget
                    .work(self.stage, edges.len().saturating_mul(usize::BITS as usize))?;
                self.budget
                    .alloc(self.stage, edges.len(), size_of::<Edge>())?;
                edges.sort_unstable_by_key(|edge| (edge.to, edge.lo, edge.hi));
                let mut compact: Vec<Edge> = Vec::with_capacity(edges.len());
                for &edge in edges.iter() {
                    if let Some(last) = compact.last_mut()
                        && last.to == edge.to
                        && u16::from(edge.lo) <= u16::from(last.hi) + 1
                    {
                        last.hi = last.hi.max(edge.hi);
                        continue;
                    }
                    compact.push(edge);
                }
                *edges = compact;
            }
        }
        Ok(Fragment { start, end })
    }
}
