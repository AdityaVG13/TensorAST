use super::fixture::{Block, assemble, literal_langfile, literal_parts, packed_literal_table};
use super::{LangFileError, Language, VERSION, dump2, parse};

fn aggregate_over_budget_langfile(chunk: usize) -> Vec<u8> {
    let (header, sections) = literal_parts(b'x', false, VERSION, chunk);
    assemble(&header.0, sections)
}

// A mode-less DFA with repeated packed row/accept ids stays wire-backed. Its
// arrays must nevertheless pay the same counted-byte budget as the outer file.
fn nested_scanner_budget_langfile(states: usize, primitive: u32) -> Vec<u8> {
    let mut lexer = Block::default();
    lexer.u32(1);
    lexer.u32(u32::MAX);
    lexer.u16(u16::MAX);
    lexer.u16(0);
    lexer.u16(0);
    lexer.u16(0);
    lexer.0.extend([0; 256]);
    lexer.count(0); // scanner DFAs have no lexical modes
    let zeros = |block: &mut Block| {
        block.u32(1);
        block.u32(0);
        block.count(states);
        block.0.resize(block.0.len() + states, 0);
        block.align();
    };
    zeros(&mut lexer);
    lexer.numbers(&[u32::MAX]); // one empty transition row
    lexer.numbers(&[]);
    lexer.numbers(&[]);
    zeros(&mut lexer);
    lexer.count(0); // every state rejects; no accept pool

    let (header, mut sections) = literal_parts(b'x', false, VERSION, 0);
    let mut table = packed_literal_table(false, 10);
    let last = table.0.len() - 8;
    table.0[last..].copy_from_slice(&1_u64.to_le_bytes());
    table.u8(0); // one configured external, disabled in the literal parser
    table.align();
    table.count(0); // end_cells
    table.count(4); // state_end_policy
    for _ in 0..4 {
        table.u16(0xFFFE);
    }
    table.align();
    table.count(1); // layout_fallback
    table.u64(0);
    let mut scanner = Block(std::mem::take(&mut sections[5]));
    scanner.0[2..4].copy_from_slice(&8_u16.to_le_bytes()); // configured scanners need a tab width
    let last = scanner.0.len() - 8;
    scanner.0[last..].copy_from_slice(&1_u64.to_le_bytes());
    scanner.u64(0); // external id
    scanner.u16(1); // existing token, not a synthetic grammar kind
    scanner.u8(0);
    scanner.u8(0);
    scanner.u32(0); // position/stack context
    scanner.u32(primitive);
    scanner.u32(0); // scanner DFA start
    scanner.bytes(&lexer.finish());
    for _ in 0..5 {
        scanner.count(0); // reject, allow, follow, adjacent, absent guards
    }
    scanner.u8(0); // no lookahead guard
    sections[2] = table.finish();
    sections[5] = scanner.finish();
    assemble(&header.0, sections)
}

fn assert_budget_refusal(
    result: Result<Language, LangFileError>,
    context: &str,
) -> Result<(), String> {
    match result {
        Err(error) => assert_eq!(
            error.reason,
            "aggregate language file materialization budget exceeded",
            "{context}"
        ),
        Ok(_) => return Err(context.into()),
    }
    Ok(())
}

pub(super) fn check_aggregate_budget(
    limit: usize,
    borrowed: impl Fn(&[u8]) -> Result<Language, LangFileError>,
    owned: impl Fn(Vec<u8>) -> Result<Language, LangFileError>,
) -> Result<(), String> {
    let prior = owned(literal_langfile()).map_err(|e| e.to_string())?;
    let expected = dump2(&parse(&prior, b"x"));

    // Each scanner blob fits on its own. The first case exceeds the combined
    // backing + decoded budget; the second must be refused before copying.
    let margin = limit / 32;
    let summed = aggregate_over_budget_langfile(limit / 4 + margin);
    assert!(summed.len() < limit, "must exercise cumulative decoding charges");
    assert!(4 * (limit / 4 + margin) > limit, "blobs plus backing exceed the policy");
    let context = "summed sections exceeded aggregate budget";
    assert_budget_refusal(borrowed(&summed), context)?;
    assert_budget_refusal(owned(summed), context)?;

    let oversized = aggregate_over_budget_langfile(limit / 2 + margin);
    assert!(oversized.len() > limit, "must exercise rejection before copying");
    assert_budget_refusal(borrowed(&oversized), context)?;
    assert_budget_refusal(owned(oversized), context)?;

    for primitive in [13, 14] {
        let small = nested_scanner_budget_langfile(1, primitive);
        let loaded = owned(small).map_err(|e| e.to_string())?;
        assert_eq!(dump2(&parse(&loaded, b"x")), expected);
        // File ~= 2 * states (rows + accepts); charged ~= 6 * states:
        // file, nested payload, and the two width-1 counted arrays.
        let over = nested_scanner_budget_langfile(limit / 5, primitive);
        assert!(over.len() < limit, "below the wire-size guard");
        let context = "nested scanner DFA escaped aggregate budget";
        assert_budget_refusal(borrowed(&over), context)?;
        assert_budget_refusal(owned(over), context)?;
    }
    assert_eq!(
        dump2(&parse(&prior, b"x")),
        expected,
        "failed load keeps the prior owner usable"
    );
    let retry = owned(literal_langfile()).map_err(|e| e.to_string())?;
    assert_eq!(dump2(&parse(&retry, b"x")), expected);
    Ok(())
}
