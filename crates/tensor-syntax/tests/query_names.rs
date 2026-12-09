//! Query-name views retain their backing buffers across ownership changes.
#![deny(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::assert_is_empty)]

#[path = "../src/capture_names.rs"]
mod capture_names;

use capture_names::CaptureNames;

const fn view(names: &CaptureNames) -> &[&str] {
    names.get()
}

#[test]
fn names_survive_owner_moves_clones_and_thread_handoff() {
    let expected = ["value", "name.with.dots", "λ", ""];
    let names = CaptureNames::new(expected.iter().map(|s| Box::<str>::from(*s)).collect());
    assert_eq!(view(&names), expected);
    let retained = names.clone();
    drop(names);
    assert_eq!(view(&retained), expected);
    let retained = std::thread::spawn(move || {
        let copy = retained.clone();
        drop(retained);
        assert_eq!(view(&copy), ["value", "name.with.dots", "λ", ""]);
        copy
    })
    .join()
    .unwrap();
    assert_eq!(view(&retained), expected);
    let empty = CaptureNames::new(Vec::new());
    assert!(view(&empty).is_empty());
}
