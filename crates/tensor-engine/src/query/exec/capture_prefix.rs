//! Capture iteration: completed matches scheduled into the capture stream,
//! with capture-prefix identity and retained delivery pauses (not admission).
use super::super::types::{
    NodeRef, Pattern, Query, QueryCapture, QueryCursor, QueryMatch, QueryText, charge, order,
};
use super::model::{Completed, Page, Position, Region, repeated};
use super::run::run;
use super::{exposure, pool};
use crate::control::Control;
use std::collections::BTreeMap;

struct CaptureRow {
    serial: usize,
    index: usize,
    start: u32,
    pattern: usize,
    pause: usize,
}

pub(in crate::query) fn captures<'t, 'l>(
    cursor: &mut QueryCursor,
    query: &Query,
    region: Region<'_, 't, 'l>,
    source: &[u8],
    text: &mut QueryText<'_, 't, 'l>,
    control: Option<&dyn Control>,
) -> Option<Page<'t, 'l>> {
    let root = region.root;
    let shared_pauses = pool::selected(cursor, query);
    let mut trace = pool::CaptureTrace::default();
    let mut matches = run(
        cursor,
        query,
        region,
        (source, text),
        (true, control),
        shared_pauses.then_some(&mut trace),
    );
    let mut captures = collect_capture_candidates(
        cursor,
        query,
        &mut matches,
        (source, text),
        control,
        (shared_pauses, root.start_byte()),
    )?;
    // Only the finite shared pool publishes capture-pause receipt times.
    // General and unlimited streams order a same-byte group by emission time
    // (exposure.rs: definite release and holding states), then serial order.
    // An already completed execution-root capture precedes a same-byte child.
    let exposure::Exposures {
        times: mut emitted,
        dead,
        entries,
    } = exposure::times(
        query,
        region,
        &matches,
        control,
        shared_pauses.then_some(&trace.live_ends),
    )?;
    let finite_times = if shared_pauses {
        Some(std::mem::take(&mut emitted))
    } else {
        None
    };
    if !shared_pauses {
        append_dead_captures(
            cursor,
            dead,
            &mut matches,
            &mut emitted,
            &mut captures,
            control,
        )?;
    }
    let continuing = if !shared_pauses && matches.iter().any(|m| m.provisional) {
        compute_continuing_provisionals(query, &matches, root.start_byte(), control)?
    } else {
        vec![None; matches.len()]
    };
    // A greedy extension replaces the interim list after its first capture
    // position; a same-byte ancestor and descendant still share that pause.
    captures.retain(|row| {
        continuing[row.serial].is_none_or(|at| at == row.start)
            && emitted
                .get(row.serial)
                .and_then(|vals| vals.get(row.index))
                != Some(&exposure::DROPPED)
    });
    sort_capture_rows(
        &mut captures,
        &matches,
        &emitted,
        shared_pauses,
        region,
        control,
    )?;
    let times = finite_times.as_deref().unwrap_or(&emitted);
    let (positions, ids_used, pressure_remaining) = build_capture_positions(
        captures,
        &mut matches,
        times,
        &entries,
        trace.first_pressure,
        control,
    )?;
    Some(Page::Captures {
        matches,
        positions: positions.into_iter(),
        ids_used,
        pressure_remaining,
    })
}

fn select_provisional_pauses(
    matches: &[Completed<'_, '_>],
    root_byte: u32,
    control: Option<&dyn Control>,
) -> Option<BTreeMap<usize, usize>> {
    // A traversal pause exposes the earliest provisional capture list, not one
    // list per pattern. Predicate rejection does not rewind that pause to try
    // the next pattern (html-predicate-failed-first is the negative control).
    let key = |m: &Completed<'_, '_>| {
        (
            m.matched
                .captures
                .first()
                .map_or(u32::MAX, |c| c.node.start_byte()),
            m.matched.pattern_index,
            m.serial,
        )
    };
    let mut selected = BTreeMap::new();
    for (serial, matched) in matches.iter().enumerate() {
        if !charge(control, root_byte, 1) {
            return None;
        }
        if !matched.provisional {
            continue;
        }
        if !charge(
            control,
            root_byte,
            selected.len().checked_ilog2().unwrap_or(0) as usize + 1,
        ) {
            return None;
        }
        let entry = selected.entry(matched.finish).or_insert(serial);
        if key(matched) < key(&matches[*entry]) {
            *entry = serial;
        }
    }
    Some(selected)
}

