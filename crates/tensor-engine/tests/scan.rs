//! Oracle commands: ta-oracle-{new,old} LANG --dump2 < INPUT.
//! Real-language inputs and dumps were observed on the pinned grammars, not
//! generated from this engine. Independent scanner contracts are labelled.
#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

#[path = "support/scan_cases/regions.rs"]
mod regions;
#[path = "support/scan_cases/layout.rs"]
mod layout;
#[path = "support/scan_cases/boundaries.rs"]
mod boundaries;
#[path = "support/scan_cases/transactions.rs"]
mod transactions;

#[test]
fn scanner_stacks_nest_as_deep_as_the_reference_state_allows() {
    // ta-oracle-new hcl. Forty nested quoted interpolations need 81 frames on
    // one scanner stack. The reference keeps scanner state in a 1024-byte
    // buffer, so a smaller fixed frame bound refused input it accepts.
    let source = format!("x = {}\"a\"{}\n", "\"${".repeat(40), "}\"".repeat(40));
    let pair = crate::support::scan::language_pair("hcl");
    crate::support::scan::assert_pair_dump_digests(
        &[&pair.0, &pair.1],
        &[(
            &source,
            "adee57f21c7d5688bf97a2c8849848a1cca6d5bbe98d88713b80e5f2e0f6c9b7",
        )],
        "hcl",
    );
}
