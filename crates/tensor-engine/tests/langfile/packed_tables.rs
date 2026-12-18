use super::replace_section;
use super::fixture::{Block, literal_langfile, literal_langfile_version, literal_langfile_with, packed_literal_lexer, packed_literal_table};
use super::wire::{accepts_lexer_poison, array, load_all, numbers, patch, rejects_poison, section, u64_at};
use tensor_engine::Language;
use tensor_engine::dump::dump2;
use tensor_engine::parse::parse;

// Independent v4 parse section: start, states (action row, goto row, lex,
// external), action rows, goto rows (first value, default, key mask,
// exception mask), masks, mask words, action values, goto values (a row's
// exception for key k is value `first + rank of k in its exception mask`),
// set offsets (empty = one action per set), actions, external-valid rows.
// The unreachable fourth state exists solely to exercise nonempty exception
// lists as well as defaulted, shared and empty rows.
#[test]
fn corrupt_counts_references_flags_and_truncation_are_errors_not_panics() {
    let langfile = literal_langfile();
    for n in 0..langfile.len() {
        assert!(Language::from_bytes(&langfile[..n]).is_err(), "prefix {n}");
    }
    let mut poisons = vec![
        (8, 99_u32),
        (section(&langfile, 0), u32::MAX),
        (section(&langfile, 1), u32::MAX),
        (section(&langfile, 2) + 8, u32::MAX),
        (section(&langfile, 3), 0),
        (section(&langfile, 4), u32::MAX),
        (section(&langfile, 5), 2),
    ];
    // Child field 1 does not exist, although its record itself is in bounds.
    poisons.push((section(&langfile, 1) + 32, 0x0001_ffff));
    for (offset, value) in poisons {
        let mut bad = langfile.clone();
        bad[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        assert!(Language::from_bytes(&bad).is_err(), "poison at {offset}");
    }
    // Valid semantic changes may load (there is deliberately no checksum), but
    // every one-bit corruption must remain safe through a full public parse.
    for offset in 0..langfile.len() {
        let mut bad = langfile.clone();
        bad[offset] ^= 0x80;
        if let Ok(language) = Language::from_bytes(&bad) {
            let _ = dump2(&parse(&language, b"x"));
        }
    }
}

/// Absolute offsets of the v4 parse-section arrays, located independently.
struct TableAt {
    states: usize,
    action_rows: usize,
    goto_rows: usize,
    masks: usize,
    words: usize,
    action_width: usize,
    action_values: (usize, usize),
    goto_values: (usize, usize),
    offsets: usize,
    actions: usize,
}

/// One width-tagged value array: (values start, values width).
fn lane_values(bytes: &[u8], pos: &mut usize) -> (usize, usize) {
    let (start, _, width) = numbers(bytes, pos);
    (start, width)
}

fn table_at(bytes: &[u8]) -> TableAt {
    let mut pos = section(bytes, 2) + 8;
    let (states, _) = array(bytes, &mut pos, 12);
    let (action_rows, _) = array(bytes, &mut pos, 16);
    let (goto_rows, _) = array(bytes, &mut pos, 16);
    let (masks, _) = array(bytes, &mut pos, 8);
    let (words, _) = array(bytes, &mut pos, 8);
    let action_width = pos;
    let action_values = lane_values(bytes, &mut pos);
    let goto_values = lane_values(bytes, &mut pos);
    let (offsets, _) = array(bytes, &mut pos, 4);
    let (actions, _) = array(bytes, &mut pos, 8);
    TableAt {
        states,
        action_rows,
        goto_rows,
        masks,
        words,
        action_width,
        action_values,
        goto_values,
        offsets,
        actions,
    }
}

/// A poison in data proven on first use (v4 parse rows, values, action
/// records) may load, but no lookup may ever serve it: every action and goto
/// the fixture's 4 states x 3 symbols return stays in range, and a full parse
/// does not panic, through every load path.
fn never_served(bytes: &[u8], offset: usize, value: u64, width: usize) {
    let bad = patch(bytes, offset, value, width);
    for result in load_all(&bad) {
        let Ok(language) = result else { continue };
        for state in 0..4 {
            let actions: Vec<_> = language.table.action_cells(state).collect();
            let gotos: Vec<_> = language.table.goto_cells(state).collect();
            for symbol in 0..3 {
                let listed = actions
                    .iter()
                    .find(|(s, _)| *s == symbol)
                    .map_or(&[][..], |a| a.1);
                assert_eq!(listed, language.table.actions(state, symbol));
                let target = gotos.iter().find(|(s, _)| *s == symbol).map(|a| a.1);
                assert_eq!(target, language.table.goto(state, symbol));
                for action in language.table.actions(state, symbol) {
                    assert!(
                        matches!(
                            action,
                            tensor_engine::table::Action::Shift { state: 0..4, .. }
                                | tensor_engine::table::Action::Reduce {
                                    production: 0,
                                    child_count: 1
                                }
                                | tensor_engine::table::Action::Accept
                        ),
                        "poison at {offset} served {action:?}"
                    );
                }
                assert!(
                    language.table.goto(state, symbol).is_none_or(|g| g < 4),
                    "poison at {offset} served a goto"
                );
            }
        }
        let _ = dump2(&parse(&language, b"x"));
    }
}

#[test]
fn packed_v4_refuses_structure_at_load_and_never_serves_unproven_cells() {
    // Mutants: unchecked row/mask/default/exception references, one lane
    // bounded by the other lane's count, an exception span past the value
    // array, an unchecked set table, zero-as-target underflow, serving a row
    // or action record before (or without) proving it.
    let langfile = literal_langfile();
    let embedded: &'static [u8] = Box::leak(langfile.clone().into_boxed_slice());
    for end in 0..langfile.len() {
        assert!(
            Language::from_static_bytes(&embedded[..end]).is_err(),
            "static prefix {end}"
        );
    }
    assert_parse_poison(&langfile, &table_at(&langfile));
    assert_action_offsets(&langfile);
    assert_lexer_poison(&langfile);
}

#[test]
fn packed_exceptions_must_belong_to_the_row() {
    let bytes = literal_langfile();
    let bad = patch(&bytes, table_at(&bytes).goto_rows + 44, 0, 4);
    let language = Language::from_bytes(&bad).expect("lazy row proof");
    assert_eq!(language.table.goto(3, 2), None);
    assert_eq!(language.table.goto_cells(3).next(), None);
}

fn assert_parse_poison(langfile: &[u8], base_table: &TableAt) {
    let table = section(langfile, 2);
    let (action_values, action_width) = base_table.action_values;
    let (goto_values, goto_width) = base_table.goto_values;
    // Structure: refused by every load path before any language exists.
    for (offset, value, width) in [
        (64, u64::MAX, 8),
        (72, u64::MAX, 8),
        (table, u64::from(u32::MAX), 4),
        (table + 4, 1, 4),
        (base_table.states - 8, u64::MAX, 8),
        (base_table.masks, u64::from(u32::MAX), 4),
        (base_table.masks + 4, u64::from(u32::MAX), 4),
        (base_table.words, 1 << 63, 8),
        (base_table.action_width, 5, 4), // packed integer width
    ] {
        rejects_poison(langfile, offset, value, width);
    }
    // Cells: proven on first use, never served when invalid. State records
    // (row ids, modes) are bounded on read: load does no per-state work.
    for (offset, value, width) in [
        (base_table.states, 4, 4),     // action row 4 of 4
        (base_table.states + 4, 3, 4), // goto row 3 of 3
        (base_table.states + 8, u64::from(u32::MAX), 4),
        (base_table.action_rows + 4, 3, 4),  // action set 3 of 3
        (base_table.action_rows + 8, 5, 4),  // mask 5 of 5
        (base_table.action_rows + 12, 5, 4), // exception mask 5 of 5
        (base_table.action_rows + 48, 1, 4), // exception span past the one value
        (base_table.action_rows + 60, 4, 4), // two exceptions, one value
        (base_table.goto_rows + 4, 4, 4),    // goto default 4 of 4 states
        (base_table.goto_rows + 8, 5, 4),
        (action_values, 3, action_width), // set 3 of 3
        (goto_values, 4, goto_width),     // state 4 of 4
        (base_table.actions, 99, 1),
        (base_table.actions + 1, 1, 1),
        (base_table.actions + 4, 4, 4),
        (base_table.actions + 12, 1, 4),
        (base_table.actions + 10, 2, 2),
        (base_table.actions + 20, 1, 4),
    ] {
        never_served(langfile, offset, value, width);
    }
    // The goto lane is bounded by the state count (4), not the set count (3).
    let mut goto3 = langfile.to_vec();
    goto3[base_table.goto_rows + 4..base_table.goto_rows + 8].copy_from_slice(&3_u32.to_le_bytes());
    let language = Language::from_owned_bytes(goto3).expect("goto default 3 of 4 states");
    assert_eq!(language.table.goto(0, 2), Some(3));
}

fn assert_action_offsets(langfile: &[u8]) {
    let base_table = table_at(langfile);
    // The optional set table must start at zero, ascend strictly and end at
    // the action count.
    assert_eq!(u64_at(langfile, base_table.offsets - 8), 0, "implicit sets");
    let explicit = literal_langfile_with(b'x', true);
    let explicit_table = table_at(&explicit);
    assert_eq!(
        u64_at(&explicit, explicit_table.offsets - 8),
        4,
        "explicit offsets"
    );
    for (offset, value) in [
        (explicit_table.offsets, 1),
        (explicit_table.offsets + 4, 0),
        (explicit_table.offsets + 8, 3),
        (explicit_table.offsets + 12, 2),
        (explicit_table.offsets + 12, 4),
    ] {
        rejects_poison(&explicit, offset, value, 4);
    }
}

fn assert_lexer_poison(langfile: &[u8]) {
    let lexer = section(langfile, 3);
    let mut pos = lexer + 272;
    let (modes, _) = array(langfile, &mut pos, 24);
    let (row_ids, _, rw) = numbers(langfile, &mut pos);
    // Lexer DFA arrays follow the parse-table cell rule: no load pass at all
    // (a whole-array maximum cost scala ~0.25 ms per load). A lookup bounds
    // the row id, the transition target and the accept id it reads; an
    // out-of-range value reads as DEAD / no accept, never out of bounds.
    let (_bases, _, _) = numbers(langfile, &mut pos);
    let (_checks, _, _) = numbers(langfile, &mut pos);
    let (values, _, vw) = numbers(langfile, &mut pos);
    let (accepts, _, aw) = numbers(langfile, &mut pos);
    let (pool, _) = array(langfile, &mut pos, 12);
    for (offset, value, width) in [
        (lexer, 0, 4),
        (lexer + 10, 1, 2),
        (lexer + 12, 65535, 2),
        (lexer + 16, 2, 1),
        (modes, 2, 4),
        (pool, 3, 2),
    ] {
        rejects_poison(langfile, offset, value, width);
    }
    for (offset, value, width) in [
        (row_ids, 2, rw),
        (values + vw, 6, vw),
        (accepts + aw, 2, aw),
    ] {
        accepts_lexer_poison(
            langfile,
            offset,
            value,
            width,
            &[&b"x"[..], b"xx", b"y", b"", b"x x\n\0\xff"],
        );
    }
}

#[test]
fn empty_packed_dfa_state_count_refuses() {
    // ta-rc81.5: the nonempty-state invariant is kept by encoding, never by
    // relaxing decoding. A supplied language file with zero packed rows must refuse.
    let langfile = literal_langfile();
    let mut pos = section(&langfile, 3) + 272;
    let _ = array(&langfile, &mut pos, 24);
    let count_at = pos + 8; // row-ids count word of the first packed Numbers
    assert_eq!(
        u64_at(&langfile, count_at),
        2,
        "fixture has two packed rows"
    );
    let mut bad = langfile.clone();
    bad[count_at..count_at + 8].copy_from_slice(&0u64.to_le_bytes());
    for result in load_all(&bad) {
        assert_eq!(
            result.expect_err("zero-state DFA must refuse").reason,
            "invalid DFA state count"
        );
    }
}

fn literal_v11_populated_tail() -> (Vec<u8>, usize, usize) {
    let base = literal_langfile();
    let table = packed_literal_table(false, 10);
    let tail_table_off = table.finish().len();
    let mut table = packed_literal_table(false, 10);
    // 2 end_cells (10 bytes each)
    table.count(2);
    // cell 0: prod_id=0, arity=1, lhs=2, flags=1, pad=0
    table.u32(0);
    table.u16(1);
    table.u16(2);
    table.u8(1);
    table.u8(0);
    // cell 1: prod_id=0, arity=1, lhs=2, flags=2, pad=0
    table.u32(0);
    table.u16(1);
    table.u16(2);
    table.u8(2);
    table.u8(0);
    table.align();
    // state_end_policy for 4 states: Direct, Forbidden, Cell(0), Cell(1)
    table.count(4);
    for policy in [0xFFFF_u16, 0xFFFE, 0, 1] {
        table.u16(policy);
    }
    table.align();
    // layout_fallback: 4 states -> 1 u64 word (states 0 and 2 enabled)
    table.count(1);
    table.u64(0b0101);

    let mut lexer = packed_literal_lexer(b'x', 10);
    lexer.align();
    let tail_lexer_off = lexer.0.len();
    lexer.count(1); // 1 bitset word (1 mode -> 1 word)
    lexer.u64(1);
    lexer.count(1); // direct_masks
    lexer.u32(0);
    lexer.count(1); // recovery_mode_masks
    lexer.u32(0);
    lexer.count(1); // external_arb
    lexer.u8(1); // PreferExternalRun
    lexer.align();
    lexer.count(1); // 1 partition
    lexer.u32(0); // start
    lexer.u32(0); // after_separator
    lexer.u32(0); // mode_bitset_id
    lexer.u32(2); // state_count
    lexer.numbers(&[0, 1]); // row_ids
    lexer.numbers(&[0, u32::MAX]); // comb bases
    lexer.numbers(&[0, 2]); // comb checks
    lexer.numbers(&[0, 4]); // comb values (state 1, skip=false)
    lexer.numbers(&[0, 0, 1]); // accept_index (len = state_count + 1)
    lexer.count(1); // 1 UnifiedAccept (16 bytes)
    lexer.u16(1); // symbol
    lexer.u16(0); // order
    lexer.0.extend((-7_i32).to_le_bytes()); // negative i32 precedence preserved
    lexer.u32(0); // mode_bitset_id
    lexer.u8(0b00_1001); // from_string | is_keyword
    lexer.u8(0);
    lexer.u16(0);
    lexer.align();

    let with_table = replace_section(&base, 2, table.finish());
    let full = replace_section(&with_table, 3, lexer.finish());
    let table_abs = section(&full, 2) + tail_table_off;
    let lexer_abs = section(&full, 3) + tail_lexer_off;
    (full, table_abs, lexer_abs)
}

#[test]
fn v11_populated_end_cells_and_unified_dfa_load_and_feed_identity() {
    let (bytes, table_tail, lexer_tail) = literal_v11_populated_tail();
    let languages = load_all(&bytes);
    let baseline_id = languages[0].as_ref().expect("borrowed v11").prepared_identity();
    for lang in languages {
        let lang = lang.expect("v11 populated tail loads");
        assert_eq!(lang.prepared_identity(), baseline_id);
        assert_eq!(
            dump2(&parse(&lang, b"x")),
            concat!(
                "TSDUMP/2\n",
                "0\tsource\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
                "0.0\tx\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n"
            )
        );
    }
    #[cfg(feature = "compiler")]
    {
        let lang = Language::from_bytes(&bytes).unwrap();
        let reencoded = lang.to_bytes();
        assert_eq!(reencoded, bytes, "v11 roundtrip must be byte-identical");
        assert_eq!(
            Language::from_bytes(&reencoded).unwrap().prepared_identity(),
            baseline_id
        );
    }
    // Mutating v11 parse_table tail fields changes prepared_identity:
    // - cell 0 flags: table_tail + 8 + 8
    // - state 1 policy (0xFFFE -> 0xFFFF): table_tail + 8 + 24 + 8 + 2
    // - layout_fallback word (0b0101 -> 0b1101): table_tail + 8 + 24 + 8 + 8 + 8
    // Mutating v11 lexer tail fields changes prepared_identity:
    // - external_arb[0] (1 -> 2): after mode_bitsets (16), direct_masks (16), recovery_masks (16) -> lexer_tail + 48 + 8
    let mut part_pos = lexer_tail;
    let _ = array(&bytes, &mut part_pos, 8); // mode_bitsets
    let _ = array(&bytes, &mut part_pos, 4); // direct_masks
    let _ = array(&bytes, &mut part_pos, 4); // recovery_masks
    let (arb_start, _) = array(&bytes, &mut part_pos, 1); // external_arb
    part_pos += 8 + 16; // part_count + partition header
    let _ = numbers(&bytes, &mut part_pos); // row_ids
    let _ = numbers(&bytes, &mut part_pos); // bases
    let _ = numbers(&bytes, &mut part_pos); // checks
    let _ = numbers(&bytes, &mut part_pos); // values
    let _ = numbers(&bytes, &mut part_pos); // accept_index
    let (accepts_start, _) = array(&bytes, &mut part_pos, 16); // accepts
    for (offset, val, width) in [
        (table_tail + 16, 3_u64, 1),                // end_cell flags
        (table_tail + 42, 0xFFFF_u64, 2),           // state_end_policy[1]
        (table_tail + 56, 0b1101_u64, 8),           // layout_fallback word
        (arb_start, 2_u64, 1),                      // external_arb[0]
        (accepts_start + 4, u64::from((-8_i32).cast_unsigned()), 4), // UnifiedAccept precedence
        (accepts_start + 12, 0b00_1101_u64, 1),     // UnifiedAccept flags
    ] {
        let mutated = patch(&bytes, offset, val, width);
        let reloaded = Language::from_bytes(&mutated).expect("valid v11 semantic mutation");
        assert_ne!(
            reloaded.prepared_identity(),
            baseline_id,
            "prepared_identity must reflect mutation at offset {offset}"
        );
    }
}

#[test]
fn v11_malformed_bounds_and_monotonicity_are_rejected() {
    let (bytes, table_tail, lexer_tail) = literal_v11_populated_tail();
    let mut part_pos = lexer_tail;
    let (bitsets_start, _) = array(&bytes, &mut part_pos, 8);
    let (direct_start, _) = array(&bytes, &mut part_pos, 4);
    let (recovery_start, _) = array(&bytes, &mut part_pos, 4);
    let (arb_start, _) = array(&bytes, &mut part_pos, 1);
    part_pos += 8; // part_count
    let part_hdr = part_pos;
    part_pos += 16;
    let _ = numbers(&bytes, &mut part_pos);
    let _ = numbers(&bytes, &mut part_pos);
    let _ = numbers(&bytes, &mut part_pos);
    let _ = numbers(&bytes, &mut part_pos);
    let (acc_idx_start, _, acc_idx_w) = numbers(&bytes, &mut part_pos);
    let (accepts_start, _) = array(&bytes, &mut part_pos, 16);

    for (offset, val, width) in [
        // end_cell 0: invalid prod_id, arity, lhs, flags, pad
        (table_tail + 8, 1_u64, 4),
        (table_tail + 12, 2_u64, 2),
        (table_tail + 14, 3_u64, 2),
        (table_tail + 16, 0x80_u64, 1),
        (table_tail + 17, 1_u64, 1),
        // state_end_policy wrong count (3 != 4) and out-of-range cell_id (2 >= 2)
        (table_tail + 32, 3_u64, 8),
        (table_tail + 44, 2_u64, 2),
        // layout_fallback wrong word count (0 != 1) and nonzero trailing bits past 4 states
        (table_tail + 48, 0_u64, 8),
        (table_tail + 56, 0x10_u64, 8),
        // mode_bitsets nonzero trailing bit past 1 mode
        (bitsets_start, 0b10_u64, 8),
        // direct_masks / recovery_masks bitset out of range, external_arb invalid tag
        (direct_start, 1_u64, 4),
        (recovery_start, 1_u64, 4),
        (arb_start, 3_u64, 1),
        // partition invalid mode_bitset_id, start, after_separator, state_count
        (part_hdr, 2_u64, 4),
        (part_hdr + 4, 2_u64, 4),
        (part_hdr + 8, 1_u64, 4),
        (part_hdr + 12, 0_u64, 4),
        // accept_index non-zero start, non-monotonic, tail mismatch
        (acc_idx_start, 1_u64, acc_idx_w),
        (acc_idx_start + acc_idx_w, 2_u64, acc_idx_w),
        (acc_idx_start + 2 * acc_idx_w, 0_u64, acc_idx_w),
        // UnifiedAccept out-of-range symbol, bitset_id, unknown flags, nonzero pad
        (accepts_start, 3_u64, 2),
        (accepts_start + 8, 1_u64, 4),
        (accepts_start + 12, 0x80_u64, 1),
        (accepts_start + 13, 1_u64, 1),
    ] {
        rejects_poison(&bytes, offset, val, width);
    }

    // v10 file with trailing bytes in section 2 or section 3 must be rejected.
    let v10 = literal_langfile_version(b'x', false, 10);
    let mut extra_table = packed_literal_table(false, 10);
    extra_table.u64(0);
    rejects_poison(&replace_section(&v10, 2, extra_table.finish()), 8, 10, 4);
}

#[cfg(feature = "compiler")]
#[test]
fn v6_through_v11_to_bytes_upgrades_to_valid_v12_roundtrip() {
    for version in [7_u32, 10, 11] {
        let old_bytes = literal_langfile_version(b'x', false, version);
        let old_lang = Language::from_bytes(&old_bytes).expect("v6..=v11 loads");
        let old_id = old_lang.prepared_identity();
        let upgraded = old_lang.to_bytes();
        assert_eq!(
            &upgraded[8..12],
            &super::VERSION.to_le_bytes(),
            "to_bytes always emits current version header"
        );
        for reloaded in load_all(&upgraded) {
            let reloaded = reloaded.expect("upgraded v12 reloads cleanly");
            assert_eq!(reloaded.prepared_identity(), old_id);
            assert_eq!(reloaded.to_bytes(), upgraded);
            assert_eq!(dump2(&parse(&reloaded, b"x")), dump2(&parse(&old_lang, b"x")));
        }
    }

    // Legacy v10 artifact with ABI 14 (`!has_subtype_table()`) must preserve
    // misplaced-layout fallback across both direct v10 load and v12 upgrade.
    let v10_abi14 = patch(&literal_langfile_version(b'x', false, 10), 68, 14, 4);
    let old_abi14 = Language::from_bytes(&v10_abi14).expect("v10 abi 14 loads");
    let old_abi14_id = old_abi14.prepared_identity();
    let upgraded_abi14 = old_abi14.to_bytes();
    for reloaded in load_all(&upgraded_abi14) {
        let reloaded = reloaded.expect("upgraded abi 14 v12 reloads");
        assert_eq!(reloaded.prepared_identity(), old_abi14_id);
        assert_eq!(reloaded.to_bytes(), upgraded_abi14);
        assert_eq!(dump2(&parse(&reloaded, b"x")), dump2(&parse(&old_abi14, b"x")));
    }
}

#[test]
fn packed_table_width3_exception_bounds_never_panic() {
    let build = |values: &[u32]| {
        let base = literal_langfile();
        let mut table = Block::default();
        table.u32(0); // start
        table.u32(0);
        table.count(4); // states
        for (action_row, goto_row) in [(0, 0), (1, 1), (2, 1), (3, 2)] {
            table.u32(action_row);
            table.u32(goto_row);
            table.u16(0);
            table.u16(0);
        }
        table.count(4); // action_rows (row 3 uses mask 4 with 3 exceptions)
        for (first, default, mask, exceptions) in
            [(0, 0, 0, 3), (0, 1, 2, 3), (0, 2, 2, 3), (0, 1, 4, 4)]
        {
            table.u32(first);
            table.u32(default);
            table.u32(mask);
            table.u32(exceptions);
        }
        table.count(3); // goto_rows
        for (first, default, mask, exceptions) in [(0, 2, 1, 3), (0, 0, 3, 3), (0, 0, 1, 1)] {
            table.u32(first);
            table.u32(default);
            table.u32(mask);
            table.u32(exceptions);
        }
        table.count(5); // masks (mask 4 selects all 3 symbols 0, 1, 2)
        for (count, offset) in [(1, 0), (1, 1), (1, 2), (0, 3), (1, 3)] {
            table.u16(0);
            table.u16(count);
            table.u32(offset);
        }
        table.count(4); // mask words
        for word in [2, 4, 1, 0b111] {
            table.u64(word);
        }
        table.numbers_with_width(3, values);
        table.numbers(&[1]); // goto_values
        table.count(0); // implicit identity action sets
        table.count(3); // action_records: Shift 1, Reduce 0, Accept
        for (tag, count, value) in [(0, 0, 1), (2, 1, 0), (4, 0, 0)] {
            table.u8(tag);
            table.u8(0);
            table.u16(count);
            table.u32(value);
        }
        table.count(1); // external_valid
        table.count(0);
        table.count(0); // end_cells
        table.count(4); // state_end_policy (Forbidden = 0xFFFE)
        for _ in 0..4 {
            table.u16(0xFFFE);
        }
        table.align();
        table.count(1); // layout_fallback
        table.u64(0);
        replace_section(&base, 2, table.finish())
    };

    let valid = Language::from_bytes(&build(&[2, 1, 0])).expect("valid width-3 table loads");
    for sym in 0..=2 {
        assert!(
            !valid.table.actions(3, sym).is_empty(),
            "valid width-3 exception sym {sym}"
        );
    }

    let bad = Language::from_bytes(&build(&[0, 1, 0x10_0000]))
        .expect("lazy row proof allows load before access");
    for sym in 0..=2 {
        assert!(
            bad.table.actions(3, sym).is_empty(),
            "out-of-range width-3 exception sym {sym} must not panic or serve"
        );
    }
}
