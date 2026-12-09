use super::{aggregate_budget, replace_section};
use super::fixture::{Block, literal_langfile};
use tensor_engine::Language;
use tensor_engine::dump::dump2;
use tensor_engine::parse::parse;

fn assert_refuses_reason(bytes: &[u8], reason: &str, message: &str) {
    for result in [
        Language::from_bytes(bytes),
        Language::from_owned_bytes(bytes.to_vec()),
    ] {
        let Err(error) = result else {
            panic!("{message}");
        };
        assert_eq!(error.reason, reason);
    }
}

// Each of eight alias names and eight field names refers to the same 1 MiB
// pool span. The wire stays small; materialized names must pay for every copy.
fn pooled_name_langfile(last_field_length: usize) -> Vec<u8> {
    let mut vocab = Block::default();
    vocab.bytes(b"fixture");
    vocab.count(11);
    for (offset, length, flags, role) in [(0, 3, 0, 0), (3, 1, 2, 1), (4, 6, 3, 3)] {
        vocab.u32(offset);
        vocab.u32(length);
        vocab.u8(flags);
        vocab.u8(role);
        vocab.u16(0);
        vocab.u32(0);
    }
    for _ in 0..8 {
        vocab.u32(10);
        vocab.u32(1 << 20);
        vocab.u8(3);
        vocab.u8(5); // unused public alias; no executable grammar changes
        vocab.u16(0);
        vocab.u32(0);
    }
    vocab.count(9);
    vocab.u32(0);
    vocab.u32(0); // unused field zero
    for i in 0..8 {
        vocab.u32(10);
        vocab.u32(if i == 7 {
            u32::try_from(last_field_length).unwrap()
        } else {
            1 << 20
        });
    }
    let mut pool = b"endxsource".to_vec();
    pool.resize(pool.len() + (1 << 20), b'z');
    vocab.bytes(&pool);
    vocab.count(0); // no supertypes
    vocab.count(0); // subtype table, parallel to supertypes
    vocab.count(11);
    for id in 0..11 {
        vocab.u16(id);
    }
    vocab.count(11);
    vocab.0.extend([0, 1, 1]);
    vocab.0.extend([1; 8]);
    vocab.count(0); // absent prepared kind-name lookup map
    vocab.count(0);
    vocab.count(0);
    replace_section(&literal_langfile(), 0, vocab.finish())
}

#[test]
fn pooled_name_expansion_is_bounded_before_activation_and_retry_keeps_prior_owners() {
    // Durable runtime regression: local spans and both name categories fit, but
    // their sum exceeds the 16 MiB materialized-name policy by exactly one byte.
    // No compiler, static leak, allocation hook or fabricated parser is involved.
    let fixed_names = b"fixture".len() + b"endxsource".len();
    let prior = Language::from_owned_bytes(literal_langfile()).expect("prior owner");
    let retained = prior.clone();
    let old_tree = parse(&prior, b"x");
    let expected = dump2(&old_tree);
    let limit = pooled_name_langfile((1 << 20) - fixed_names);
    assert!(limit.len() < 2 * (1 << 20), "small pooled wire fixture");
    let switched = Language::from_bytes(&limit).expect("exactly 16 MiB names is permitted");
    drop(limit);
    assert_eq!(dump2(&parse(&switched, b"x")), expected);
    drop(switched);
    let over = pooled_name_langfile((1 << 20) - fixed_names + 1);
    assert_refuses_reason(
        &over,
        "aggregate vocabulary name budget exceeded",
        "pooled aliases and fields exceeded aggregate name budget",
    );
    assert!(
        std::ptr::eq(old_tree.language(), &raw const prior),
        "exact prior tree owner"
    );
    assert_eq!(
        dump2(&old_tree),
        expected,
        "failed activation cannot touch retained trees"
    );
    assert_eq!(
        dump2(&parse(&retained, b"x")),
        expected,
        "prior clone remains usable"
    );
    let retry = Language::from_owned_bytes(literal_langfile()).expect("clean retry");
    assert_eq!(dump2(&parse(&retry, b"x")), expected);
}

#[test]
#[ignore = "soak: exercises language-file refusal at the 256 MiB policy limit"]
fn aggregate_materialization_budget_refuses_summed_sections_before_activation() -> Result<(), String> {
    aggregate_budget::check_aggregate_budget(
        tensor_engine::langfile::MAX_LANGFILE_MATERIALIZATION_BYTES,
        Language::from_bytes,
        Language::from_owned_bytes,
    )
}
