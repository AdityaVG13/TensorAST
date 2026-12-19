use super::VERSION;

#[derive(Default)]
pub(super) struct Block(pub(super) Vec<u8>);
impl Block {
    pub(super) fn u8(&mut self, n: u8) {
        self.0.push(n);
    }
    pub(super) fn u16(&mut self, n: u16) {
        self.0.extend(n.to_le_bytes());
    }
    pub(super) fn u32(&mut self, n: u32) {
        self.0.extend(n.to_le_bytes());
    }
    pub(super) fn u64(&mut self, n: u64) {
        self.0.extend(n.to_le_bytes());
    }
    pub(super) fn align(&mut self) {
        while !self.0.len().is_multiple_of(8) {
            self.u8(0);
        }
    }
    pub(super) fn count(&mut self, n: usize) {
        self.align();
        self.u64(n as u64);
    }
    pub(super) fn bytes(&mut self, b: &[u8]) {
        self.count(b.len());
        self.0.extend(b);
        self.align();
    }
    pub(super) fn numbers_with_width(&mut self, width: u32, values: &[u32]) {
        self.u32(width);
        self.u32(0);
        self.count(values.len());
        for &value in values {
            self.0
                .extend_from_slice(&value.to_le_bytes()[..width as usize]);
        }
        self.align();
    }
    pub(super) fn numbers(&mut self, values: &[u32]) {
        let max = values.iter().copied().max().unwrap_or(0);
        let width = match max {
            0..=0xff => 1,
            0x100..=0xffff => 2,
            0x1_0000..=0xff_ffff => 3,
            _ => 4,
        };
        self.numbers_with_width(width, values);
    }
    pub(super) fn finish(mut self) -> Vec<u8> {
        self.align();
        self.0
    }
}

// Independent current-wire fixture for source := 'x'. Every byte is written
// here from the wire contract, never through the crate's encoder: these
// fixtures are the independent check of that contract. No compiler, tensor-json,
// regex engine, generated language file, unsafe cast or host-native layout is
// involved.
pub(crate) fn literal_langfile() -> Vec<u8> {
    literal_langfile_token(b'x')
}

// The token byte is a build parameter so switching tests can load two live
// grammars that share every label except the token name.
pub(super) fn literal_langfile_token(token: u8) -> Vec<u8> {
    literal_langfile_with(token, false)
}

// `explicit_sets` writes the optional action-set offset table; without it the
// parse section uses the implicit form (set `i` is action `i`). Both encode
// the same grammar.
pub(super) fn literal_langfile_with(token: u8, explicit_sets: bool) -> Vec<u8> {
    literal_langfile_version(token, explicit_sets, VERSION)
}

pub(super) fn literal_langfile_version(token: u8, explicit_sets: bool, version: u32) -> Vec<u8> {
    let (header, sections) = literal_parts(token, explicit_sets, version, 0);
    assemble(&header.0, sections)
}

pub(super) fn literal_parts(
    token: u8,
    explicit_sets: bool,
    version: u32,
    scanner_chunk: usize,
) -> (Block, Vec<Vec<u8>>) {
    let mut deferred = Block::default();
    deferred.count(0);
    let mut queries = Block::default();
    queries.count(0); // prepared query packs
    let sections = vec![
        literal_vocabulary(token, version).finish(),
        literal_productions().finish(),
        packed_literal_table(explicit_sets, version).finish(),
        packed_literal_lexer(token, version).finish(),
        deferred.finish(),
        literal_scanner(scanner_chunk).finish(),
        queries.finish(),
    ];
    let mut header = Block(b"TALANG\0\0".to_vec());
    header.u32(version);
    header.u32(7);
    header.u64(0); // file length, written by `assemble`
    header.u64(0); // feature flags
    header.0.extend([0; 32]); // grammar digest
    header.u32(0); // no package metadata
    header.u32(0); // metadata flags
    (header, sections)
}

fn literal_vocabulary(token: u8, version: u32) -> Block {
    let mut vocab = Block::default();
    vocab.bytes(b"fixture");
    vocab.count(3);
    for (offset, length, flags, role) in [(0, 3, 0, 0), (3, 1, 2, 1), (4, 6, 3, 3)] {
        vocab.u32(offset);
        vocab.u32(length);
        vocab.u8(flags);
        vocab.u8(role);
        vocab.u16(0);
        vocab.u32(0);
    }
    vocab.count(1);
    vocab.u32(10);
    vocab.u32(0);
    let mut pool = b"end".to_vec();
    pool.push(token);
    pool.extend_from_slice(b"source");
    vocab.bytes(&pool);
    vocab.count(0); // supertypes
    if version >= 10 {
        vocab.count(0); // subtype table, parallel to supertypes
    }
    vocab.count(3); // public symbols
    for id in [0, 1, 2] {
        vocab.u16(id);
    }
    vocab.count(3); // grammar-visible flags
    vocab.0.extend([0, 1, 1]);
    if version >= 8 {
        vocab.count(0); // absent prepared kind-name lookup map
    }
    if version >= 9 {
        vocab.count(0);
        vocab.count(0);
    }
    vocab
}

fn literal_productions() -> Block {
    let mut productions = Block::default();
    productions.count(1);
    productions.u16(2);
    productions.u16(0);
    productions.u32(0);
    productions.u32(0);
    productions.u32(1);
    productions.count(1);
    productions.u16(u16::MAX);
    productions.u16(0);
    productions.count(1);
    productions.u16(1);
    productions
}