fn collect_capture_candidates<'t, 'l>(
    cursor: &QueryCursor,
    query: &Query,
    matches: &mut [Completed<'t, 'l>],
    (source, text): (&[u8], &mut QueryText<'_, 't, 'l>),
    control: Option<&dyn Control>,
    (shared_pauses, root_byte): (bool, u32),
) -> Option<Vec<CaptureRow>> {
    let selected = select_provisional_pauses(matches, root_byte, control)?;
    let mut captures = Vec::new();
    let mut prefixes = Prefixes::new(shared_pauses);
    for (serial, matched) in matches.iter_mut().enumerate() {
        if !charge(control, root_byte, 1) {
            return None;
        }
        if matched.provisional && selected.get(&matched.finish) != Some(&serial) {
            continue;
        }
        let pattern = &query.patterns[matched.matched.pattern_index];
        matched.accepted = crate::query::text::satisfies(
            pattern,
            &matched.matched.captures,
            source,
            cursor.text_mode,
            text,
            control,
        );
        let first = matched.matched.captures.first().map(|c| c.node);
        let pending = std::mem::take(&mut matched.matched.captures);
        for capture in pending {
            if !charge(control, capture.node.start_byte(), 1) {
                return None;
            }
            if !query.disabled_captures[capture.index as usize] {
                matched.matched.captures.push(capture);
            }
        }
        let receipt = prefixes.receipt(
            matched,
            matched.accepted && pattern.predicates.is_empty(),
            control,
            root_byte,
        )?;
        for (index, capture) in matched.matched.captures.iter().enumerate() {
            if !charge(control, capture.node.start_byte(), 1) {
                return None;
            }
            let included = receipt.includes(index, capture, control)?;
            if !included
                || !cursor.intersects(capture.node)
                || (matched.provisional
                    && !pattern.predicates.is_empty()
                    && Some(capture.node) != first)
            {
                continue;
            }
            let copies =
                count_capture_copies(cursor, pattern, matched, capture, first, control);
            for _ in 0..copies {
                if !charge(control, capture.node.start_byte(), 1) {
                    return None;
                }
                captures.push(CaptureRow {
                    serial,
                    index,
                    start: capture.node.start_byte(),
                    pattern: matched.matched.pattern_index,
                    pause: receipt.pause,
                });
            }
        }
    }
    Some(captures)
}

fn count_capture_copies(
    cursor: &QueryCursor,
    pattern: &Pattern,
    matched: &Completed<'_, '_>,
    capture: &QueryCapture<'_, '_>,
    first: Option<NodeRef<'_, '_>>,
    control: Option<&dyn Control>,
) -> usize {
    let step = &pattern.step;
    // Finite top-level repeats retain their list-budget scheduling.
    // Unlimited and predicate-dependent clones already carry snapshots.
    if pattern.predicates.is_empty()
        && cursor.budget().is_some()
        && repeated(step)
        && step
            .captures
            .iter()
            .take_while(|_| charge(control, capture.node.start_byte(), 1))
            .any(|index| *index == capture.index)
        && Some(capture.node) == first
    {
        matched
            .matched
            .captures
            .iter()
            .take_while(|c| charge(control, c.node.start_byte(), 1))
            .filter(|c| c.index == capture.index)
            .count()
    } else {
        1
    }
}

fn append_dead_captures<'t, 'l>(
    cursor: &QueryCursor,
    dead: Vec<exposure::Dead<'t, 'l>>,
    matches: &mut Vec<Completed<'t, 'l>>,
    emitted: &mut Vec<Vec<usize>>,
    captures: &mut Vec<CaptureRow>,
    control: Option<&dyn Control>,
) -> Option<()> {
    for state in dead {
        let serial = matches.len();
        let mut row = Vec::new();
        let mut kept = Vec::new();
        for (capture, time) in state.captures {
            if !charge(control, capture.node.start_byte(), 1) {
                return None;
            }
            if cursor.intersects(capture.node) {
                captures.push(CaptureRow {
                    serial,
                    index: kept.len(),
                    start: capture.node.start_byte(),
                    pattern: state.pattern,
                    pause: 0,
                });
                kept.push(capture);
                row.push(time);
            }
        }
        emitted.push(row);
        matches.push(Completed {
            matched: QueryMatch {
                id: u32::try_from(serial).unwrap_or(u32::MAX),
                pattern_index: state.pattern,
                captures: kept,
                root: state.root,
            },
            origin: 0,
            finish: usize::MAX,
            serial,
            provisional: false,
            accepted: true,
            held_from: None,
        });
    }
    Some(())
}

fn compute_continuing_provisionals(
    query: &Query,
    matches: &[Completed<'_, '_>],
    root_byte: u32,
    control: Option<&dyn Control>,
) -> Option<Vec<Option<u32>>> {
    let mut continuing = vec![None; matches.len()];
    let mut families: BTreeMap<_, Vec<usize>> = BTreeMap::new();
    for (serial, row) in matches.iter().enumerate() {
        if !charge(control, root_byte, 1) {
            return None;
        }
        let key = (row.origin, row.matched.pattern_index);
        families.entry(key).or_default().push(serial);
    }
    for members in families.values() {
        for &serial in members {
            let row = &matches[serial];
            if !row.provisional
                || !query.patterns[row.matched.pattern_index]
                    .predicates
                    .is_empty()
            {
                continue;
            }
            let prefix = &row.matched.captures;
            for &other in members {
                if !charge(control, root_byte, 1) {
                    return None;
                }
                let next = &matches[other];
                let list = &next.matched.captures;
                if row.finish < next.finish && !next.provisional && prefix.len() < list.len() {
                    if !charge(control, root_byte, prefix.len()) {
                        return None;
                    }
                    if prefix
                        .iter()
                        .zip(list)
                        .all(|(a, b)| a.index == b.index && a.node == b.node)
                    {
                        continuing[serial] = prefix.first().map(|c| c.node.start_byte());
                        break;
                    }
                }
            }
        }
    }
    Some(continuing)
}

fn sort_capture_rows(
    captures: &mut [CaptureRow],
    completed: &[Completed<'_, '_>],
    emitted: &[Vec<usize>],
    shared_pauses: bool,
    region: Region<'_, '_, '_>,
    control: Option<&dyn Control>,
) -> Option<()> {
    order(
        captures,
        |row| {
            let matched = &completed[row.serial];
            let time = emitted
                .get(row.serial)
                .and_then(|vals| vals.get(row.index))
                .copied()
                .unwrap_or(0);
            let immediate_root =
                region.execution_root && matched.origin == 0 && matched.finish == 0;
            // Lists exposed at the same pause merge in tree order: an
            // ancestor ending later precedes its same-byte descendant.
            let (pause, end) = if shared_pauses {
                (
                    row.pause,
                    matched.matched.captures[row.index].node.end_byte(),
                )
            } else {
                (0, 0)
            };
            (
                row.start,
                time,
                !immediate_root,
                row.pattern,
                if shared_pauses {
                    immediate_root
                } else {
                    time >= matched.finish
                },
                pause,
                std::cmp::Reverse(end),
                row.serial,
                row.index,
            )
        },
        control,
        region.root.start_byte(),
    )
    .then_some(())
}

fn build_capture_positions(
    captures: Vec<CaptureRow>,
    completed: &mut [Completed<'_, '_>],
    times: &[Vec<usize>],
    entries: &BTreeMap<u32, usize>,
    first_pressure: Option<usize>,
    control: Option<&dyn Control>,
) -> Option<(Vec<Position>, usize, Option<usize>)> {
    // Match IDs are spent on first exposure, even if its predicate rejects.
    // Capture-free matches and lists clipped entirely by the window never expose.
    let mut ids = vec![None; completed.len()];
    let mut ids_used = 0;
    let mut positions = Vec::with_capacity(captures.len());
    let mut frontier = 0;
    let mut crossed_pressure = false;
    let mut pressure_row = None;
    for row in captures {
        if !charge(control, row.start, 1) {
            return None;
        }
        let time = times
            .get(row.serial)
            .and_then(|vals| vals.get(row.index))
            .copied()
            .filter(|&time| time != exposure::DROPPED);
        frontier = frontier.max(time.unwrap_or(row.pause));
        let matched = &mut completed[row.serial];
        crossed_pressure = crossed_pressure
            || first_pressure.is_some_and(|at| {
                at <= frontier
                    || matched.held_from.is_some_and(|held| {
                        entries
                            .get(&matched.matched.captures[row.index].node.index())
                            .is_some_and(|&node| node >= held)
                    })
            });
        matched.matched.id = *ids[row.serial].get_or_insert_with(|| {
            let id = u32::try_from(ids_used).unwrap_or(u32::MAX);
            ids_used += 1;
            id
        });
        if !matched.accepted {
            continue;
        }
        // Early rows borrow a snapshot of the state at this delivery, not the
        // captures appended by a continuation that has not run yet.
        let mut width = matched.matched.captures.len();
        if frontier < matched.finish {
            for (i, capture) in matched
                .matched
                .captures
                .iter()
                .enumerate()
                .skip(row.index + 1)
            {
                if !charge(control, row.start, 1) {
                    return None;
                }
                if entries
                    .get(&capture.node.index())
                    .is_some_and(|at| 2 * at > frontier)
                {
                    width = i;
                    break;
                }
            }
        }
        if crossed_pressure && pressure_row.is_none() {
            pressure_row = Some(positions.len());
        }
        positions.push(Position {
            serial: row.serial,
            index: row.index,
            width,
        });
    }
    // A finite page can be prepared ahead of the caller, but its first
    // exhausted allocation is observable only when a pull reaches it.
    let pressure_remaining =
        first_pressure.map(|_| positions.len() - pressure_row.unwrap_or(positions.len()));
    Some((positions, ids_used, pressure_remaining))
}

type Capture = (u32, u32);

struct Prefix {
    width: usize,
    nodes: Option<Vec<Capture>>,
}

pub(super) struct Prefixes {
    shared: bool,
    first: BTreeMap<(usize, usize), Prefix>,
    paused: BTreeMap<(usize, usize, Capture), usize>,
}

pub(super) struct Receipt<'a> {
    prefix: Option<&'a Prefix>,
    pub(super) pause: usize,
}

