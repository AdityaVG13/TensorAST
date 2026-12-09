//! Equal-width state ordering for pre-schema grammar descriptions.
//!
//! The older 64-bit block quicksort's tie permutation is caller-visible.
//! The pivot sampling, partition movement and shuffle follow the Rust 1.63
//! standard library's pdqsort (MIT/Apache-2.0). This implementation operates
//! on state indices and charges the surrounding compiler's work budget.
//! <https://github.com/rust-lang/rust/blob/1.63.0/library/core/src/slice/sort.rs>

use crate::compile::{CompileError, control::Budget};

const INSERTION_LIMIT: usize = 20;
const BLOCK_SIZE: usize = 128;

pub(super) fn sort(
    order: &mut [usize],
    before: impl Fn(usize, usize) -> bool,
    budget: &Budget,
) -> Result<(), CompileError> {
    let limit = order.len().checked_ilog2().map_or(0, |n| n + 1);
    sort_range(order, None, limit, &before, budget)
}

fn sort_range(
    mut order: &mut [usize],
    mut preceding: Option<usize>,
    mut limit: u32,
    before: &impl Fn(usize, usize) -> bool,
    budget: &Budget,
) -> Result<(), CompileError> {
    let mut balanced = true;
    let mut partitioned = true;
    loop {
        let len = order.len();
        if len <= INSERTION_LIMIT {
            budget.work("assemble", len * len.saturating_sub(1) / 2)?;
            for end in 2..=len {
                insert_tail(&mut order[..end], before);
            }
            return Ok(());
        }
        if limit == 0 {
            budget.work("assemble", 2 * len * (1 + len.ilog2() as usize))?;
            heap_sort(order, before);
            return Ok(());
        }
        budget.work("assemble", 16 + 3 * len)?;
        if !balanced {
            scatter(order);
            limit -= 1;
        }
        let (pivot, monotone_sample) = pivot_index(order, before);
        if balanced && partitioned && monotone_sample {
            budget.work("assemble", if len < 50 { len } else { 11 * len })?;
            if repair_nearly_sorted(order, before) {
                return Ok(());
            }
        }
        if preceding.is_some_and(|id| !before(id, order[pivot])) {
            order = after_equal_prefix(order, pivot, before);
            continue;
        }

        let (mid, aligned) = partition(order, pivot, before);
        balanced = mid.min(len - mid) >= len / 8;
        partitioned = aligned;
        let (left, pivot_and_right) = order.split_at_mut(mid);
        let (pivot, right) = pivot_and_right.split_at_mut(1);
        if left.len() < right.len() {
            sort_range(left, preceding, limit, before, budget)?;
            order = right;
            preceding = Some(pivot[0]);
        } else {
            sort_range(right, Some(pivot[0]), limit, before, budget)?;
            order = left;
        }
    }
}

fn insert_tail(order: &mut [usize], before: &impl Fn(usize, usize) -> bool) {
    let last = order.len() - 1;
    let id = order[last];
    let mut hole = last;
    while hole != 0 && before(id, order[hole - 1]) {
        order[hole] = order[hole - 1];
        hole -= 1;
    }
    order[hole] = id;
}

fn repair_nearly_sorted(order: &mut [usize], before: &impl Fn(usize, usize) -> bool) -> bool {
    let mut at = 1;
    for _ in 0..5 {
        while at < order.len() && !before(order[at], order[at - 1]) {
            at += 1;
        }
        if at == order.len() {
            return true;
        }
        if order.len() < 50 {
            return false;
        }
        order.swap(at - 1, at);
        insert_tail(&mut order[..at], before);
        let id = order[at];
        let mut hole = at;
        while hole + 1 < order.len() && before(order[hole + 1], id) {
            order[hole] = order[hole + 1];
            hole += 1;
        }
        order[hole] = id;
    }
    false
}

#[allow(clippy::cast_possible_truncation)]
fn scatter(order: &mut [usize]) {
    let len = order.len();
    let mut seed = len as u32;
    let mask = len.next_power_of_two() - 1;
    let center = len / 4 * 2;
    for from in center - 1..=center + 1 {
        // Each old 64-bit sample advanced the 32-bit generator twice.
        for _ in 0..2 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
        }
        let target = seed as usize & mask;
        order.swap(from, if target < len { target } else { target - len });
    }
}

fn pivot_index(order: &mut [usize], before: &impl Fn(usize, usize) -> bool) -> (usize, bool) {
    let quarter = order.len() / 4;
    let mut swaps = 0;
    let mut median = |mut sample: [usize; 3]| {
        for (a, b) in [(0, 1), (1, 2), (0, 1)] {
            if before(order[sample[b]], order[sample[a]]) {
                sample.swap(a, b);
                swaps += 1;
            }
        }
        sample[1]
    };
    let mut sample = [quarter, 2 * quarter, 3 * quarter];
    if order.len() >= 50 {
        for middle in &mut sample {
            *middle = median([*middle - 1, *middle, *middle + 1]);
        }
    }
    let pivot = median(sample);
    if swaps == 12 {
        order.reverse();
        (order.len() - 1 - pivot, true)
    } else {
        (pivot, swaps == 0)
    }
}