fn literal_scanner(chunk: usize) -> Block {
    let mut scanner = Block::default();
    scanner.u8(0);
    scanner.u8(0);
    scanner.u16(0);
    scanner.u32(0);
    scanner.u64(u64::MAX);
    scanner.bytes(&vec![b'c'; chunk]); // layout comment
    scanner.count(0); // delimiter groups
    scanner.count(0); // regions
    scanner.count(0); // heredocs
    scanner.count(0); // quote prefixes
    scanner.bytes(&vec![b'q'; chunk]); // quote raw bytes
    scanner.bytes(b"");
    scanner.bytes(b"");
    scanner.u8(0);
    scanner.u16(256);
    scanner.bytes(b"");
    scanner.count(0);
    scanner.count(0);
    scanner.count(0); // tags
    for _ in 0..4 {
        scanner.bytes(b""); // tag open, close, self-close, name bytes
    }
    scanner.count(0); // entries
    scanner
}

// Header (first 72 bytes, length patched) + canonical directory + sections.
pub(super) fn assemble(head: &[u8], sections: Vec<Vec<u8>>) -> Vec<u8> {
    let length = 184 + sections.iter().map(Vec::len).sum::<usize>();
    let mut header = Block(head[..72].to_vec());
    header.0[16..24].copy_from_slice(&(length as u64).to_le_bytes());
    let mut offset = 184;
    for section in &sections {
        header.u64(offset);
        header.u64(section.len() as u64);
        offset += section.len() as u64;
    }
    for section in sections {
        header.0.extend(section);
    }
    header.finish()
}

pub(super) fn packed_literal_table(explicit_sets: bool, version: u32) -> Block {
    let mut table = Block::default();
    table.u32(0);
    table.u32(0);
    table.count(4);
    for (action_row, goto_row) in [(0, 0), (1, 1), (2, 1), (3, 2)] {
        table.u32(action_row);
        table.u32(goto_row);
        table.u16(0);
        table.u16(0);
    }
    // Mask 3 is empty: rows without exceptions name it.
    let action_rows = [(0, 0, 0, 3), (0, 1, 2, 3), (0, 2, 2, 3), (0, 1, 4, 0)];
    let goto_rows = [(0, 2, 1, 3), (0, 0, 3, 3), (0, 0, 1, 1)];
    write_sparse_rows(&mut table, &action_rows);
    write_sparse_rows(&mut table, &goto_rows);
    table.count(5);
    for (count, offset) in [(1, 0), (1, 1), (1, 2), (0, 3), (1, 3)] {
        table.u16(0);
        table.u16(count);
        table.u32(offset);
    }
    table.count(4);
    for word in [2, 4, 1, 3] {
        table.u64(word);
    }
    // Action row 3 maps key 1 (rank 0 of mask 0) to set 2 (accept).
    table.numbers(&[2]);
    // Goto row 2 maps key 2 (rank 0 of mask 1) to state 1.
    table.numbers(&[1]);
    if explicit_sets {
        table.count(4);
        for offset in 0..4 {
            table.u32(offset);
        }
    } else {
        table.count(0);
    }
    table.count(3);
    for (tag, count, value) in [(0, 0, 1), (2, 1, 0), (4, 0, 0)] {
        table.u8(tag);
        table.u8(0);
        table.u16(count);
        table.u32(value);
    }
    table.count(1);
    table.count(0);
    if version >= 11 {
        table.count(0); // end_cells
        table.count(4); // state_end_policy (Forbidden = 0xFFFE)
        for _ in 0..4 {
            table.u16(0xFFFE);
        }
        table.align();
        table.count(1); // layout_fallback bitset (4 states -> 1 u64 word)
        table.u64(0);
    }
    table
}

fn write_sparse_rows(table: &mut Block, rows: &[(u32, u32, u32, u32)]) {
    table.count(rows.len());
    for &(first, default, mask, exceptions) in rows {
        table.u32(first);
        table.u32(default);
        table.u32(mask);
        table.u32(exceptions);
    }
}

pub(super) fn packed_literal_lexer(token: u8, version: u32) -> Block {
    let mut lexer = Block::default();
    lexer.u32(2);
    lexer.u32(u32::MAX);
    lexer.u16(u16::MAX);
    lexer.u16(0);
    lexer.u16(0);
    lexer.u16(0);
    let mut classes = [0; 256];
    classes[usize::from(token)] = 1;
    lexer.0.extend(classes);
    lexer.count(1);
    for value in [0, 0, u32::MAX, u32::MAX] {
        lexer.u32(value);
    }
    lexer.u32(0);
    lexer.u32(0); // mode flags and padding
    lexer.numbers(&[0, 1]);
    lexer.numbers(&[0, u32::MAX]);
    lexer.numbers(&[0, 2]);
    lexer.numbers(&[0, 4]); // code 4: target state 1, not separator-only
    lexer.numbers(&[0, 1]);
    lexer.count(1);
    lexer.u16(1);
    lexer.u16(0);
    lexer.u32(0);
    lexer.u8(1);
    lexer.u8(0);
    lexer.u16(0);
    if version >= 11 {
        lexer.align();
        lexer.count(0); // mode_bitsets
        lexer.count(0); // direct_masks
        lexer.count(0); // recovery_mode_masks
        lexer.count(0); // external_arb
        lexer.count(0); // unified_partitions
    }
    lexer
}
