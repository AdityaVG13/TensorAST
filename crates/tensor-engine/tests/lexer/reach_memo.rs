use super::{DEAD, ReachMemo, UnifiedAccept};
use crate::control::{Phase, Work};
use crate::{Language, compile_grammar_json};

#[test]
#[allow(clippy::expect_used)]
fn accept_reach_memo_bounds_both_search_outcomes() {
    let grammar = r#"{
        "name":"reach_limit", "rules":{"root":{"type":"SEQ","members":[
            {"type":"STRING","value":"bb"},
            {"type":"IMMEDIATE_TOKEN","content":{"type":"STRING","value":"aa"}}
        ]}}, "extras":[{"type":"PATTERN","value":"[ ]"}]
    }"#;
    let compiled = compile_grammar_json(grammar, None).expect("compile");
    let loaded = Language::from_bytes(&compiled.to_bytes()).expect("reload");
    let direct = UnifiedAccept::FLAG_START_CTX;
    let after_sep = UnifiedAccept::FLAG_AFTER_SEP_CTX;

    for language in [&compiled, &loaded] {
        let tables = &language.lexer;
        let (start, _, mask, _) = tables.unified_partition_meta(0).expect("partition");
        let state = tables.unified_cell(0, start, tables.byte_class(b'a')).0;
        assert_ne!(state, DEAD);

        // The same prefix can finish an immediate token only in direct context.
        // With one slot left, neither search outcome may overrun the cap.
        let sizes = [(direct, after_sep, true), (after_sep, direct, false)].map(
            |(ctx, other, expected)| {
                let mut memo = ReachMemo::default();
                memo.entries()
                    .extend((1..ReachMemo::MAX_ENTRIES).map(|p| ((p, 0, 0, 0), false)));
                assert_eq!(memo.reaches_accept(tables, 0, state, ctx, mask, (Work::new(None, Phase::Lex), 0)), expected);
                let size = memo.cache.as_ref().expect("memo").len();
                assert_eq!(memo.reaches_accept(tables, 0, state, ctx, mask, (Work::new(None, Phase::Lex), 0)), expected);
                assert_eq!(
                    memo.reaches_accept(tables, 0, state, other, mask, (Work::new(None, Phase::Lex), 0)),
                    !expected
                );
                size.max(memo.cache.as_ref().expect("memo").len())
            },
        );
        assert!(
            sizes.into_iter().all(|size| size <= ReachMemo::MAX_ENTRIES),
            "reachable / unreachable memo sizes: {sizes:?}"
        );
    }
}