impl Prefixes {
    pub(super) fn new(shared: bool) -> Self {
        Self {
            shared,
            first: BTreeMap::new(),
            paused: BTreeMap::new(),
        }
    }

    pub(super) fn receipt<'a>(
        &'a mut self,
        matched: &Completed<'_, '_>,
        replay: bool,
        control: Option<&dyn Control>,
        byte: u32,
    ) -> Option<Receipt<'a>> {
        let mut pause = matched.finish;
        let provisional = matched.provisional && replay && !matched.matched.captures.is_empty();
        if !provisional && (!self.shared || !replay) {
            return Some(Receipt {
                prefix: None,
                pause,
            });
        }
        let key = (matched.origin, matched.matched.pattern_index);
        if !charge(
            control,
            byte,
            self.first.len().checked_ilog2().unwrap_or(0) as usize + 1,
        ) {
            return None;
        }
        if provisional && !self.first.contains_key(&key) {
            let mut nodes = None;
            if self.shared {
                let mut identities = Vec::new();
                for capture in &matched.matched.captures {
                    if !charge(control, byte, 1) {
                        return None;
                    }
                    identities.push((capture.node.index(), capture.index));
                }
                nodes = Some(identities);
            }
            self.first.insert(
                key,
                Prefix {
                    width: matched.matched.captures.len(),
                    nodes,
                },
            );
        }
        let prefix = self.first.get(&key);
        if replay
            && self.shared
            && let Some(nodes) = prefix.and_then(|prefix| prefix.nodes.as_deref())
        {
            // A different consumed entry is a distinct fork, not another
            // copy of the first entry merely because its width is equal.
            let mut changed = None;
            for (old, capture) in nodes.iter().zip(&matched.matched.captures) {
                if !charge(control, byte, 1) {
                    return None;
                }
                let identity = (capture.node.index(), capture.index);
                if *old != identity {
                    changed = Some(identity);
                    break;
                }
            }
            if let Some(first) = changed {
                if !charge(
                    control,
                    byte,
                    self.paused.len().checked_ilog2().unwrap_or(0) as usize + 1,
                ) {
                    return None;
                }
                let key = (matched.origin, matched.matched.pattern_index, first);
                if provisional {
                    self.paused.entry(key).or_insert(matched.finish);
                } else if let Some(&retained) = self.paused.get(&key) {
                    // The common captured prefix was already waiting at
                    // this fork's pause; later units do not move it back.
                    pause = retained;
                }
            }
        }
        Some(Receipt {
            prefix: if provisional { prefix } else { None },
            pause,
        })
    }
}

impl Receipt<'_> {
    pub(super) fn includes(
        &self,
        index: usize,
        capture: &QueryCapture<'_, '_>,
        control: Option<&dyn Control>,
    ) -> Option<bool> {
        let Some(prefix) = self.prefix else {
            return Some(true);
        };
        let Some(nodes) = &prefix.nodes else {
            return Some(index < prefix.width);
        };
        for &identity in nodes {
            if !charge(control, capture.node.start_byte(), 1) {
                return None;
            }
            if identity == (capture.node.index(), capture.index) {
                return Some(true);
            }
        }
        Some(false)
    }
}
