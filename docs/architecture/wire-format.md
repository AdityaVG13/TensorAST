# `.tlang` Language-File Wire Format (`langfile/`)

A `.tlang` file is a self-contained binary table bundle for one language, so applications can load grammars directly from bytes without recompiling JSON rules. `crates/tensor-engine/src/langfile/` defines this versioned, little-endian format, and `Language::from_bytes`, `from_owned_bytes`, `from_shared_bytes`, and `from_static_bytes` check all bounds and cross-table links before publishing a `Language`, with no compiler code required (`feature = "compiler"` off).

## Header & Framing (`langfile/mod.rs`, `langfile/wire.rs`)

- **Magic:** `b"TALANG\0\0"` (8 bytes)
- **Version:** `VERSION = 11` (encoder always writes `11`; readers accept `6..=11` and refuse all other versions by number)
- **Section count:** `SECTIONS = 7`
- **Header size:** `HEADER = 72 + 7 * 16 = 184` bytes (`176` bytes for v6)

### Header Layout (184 bytes)

| Offset | Size | Field | Notes |
|---|---|---|---|
| `0` | `8` | `magic` | `b"TALANG\0\0"` |
| `8` | `4` | `version` | `u32` (`6..=11`) |
| `12` | `4` | `sections` | `u32` (`SECTIONS = 7`) |
| `16` | `8` | `total_length` | `u64`, must equal supplied byte slice length |
| `24` | `8` | `flags` | `u64`, bit `0` = `ORDERED_LOOKAHEAD` (valid for `version >= 10`); unknown bits refused |
| `32` | `32` | `grammar_digest` | SHA-256 of source `grammar.json` (provenance; zero for manual fixtures) |
| `64` | `4` | `metadata` | `[present: u8 (0|1), major, minor, patch]` (`version >= 7`; package metadata, excluded from `prepared_identity`) |
| `68` | `4` | `grammar_abi` | `u32` fitting `u16` (`version >= 8`; `0` = current authoring ABI) |
| `72` | `112` | `section_dir[7]` | 7 × `(offset: u64, length: u64)`, contiguous, 8-byte aligned, covering exact file length |

## Resource Accounting (`wire::Budget`)

- `MAX_VOCABULARY_NAME_BYTES = 16 MiB`: bounds aggregate expanded UTF-8 bytes across `language.name`, `symbols`, and `fields`.
- `MAX_LANGFILE_MATERIALIZATION_BYTES = 256 MiB`: shared `wire::Budget` charged first with the entire file length, then with `count * minimum_width` before every counted array allocation and with expanded vocabulary names. Any failure aborts cleanly with `LangFileError { offset, reason }` and publishes nothing.

## The Seven Sections (0-Indexed)

| Index | Section | Codec Module | Contents & `v11` Extensions |
|---|---|---|---|
| `0` | `vocab` | `langfile/vocab.rs`, `langfile/states.rs` | Language name, `symbols` (16B records + shared UTF-8 string pool), `fields` (8B records), `supertypes`, `subtypes` (`version >= 10`), `public_symbols`, `grammar_visible`, `lookup_symbols` (`version >= 8`), and byte-backed `PublicStates` (`version >= 9`) + sparse `LookaheadOrder` (`ORDERED_LOOKAHEAD`). |
| `1` | `productions` | `langfile/vocab.rs` | `ProductionInfo` headers (16B each), `ChildInfo` array (4B each), `rhs` `SymbolId` array (2B each). Proven via branch-free whole-array maxima and loaded into shared `Steps::shared` arenas for long productions (`> 6` steps). |
| `2` | `parse_table` | `langfile/parse_table.rs`, `langfile/packed_table.rs` | `start`, 12B state records (`action_row, goto_row, lex_mode, external_mode`), defaulted 16B `action_rows`/`goto_rows` `(first, default, mask, exceptions)`, masks & `u64` mask words, variable-width `Numbers`, set offsets / `Sets::Identity`, 8B action records, `external_valid`. **`v11` tail (`version >= 11`):** `end_cells` (10B `MaterializedEndCell` records: `prod_id: u32, arity: u16, lhs: u16, flags: u8, pad: u8`), `state_end_policy` (`u16` per state: `0xFFFF = Direct`, `0xFFFE = Forbidden`, else `cell_id`), and `layout_fallback` (`ceil(state_count / 64)` `u64` words). |
| `3` | `lexer` | `langfile/lexer.rs` | `class_count`, `separator_start`, `word`, `end`, `error_mode`, `word_mode`, `byte_classes[256]`, 24B `Mode` descriptors (`4x u32 + 3x bool + 1x u8 + 1x u32 flags`), `Comb`-packed DFA transition rows, `Accept` ids and 12B `Accept` pool. **`v11` tail (`version >= 11`):** `mode_bitsets` (`u64` words), `direct_masks` (`u32` per mode), `recovery_mode_masks` (`u32` per mode), `external_arb` (`u8` `ExternalArb` per mode), and `UnifiedDfaPartition`s (`start`, `after_separator`, `mode_bitset_id`, `state_count`, `Comb` transitions, monotonic `accept_index`, and 16B `UnifiedAccept` records carrying `FLAG_FROM_STRING` (`1<<0`), `FLAG_START_CTX` (`1<<1`), `FLAG_AFTER_SEP_CTX` (`1<<2`), `FLAG_IS_KEYWORD` (`1<<3`), `FLAG_IS_SEPARATOR` (`1<<4`), `FLAG_EXTERNAL_ARB` (`1<<5`), and `FLAG_WIDENED_PORTABLE` (`1<<6`)). |
| `4` | `deferred` | `langfile/deferred.rs` | `DeferredTables`: one allocation-free validation scan at load records plan byte offsets; `decode_plan` materializes a `DecisionPlan` lazily on first execution. |
| `5` | `scanner` | `scan/langfile.rs` | `ScannerConfig` primitive rows, context/guard flags, and nested `pattern` DFAs (charged to the shared `wire::Budget`). |
| `6` | `queries` | `langfile/queries.rs` | Sorted `(name, payload)` prepared query packs (`Query::to_bytes` / `from_bytes`); validated on activation (`Language::query_pack`), excluded from `prepared_identity`. |

