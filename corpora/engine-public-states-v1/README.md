# Public grammar-state graphs

These are test-only observations of the pinned parser through the safe public language API. The external observer calls `parse_state_count`, enumerates each `lookahead_iterator(state)` and calls `next_state(state, symbol)`. No generated parser or reference runtime source is opened. Nothing here is a compiler input.

## Reproduce

Run the owned external `ta-query-observer LANGUAGE --state-graph` with empty stdin. The local helper [freeze_public_states.py](../../crates/tensor-engine/tests/support/freeze_public_states.py) takes the executable, language name and a **fresh** output prefix. It validates every numeric edge, sorts by symbol for the topology comparison, and writes at most 1,400 lines per part. Rejoin `LANG.states`, then numbered continuations. The header is `G<TAB>count` and each row starts with its state number. Zero is a valid target; absence from the iterator is a different observation.

| Pin | Observer build | States | SHA-256 of unsorted observer stdout |
|---|---|---:|---|
| JSON | old | 33 | `3cef82ea5e504c2b4e3ac4cffaac40b02228a4f9ab663326f99d423728e8f5cc` |
| TOML | old | 152 | `6e254097a099020f041d2343e8ff0834796a5586a6ba8f40615bd432e2b273f1` |
| Lua | new | 282 | `ed0a3381090e85a7fd66781bf27649e48567147c0c30d664efad8db405d9ae9f` |
| Rust | new | 3825 | `2530ce8a013aec05a04007b2bb20c845f37c000a95c9c6ac2749983aa2e40883` |

Observer binary hashes: old `585a4214ddc76808e0640acfb2d6d0bec83e35aac972a4a265f26c99b4bcb7e3`; new `8aff0e04250d9148a3f307f08077055eb7e008a2dab7961de7f14bdf2051b930`. In the external harness these were `target-new-offline-old/release/ta-query-observer` and `target-new/release/ta-query-observer` respectively. Use the [recipe pins](../../recipes/) for grammar identity, not the binary directory names.

## What changed at the public boundary

The older fixture inferred state-zero nonterminal-extra gotos from generated data. The actual public iterator does not yield Lua symbol 133 or Rust symbols 314 and 318 in state zero. The opening tokens still enter the extra; in Lua, `1 --65--> 264 --66--> 280` ends at a row containing only END. For JSON and TOML the actual pinned public graphs have different numbering from the old generated data but the same reachable labeled topology in both directions.

The `compile` test compares both the mapping and its inverse. See [API, packaging, and upper stack](../../docs/known-issues/api-packaging-and-stack.md) for open differences in numeric state IDs and native lookahead iteration order.