fn after_equal_prefix<'a>(
    order: &'a mut [usize],
    pivot: usize,
    before: &impl Fn(usize, usize) -> bool,
) -> &'a mut [usize] {
    order.swap(0, pivot);
    let id = order[0];
    let (mut left, mut right) = (1, order.len());
    loop {
        while left < right && !before(id, order[left]) {
            left += 1;
        }
        while left < right && before(id, order[right - 1]) {
            right -= 1;
        }
        if left == right {
            return &mut order[left..];
        }
        right -= 1;
        order.swap(left, right);
        left += 1;
    }
}

fn partition(
    order: &mut [usize],
    pivot: usize,
    before: &impl Fn(usize, usize) -> bool,
) -> (usize, bool) {
    order.swap(0, pivot);
    let id = order[0];
    let rest = &mut order[1..];
    let (mut left, mut right) = (0, rest.len());
    while left < right && before(rest[left], id) {
        left += 1;
    }
    while left < right && !before(rest[right - 1], id) {
        right -= 1;
    }
    let aligned = left == right;
    let mid = left + exchange_blocks(&mut rest[left..right], id, before);
    order.swap(0, mid);
    (mid, aligned)
}

struct Block {
    positions: [usize; BLOCK_SIZE],
    start: usize,
    end: usize,
    width: usize,
}

impl Block {
    fn new() -> Self {
        Self {
            positions: [0; BLOCK_SIZE],
            start: 0,
            end: 0,
            width: BLOCK_SIZE,
        }
    }

    fn empty(&self) -> bool {
        self.start == self.end
    }

    fn scan(&mut self, positions: impl Iterator<Item = usize>) {
        self.start = 0;
        self.end = 0;
        for position in positions {
            self.positions[self.end] = position;
            self.end += 1;
        }
    }
}

fn exchange_blocks(
    order: &mut [usize],
    pivot: usize,
    before: &impl Fn(usize, usize) -> bool,
) -> usize {
    let (mut left, mut right) = (0, order.len());
    let (mut low, mut high) = (Block::new(), Block::new());
    loop {
        let width = right - left;
        let final_blocks = width <= 2 * BLOCK_SIZE;
        if final_blocks {
            match (low.empty(), high.empty()) {
                (true, true) => {
                    low.width = width / 2;
                    high.width = width - low.width;
                }
                (true, false) => low.width = width - high.width,
                (false, true) => high.width = width - low.width,
                (false, false) => unreachable!("a block exchange drains at least one side"),
            }
        }
        if low.empty() {
            low.scan((left..left + low.width).filter(|&i| !before(order[i], pivot)));
        }
        if high.empty() {
            high.scan(
                (right - high.width..right)
                    .rev()
                    .filter(|&i| before(order[i], pivot)),
            );
        }
        let pairs = (low.end - low.start).min(high.end - high.start);
        if pairs != 0 {
            // Move one cycle. Pairwise swaps induce a different tie order.
            let first = order[low.positions[low.start]];
            for pair in 0..pairs {
                let a = low.positions[low.start + pair];
                let b = high.positions[high.start + pair];
                order[a] = order[b];
                order[b] = if pair + 1 == pairs {
                    first
                } else {
                    order[low.positions[low.start + pair + 1]]
                };
            }
            low.start += pairs;
            high.start += pairs;
        }
        if low.empty() {
            left += low.width;
        }
        if high.empty() {
            right -= high.width;
        }
        if final_blocks {
            break;
        }
    }
    if !low.empty() {
        for &position in low.positions[low.start..low.end].iter().rev() {
            right -= 1;
            order.swap(position, right);
        }
        return right;
    }
    for &position in high.positions[high.start..high.end].iter().rev() {
        order.swap(left, position);
        left += 1;
    }
    left
}

fn heap_sort(order: &mut [usize], before: &impl Fn(usize, usize) -> bool) {
    let sift = |heap: &mut [usize], mut root: usize| {
        while 2 * root + 1 < heap.len() {
            let mut child = 2 * root + 1;
            if child + 1 < heap.len() && before(heap[child], heap[child + 1]) {
                child += 1;
            }
            if !before(heap[root], heap[child]) {
                break;
            }
            heap.swap(root, child);
            root = child;
        }
    };
    for root in (0..order.len() / 2).rev() {
        sift(order, root);
    }
    for end in (1..order.len()).rev() {
        order.swap(0, end);
        sift(&mut order[..end], 0);
    }
}
