use super::{LangFileError, Language, Query, QueryCursor, parse};

fn encode(language: &Language, kind: &str, states: u32, programs: usize) -> Vec<u8> {
    fn count(bytes: &mut Vec<u8>, n: usize) {
        bytes.resize(bytes.len().next_multiple_of(8), 0);
        bytes.extend_from_slice(&(n as u64).to_le_bytes());
    }
    let mut bytes = b"TAQUERY\0".to_vec();
    bytes.extend_from_slice(&1_u32.to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    bytes.extend_from_slice(&language.grammar_digest);
    let source = format!("(({kind}) @s{})", r#" (#match? @s "")"#.repeat(programs));
    for payload in [source.as_bytes(), &[0], &[0]] {
        count(&mut bytes, payload.len());
        bytes.extend_from_slice(payload);
        bytes.resize(bytes.len().next_multiple_of(8), 0);
    }
    count(&mut bytes, programs);
    for _ in 0..programs {
        count(&mut bytes, 0); // empty regex source
        count(&mut bytes, 1); // one branch, no boundary assertions
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(&256_u32.to_le_bytes());
        bytes.extend_from_slice(&states.to_le_bytes());
        bytes.extend_from_slice(&[0; 256]);
        let cells = states as usize * 256;
        count(&mut bytes, cells);
        bytes.resize(bytes.len() + cells * 4, 0); // every transition targets state zero
        count(&mut bytes, states as usize);
        let accepts = bytes.len();
        bytes.resize(accepts + states as usize, 0);
        bytes[accepts] = 1; // the empty regex accepts at its entry
        bytes.resize(bytes.len().next_multiple_of(8), 0);
    }
    bytes
}

pub(super) fn check_aggregate_budget(
    language: &Language,
    kind: &str,
    source: &[u8],
    limit: usize,
    decode: impl Fn(&Language, &[u8]) -> Result<Query, LangFileError>,
) -> Result<(), String> {
    let small = encode(language, kind, 1, 1);
    let retained = decode(language, &small).map_err(|e| e.to_string())?;
    let tree = parse(language, source);
    let match_count = |query: &Query| QueryCursor::new().matches(query, tree.root(), source).len();
    assert_eq!(match_count(&retained), 1);

    // Every regex is within its own limit. One image fits if the derived
    // separator flags aren't charged; the other exceeds the budget even without them.
    let programs = 3;
    for (states, needs_flags) in [(limit / 6500, true), (limit / 5400, false)] {
        let cells = states * 256;
        assert!(cells <= 16_777_216, "each program is locally valid");
        let states_u32 = u32::try_from(states).map_err(|e| e.to_string())?;
        let excessive = encode(language, kind, states_u32, programs);
        assert!(excessive.len() < limit, "below the wire-size guard");
        let wire = excessive.len() + programs * (cells * 4 + states + 8);
        if needs_flags {
            assert!(wire < limit, "file and arrays alone fit");
            assert!(wire + programs * cells > limit, "flags tip the aggregate");
        } else {
            assert!(wire > limit, "file and arrays alone exceed");
        }
        match decode(language, &excessive) {
            Err(failure) => assert_eq!(
                failure.reason,
                "aggregate language file materialization budget exceeded"
            ),
            Ok(_) => return Err("locally valid query tables must refuse in aggregate".into()),
        }
        assert_eq!(
            match_count(&retained),
            1,
            "failed activation must preserve the prior query and tree"
        );
    }
    let retry = decode(language, &small).map_err(|e| e.to_string())?;
    assert_eq!(
        match_count(&retry),
        1,
        "a fresh load must not inherit exhausted private decode permission"
    );
    Ok(())
}
