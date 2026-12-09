//! Canonical receipt and identity-receipt behavior.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use tensor_identity::{Channel, Event, Grade, Index, Rename};
use tensor_receipt::{
    Calibration, ConstantsLedger, IdentityReceipt, Mediation, Receipt, VerifyError, Verifier,
};
use tensor_syntax::Language;
use tensor_digest::sha256;

fn sample_receipt() -> Receipt {
    Receipt::new(
        sha256(b"frontier"),
        vec![sha256(b"rules")],
        Grade::E3,
        Channel::Derived,
        sha256(b"result"),
        "dynamic calls not covered",
    )
}

#[test]
fn canonical_receipts_round_trip_and_verify() {
    let receipt = sample_receipt();
    let decoded = Receipt::decode(&receipt.encode()).expect("decode");
    assert_eq!(decoded, receipt);
    let verifier = Verifier::new(sha256(b"frontier"), Grade::E3, true);
    assert_eq!(verifier.verify(&decoded), Ok(()));
}

#[test]
fn frontier_grade_residue_and_integrity_fail_closed() {
    let receipt = sample_receipt();
    let verifier = Verifier::new(sha256(b"other"), Grade::E3, true);
    assert_eq!(
        verifier.verify(&receipt),
        Err(VerifyError::FrontierMismatch)
    );
    let verifier = Verifier::new(sha256(b"frontier"), Grade::E4, true);
    assert_eq!(verifier.verify(&receipt), Err(VerifyError::GradeTooLow));
    let empty = Receipt::new(
        sha256(b"frontier"),
        Vec::new(),
        Grade::E2,
        Channel::Derived,
        sha256(b"result"),
        "",
    );
    assert_eq!(
        Verifier::new(sha256(b"frontier"), Grade::E2, true).verify(&empty),
        Err(VerifyError::MissingResidue)
    );
    let whitespace = Receipt::new(
        sha256(b"frontier"),
        Vec::new(),
        Grade::E2,
        Channel::Derived,
        sha256(b"result"),
        "   \t\n",
    );
    assert_eq!(
        Verifier::new(sha256(b"frontier"), Grade::E2, true).verify(&whitespace),
        Err(VerifyError::MissingResidue)
    );
    assert_eq!(
        Verifier::new(sha256(b"frontier"), Grade::E2, false).verify(&empty),
        Ok(())
    );
    assert!(Receipt::decode(&[]).is_err());
    assert!(Receipt::decode(b"BAD!1234").is_err());
    let mut bytes = receipt.encode();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    assert!(Receipt::decode(&bytes).is_err());
}

