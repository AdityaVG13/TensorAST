//! Caller constraints are domains, not unbounded history words. Expose the same
//! original-stack depth in every member of a domain, partition by the labelled
//! path, then quotient equal residual configuration sets. Different domains are
//! NEVER tie-compared. Common stack/score prefixes are parameters shared by every
//! reading: replacing them by an unknown caller over-approximates all readings
//! together. A uniform winner is consequently valid for the real caller too.

use super::{
    Analysis, BTreeMap, BTreeSet, Config, LrAction, MAX_CLOSURE, MAX_CONFIGS, Refusal, Sequence,
    Slot, Sym, version_law,
};

fn normalize_domain(analysis: &Analysis<'_>, members: &mut [Config]) -> Result<(), Refusal> {
    let Some(first) = members.first() else {
        return Ok(());
    };
    let base = first.stack.base;
    if members.iter().any(|c| c.stack.base != base) {
        return Err("caller domain has inconsistent exposed bases".into());
    }
    let mut common = first.stack.tail.len();
    for member in members.iter().skip(1) {
        if common == 0 {
            break;
        }
        common = common.min(
            first
                .stack
                .tail
                .common_prefix(&member.stack.tail, &analysis.budget)?,
        );
    }
    let base = if common == 0 {
        base
    } else {
        first
            .stack
            .tail
            .get(common - 1)
            .ok_or("missing common stack tail entry")?
            .1
    };
    let offset = members.iter().map(|c| c.score).max().unwrap_or(0);
    let forest_offset = members.iter().filter_map(|c| c.forest).max().unwrap_or(0);
    for c in members {
        c.domain = 0;
        c.stack.base = base;
        if common != 0 {
            analysis.remove_prefix(&mut c.stack.tail, common)?;
        }
        c.stack.history = Sequence::default();
        c.score = c
            .score
            .checked_sub(offset)
            .ok_or("caller dynamic score overflow")?;
        c.forest = c.forest.and_then(|f| f.checked_sub(forest_offset));
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
pub(super) fn factor(analysis: &Analysis<'_>, configs: &mut Vec<Config>) -> Result<(), Refusal> {
    type CallerPath = (u32, Sequence<(Sym, u32)>);
    analysis.spend(configs.len().saturating_mul(4))?;
    if configs.len() > MAX_CONFIGS {
        return Err(Refusal::bound(
            "caller domain expansion exceeds compile resources",
        ));
    }
    // A single exact domain/history needs neither caller expansion nor a map
    // and second set of copies merely to quotient one group. Every remaining
    // semantic field is retained; distinct callers still take the full path.
    if configs.first().is_none_or(|first| {
        configs
            .iter()
            .all(|c| c.domain == first.domain && c.stack.history == first.stack.history)
    }) {
        normalize_domain(analysis, configs)?;
        configs.sort();
        configs.dedup();
        return Ok(());
    }
    analysis.copy_configs(configs)?;
    let mut depths = BTreeMap::new();
    for c in configs.iter() {
        analysis.retain::<(u32, usize)>(1)?;
        let depth = depths.entry(c.domain).or_insert(0usize);
        *depth = (*depth).max(c.stack.history.len());
    }
    let mut paths: BTreeMap<CallerPath, Vec<Config>> = BTreeMap::new();
    // Total exposed members across every domain share the subset bound, so a
    // wide caller fan-out is a named compile refusal, not unbounded memory.
    let mut exposed = 0usize;
    for config in configs.drain(..) {
        let depth = depths[&config.domain];
        analysis.retain::<Config>(1)?;
        let mut expanded = vec![config];
        while expanded
            .first()
            .is_some_and(|c| c.stack.history.len() < depth)
        {
            let mut next = Vec::new();
            for c in expanded {
                if analysis
                    .reverse
                    .get(c.stack.base as usize)
                    .is_none_or(Vec::is_empty)
                {
                    // A shorter real stack is a terminal caller domain, not a
                    // missing candidate. END cannot match a grammar RHS pop.
                    let mut c = c;
                    let old_base = c.stack.base;
                    c.stack.base = u32::MAX;
                    analysis.prepend(&mut c.stack.tail, (Sym::END, old_base, Some(0)))?;
                    analysis.push(&mut c.stack.history, (Sym::END, u32::MAX))?;
                    analysis.retain::<Config>(1)?;
                    next.push(c);
                    continue;
                }
                for &(symbol, source) in analysis
                    .reverse
                    .get(c.stack.base as usize)
                    .into_iter()
                    .flatten()
                {
                    analysis.spend(1)?;
                    let mut c = c.clone();
                    let old_base = c.stack.base;
                    c.stack.base = source;
                    analysis.prepend(
                        &mut c.stack.tail,
                        (symbol, old_base, analysis.roots(symbol)),
                    )?;
                    analysis.push(&mut c.stack.history, (symbol, source))?;
                    analysis.retain::<Config>(1)?;
                    next.push(c);
                }
            }
            next.sort();
            next.dedup();
            if next.len() > MAX_CLOSURE || exposed + next.len() > MAX_CONFIGS {
                return Err(Refusal::bound(
                    "caller domain expansion exceeds compile resources",
                ));
            }
            expanded = next;
        }
        exposed += expanded.len();
        if exposed > MAX_CONFIGS {
            return Err(Refusal::bound(
                "caller domain expansion exceeds compile resources",
            ));
        }
        for c in expanded {
            analysis.retain::<((u32, Sequence<(Sym, u32)>), Vec<Config>)>(1)?;
            analysis.retain::<Config>(1)?;
            paths
                .entry((c.domain, c.stack.history.clone()))
                .or_default()
                .push(c);
        }
    }
    let mut domains = BTreeSet::new();
    for (_, mut members) in paths {
        normalize_domain(analysis, &mut members)?;
        members.sort();
        members.dedup();
        analysis.retain::<Vec<Config>>(1)?;
        domains.insert(members);
    }
    for (domain, members) in domains.into_iter().enumerate() {
        let domain = u32::try_from(domain).map_err(|_| "too many caller domains")?;
        for mut c in members {
            c.domain = domain;
            analysis.retain::<Config>(1)?;
            configs.push(c);
        }
    }
    configs.sort();
    Ok(())
}

impl Analysis<'_> {
    // At a complete lexer join, refine all live readings together during epsilon
    // closure. Queue/out status is retained in `pending`, so consuming a token
    // is never confused with merely reducing on that token.
    pub(super) fn advance_joined(
        &self,
        configs: &[Config],
        symbol: Sym,
    ) -> Result<Vec<Config>, Refusal> {
        self.copy_configs(configs)?;
        let mut frontier = configs.to_vec();
        let mut out = Vec::new();
        let mut layers = BTreeSet::new();
        let mut steps = 0usize;
        while !frontier.is_empty() {
            let mut next = Vec::new();
            for config in frontier {
                self.spend(1)?;
                steps += 1;
                if steps > MAX_CLOSURE {
                    return Err(Refusal::bound(
                        "caller reduction closure exceeds compile resources",
                    ));
                }
                if config.accepted {
                    if symbol == Sym::END {
                        let mut config = config;
                        config.pending = false;
                        self.retain::<Config>(1)?;
                        out.push(config);
                    }
                    continue;
                }
                let actions = self
                    .automaton
                    .states
                    .get(config.stack.top() as usize)
                    .map(|s| super::super::lookup(&s.actions, symbol, &self.budget))
                    .transpose()?
                    .flatten();
                let actions = actions.map_or(&[][..], |a| a.as_slice());
                let forks = self.fork_ranks(actions)?;
                for (index, &action) in actions.iter().enumerate() {
                    // Self-target terminal extras are consumed in place (`act`).
                    if matches!(action, LrAction::Shift { state, extra: true } if state != config.stack.top())
                    {
                        continue;
                    }
                    let (mut configs, consumed) = self.act(&config, action, symbol)?;
                    self.retain::<Config>(configs.len())?;
                    let rank = forks.as_ref().and_then(|f| f.get(index)).copied();
                    for c in &mut configs {
                        c.pending = !consumed;
                        if let Some(rank) = rank {
                            c.slot = version_law::spawned(&c.slot, Slot::from(rank));
                        }
                    }
                    if consumed {
                        out.extend(configs);
                    } else {
                        next.extend(configs);
                    }
                }
            }
            self.retain::<Config>(out.len())?;
            next.append(&mut out);
            factor(self, &mut next)?;
            self.copy_configs(&next)?;
            self.retain::<Vec<Config>>(1)?;
            // Version trails grow with every reduction; a repeated layer is a
            // repeated configuration set regardless of the trail it took.
            let mut layer = next.clone();
            for c in &mut layer {
                c.trail = 0;
                c.walk = Sequence::default();
                c.slot.clear();
            }
            if !layers.insert(layer) {
                self.retain::<Config>(next.len())?;
                return Ok(next.into_iter().filter(|c| !c.pending).collect());
            }
            self.retain::<Config>(next.len())?;
            let (pending, consumed) = next.into_iter().partition(|c| c.pending);
            frontier = pending;
            out = consumed;
        }
        Ok(out)
    }
}
