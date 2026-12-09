//! Crucible: traces are bounded by fuel and never exceed it.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use tensor_engine::crucible::interpret;

#[test]
fn crucible_never_exceeds_its_fuel() {
    let instructions = ["push 1", "add", "pop"];
    let trace = interpret(&instructions, 100);
    assert_eq!(trace.steps.len(), 3);
    assert_eq!(trace.fuel_used, 12);
    assert!(!trace.truncated);

    let bounded = interpret(&instructions, 10);
    assert_eq!(bounded.steps.len(), 2);
    assert_eq!(bounded.fuel_used, 9);
    assert!(bounded.truncated, "fuel ran out before every step ran");

    let empty = interpret(&instructions, 0);
    assert!(empty.steps.is_empty());
    assert!(empty.truncated);
    assert_eq!(empty.fuel_used, 0);
}