The scanner checkpoint flags word is a `u32`. Bit 0 is `neutral_checkpoint`.
Bit 1 is `missing_stateless`: recovery leaves scanner state unchanged for an
inserted missing external token, and prepared identity distinguishes this
policy. Older readers reject bit 1 rather than silently changing behavior.

## Footprint & Benchmarks

Across all 40 shipped catalog images compiled for the Alpha checkpoint into `v11` files, total raw payload is `127,175,840 B` (`121.28 MiB`) and deterministic `gzip -9 -n` packaged size is `16,976,594 B` (`16.19 MiB`, `7.49x` compression ratio), ranging from `json` (`15,680 B` raw / `4,283 B` gz) to `scala` (`13,384,744 B` raw / `1,648,939 B` gz). Full per-grammar sizes, compile allocations, and load-time measurements live in [BENCHMARKS.md](../BENCHMARKS.md).

## Lazy Validation, `to_bytes()` Upgrade, and `prepared_identity()`

- **Byte-backed zero-copy views (`--no-default-features`):** `PackedTable`, `PackedDfa`, `PackedUnifiedPartition`, `PublicStates`, and `QueryPacks` wrap `compact::Bytes` (`Arc<Vec<u8>>` or `&'static [u8]`). Structural bounds and `v11` tail invariants are checked at load (`packed_table::decode_packed`, `lexer::decode_packed_version`, `validate::language`); individual parse rows and DFA cells use atomic proof bitsets (`Lane::proven`, `PublicStates::Proven`, `Chunk` `OnceLock`, `Cells` atomic cache) on first access. Out-of-range or malformed cells never authorize transitions. A full row scan proves its descriptor once, then walks the valid keys and the numbered exceptions together. Only valid keys produce cells. An exception outside that set still occupies its rank, so later keys resolve exactly as in a single lookup. Both routes check the same action chunks.
- **`v6..=v10` -> `v11` Round-Trip Safety (`Language::to_bytes`):** `langfile::encode` always writes `VERSION = 11` in the file header. When `parse_table::encode` or `lexer::encode` serializes a `PackedTable` or `PackedDfa` whose `has_v11_tail` is `false` (decoded from a `v6..=v10` artifact), it appends canonical conservative `v11` tail metadata (`EndBorrowClass::Forbidden`, zeroed `layout_fallback`, empty `UnifiedDfa` tail) instead of copying pre-v11 bytes verbatim, guaranteeing `Language::from_bytes(&lang.to_bytes())` always validates.
- **`Language::prepared_identity()` (`langfile::prepared_identity`):** Computes a std-only SHA-256 over `grammar_digest`, `name`, `symbols`, `fields`, `supertypes`/`subtypes`, `public_symbols`, `grammar_visible`, `productions`, `public_states` (including `LookaheadOrder`), `table` (including `end_cells`, `state_end_policy`, `layout_fallback`), `lexer` (including `UnifiedDfa` partitions, `UnifiedAccept`s, `mode_bitsets`, `direct_masks`, `recovery_mode_masks`, `external_arb`), `deferred`, and `scanner`. Excludes `metadata`, `queries`, and `Derived` runtime caches. Parse and DFA rows feed in their canonical wire form (a loaded file's row bytes as stored, compiled rows encoded by the `to_bytes` writer), so a compiled `Language` and its language file bind one identity under version 2. Version 2 also binds effective kind lookups. Rebuild caches and identity indexes keyed by version 1 prepared identities. Indexes keyed by a language-file artifact digest are unaffected. This change does not alter the language-file encoding or serialized query binding.