#[test]
#[allow(clippy::too_many_lines)]
fn identity_receipts_name_each_mediation_and_verify() {
    let rust = Language::named("rust").expect("roster");
    let source = "fn helper() -> u8 { 1 }\nfn main() -> u8 { helper() }\n";
    let tree = rust.parse(source);
    let index = Index::build("main.rs", &tree, source.as_bytes()).expect("index");
    let receipt = IdentityReceipt::of(&index);
    assert_eq!(receipt.file(), "main.rs");
    assert_eq!(receipt.epoch(), 0);
    assert_eq!(receipt.orbits().len(), 2);
    assert!(receipt.orbits().iter().all(|entry| entry.event() == Event::Birth));
    assert!(receipt
        .orbits()
        .iter()
        .all(|entry| entry.grade() == Grade::E2 && entry.channel() == Channel::Derived));
    assert_eq!(
        IdentityReceipt::decode(&receipt.encode()).expect("decode"),
        receipt
    );
    assert_eq!(receipt.verify(&index), Ok(()));

    let helper = index
        .orbits()
        .iter()
        .find(|orbit| orbit.name() == "helper")
        .expect("helper")
        .id();
    let renamed = "fn renamed() -> u8 { 1 }\nfn main() -> u8 { renamed() }\n";
    let tree = rust.parse(renamed);
    let probe = Index::build("main.rs", &tree, renamed.as_bytes()).expect("probe");
    let to = probe
        .orbits()
        .iter()
        .find(|orbit| orbit.name() == "renamed")
        .expect("renamed")
        .span();
    let next = Index::continue_with_edits(
        &index,
        "main.rs",
        &tree,
        renamed.as_bytes(),
        &[Rename { from: helper, to }],
        &[],
        &[],
    )
    .expect("continue");
    let receipt = IdentityReceipt::of(&next);
    let mediation = receipt
        .orbits()
        .iter()
        .find(|entry| entry.id() == helper)
        .expect("helper mediation");
    assert_eq!(mediation.event(), Event::Rename);
    assert_eq!(receipt.verify(&next), Ok(()));
    assert_eq!(receipt.verify(&index), Err(VerifyError::Identity("epoch")));

    let with_orbits = |orbits| {
        IdentityReceipt::new(
            receipt.file(),
            receipt.epoch(),
            receipt.source(),
            receipt.language(),
            orbits,
            receipt.retired().to_vec(),
            receipt.ambiguities(),
        )
    };
    let short = with_orbits(receipt.orbits()[..1].to_vec());
    assert_eq!(
        short.verify(&next),
        Err(VerifyError::Identity("orbit count"))
    );
    let mut orbits = receipt.orbits().to_vec();
    let slot = orbits
        .iter()
        .position(|entry| entry.id() == helper)
        .expect("slot");
    orbits[slot] = Mediation::new(helper, Event::Rename, Grade::E1, Channel::Derived);
    let tampered = with_orbits(orbits.clone());
    assert_eq!(
        tampered.verify(&next),
        Err(VerifyError::Identity("evidence"))
    );
    orbits[slot] = Mediation::new(helper, Event::Move, Grade::E2, Channel::Derived);
    let moved = with_orbits(orbits);
    assert_eq!(moved.verify(&next), Err(VerifyError::Identity("event")));

    let removed = "fn main() -> u8 { 1 }\n";
    let tree = rust.parse(removed);
    let gone = Index::continue_from(&next, "main.rs", &tree, removed.as_bytes()).expect("retire");
    let receipt = IdentityReceipt::of(&gone);
    assert_eq!(receipt.retired(), &[helper]);
    assert_eq!(receipt.verify(&gone), Ok(()));
    let mut bytes = receipt.encode();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    assert!(IdentityReceipt::decode(&bytes).is_err());
}

#[test]
fn calibration_curve_measures_overconfidence_per_grade() {
    let mut calibration = Calibration::new();
    assert!(calibration.is_empty());
    assert_eq!(calibration.confidence(Grade::E2), None);
    for confirmed in [true, true, true, false] {
        calibration.record(Grade::E2, confirmed);
    }
    calibration.record(Grade::E3, true);
    assert_eq!(calibration.confidence(Grade::E2), Some(0.75));
    assert_eq!(
        calibration.overconfidence(Grade::E2, 0.95),
        Some(0.95 - 0.75)
    );
    assert_eq!(calibration.confidence(Grade::E3), Some(1.0));
    assert_eq!(calibration.grade(Grade::E2).expect("E2").probes(), 4);
    let curve = calibration.curve();
    assert_eq!(curve.len(), 2);
    assert_eq!(curve[0].0, Grade::E2);
    assert_eq!(curve[1].0, Grade::E3);
}

#[test]
fn constants_ledger_prices_amendments_and_refuses_duplicates() {
    let mut ledger = ConstantsLedger::new();
    assert!(ledger.declare("max_nodes", "64", 10));
    assert!(!ledger.declare("max_nodes", "128", 10), "duplicate refused");
    assert!(ledger.amend("missing", "1", 1).is_none());
    assert!(
        ledger.amend("max_nodes", "64", 99).is_none(),
        "no-op is not an amendment"
    );
    let amendment = ledger.amend("max_nodes", "128", 25).expect("amendment");
    assert_eq!(amendment.from, 1);
    assert_eq!(amendment.to, 2);
    assert_eq!(amendment.price, 25);
    let constant = ledger.constant("max_nodes").expect("constant");
    assert_eq!(constant.version, 2);
    assert_eq!(constant.price, 25);
    assert_eq!(ledger.amendments().len(), 1);
}
