//! Ordered bounded parallel lanes for per-language test work. Results come
//! back strictly in input order so reports and failure lists match serial runs.
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

#[derive(Default)]
pub struct Lane {
    pub report: String,
    pub failures: Vec<String>,
}

pub fn run<T: Sync>(
    items: &[T],
    label: impl Fn(&T) -> String + Sync,
    work: impl Fn(&T) -> Lane + Sync,
) -> (String, Vec<String>) {
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(items.len().max(1));
    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<Lane>>> = items.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(index) else {
                    break;
                };
                let outcome = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    work(item)
                })) {
                    Ok(lane) => lane,
                    Err(_) => Lane {
                        report: String::new(),
                        failures: vec![format!("{}: lane panicked", label(item))],
                    },
                };
                *slots[index].lock().unwrap() = Some(outcome);
            });
        }
    });
    let (mut report, mut failures) = (String::new(), Vec::new());
    for (item, slot) in items.iter().zip(slots) {
        if let Some(lane) = slot.into_inner().unwrap() {
            report.push_str(&lane.report);
            failures.extend(lane.failures);
        } else {
            failures.push(format!("{}: lane never ran", label(item)));
        }
    }
    (report, failures)
}
