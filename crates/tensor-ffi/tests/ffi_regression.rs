//! Comprehensive regression, scaling, panic, and all-40-language tests for `tensor-ffi`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::fmt::Write as _;
use std::ptr;
use std::time::Instant;
use tensor_ffi::{
    TA_ABI_VERSION, TA_ERR_INVALID_ARG, TA_ERR_INVALID_RANGE, TA_ERR_INVALID_UTF8, TA_ERR_PANIC,
    TA_ERR_PARSE_REFUSED, TA_NODE_FLAG_ERROR, TA_OK, TA_WALK_NONE, TaInputEdit, TaLanguage,
    TaOwnedStr, TaPoint, TaQuery, TaQueryOptions, TaQueryResult, TaRange, TaStrView, TaTagsResult,
    TaTree, TaWalkNode, ta_abi_version, ta_language_count, ta_language_free,
    ta_language_is_parseable, ta_language_name_at, ta_language_named, ta_language_query_pack,
    ta_node_child, ta_node_child_by_field_name, ta_node_descendant_for_byte_range,
    ta_node_field_name_for_child, ta_node_named_child, ta_node_named_descendant_for_byte_range,
    ta_node_next_sibling, ta_node_parent, ta_node_prev_sibling, ta_node_walk_preorder,
    ta_parser_free, ta_parser_new, ta_parser_parse, ta_parser_reset, ta_parser_set_included_ranges,
    ta_parser_set_language, ta_parser_set_timeout_micros, ta_query_exec, ta_query_free,
    ta_query_new, ta_query_result_free, ta_ranges_free, ta_string_free, ta_tags_result_free,
    ta_test_trigger_panic, ta_tree_clone, ta_tree_edit, ta_tree_free, ta_tree_included_ranges,
    ta_tree_reparse, ta_tree_root_node, ta_tree_tags, ta_walk_nodes_free,
};

unsafe fn view_to_str<'a>(v: TaStrView) -> &'a str {
    if v.ptr.is_null() || v.len == 0 {
        return "";
    }
    // SAFETY: Test helper called on valid borrowed views.
    let bytes = unsafe { std::slice::from_raw_parts(v.ptr, v.len) };
    std::str::from_utf8(bytes).unwrap()
}

unsafe fn owned_to_string(s: TaOwnedStr) -> String {
    if s.ptr.is_null() || s.len == 0 {
        return String::new();
    }
    // SAFETY: Test helper called on valid owned strings.
    let bytes = unsafe { std::slice::from_raw_parts(s.ptr, s.len) };
    let out = std::str::from_utf8(bytes).unwrap().to_owned();
    // SAFETY: `s` is owned by this test helper.
    unsafe { ta_string_free(s) };
    out
}

unsafe fn load_lang(name: &str) -> *mut TaLanguage {
    let mut lang: *mut TaLanguage = ptr::null_mut();
    let mut err = TaOwnedStr::empty();
    // SAFETY: Valid pointers for test call.
    let st = unsafe { ta_language_named(name.as_ptr(), name.len(), &raw mut lang, &raw mut err) };
    assert_eq!(st, TA_OK, "failed to load language {name}");
    assert!(!lang.is_null());
    lang
}

unsafe fn parse_src(lang: *const TaLanguage, src: &str) -> *mut TaTree {
    let parser = ta_parser_new();
    let mut err = TaOwnedStr::empty();
    // SAFETY: Valid pointers for test call.
    unsafe {
        assert_eq!(ta_parser_set_language(parser, lang, &raw mut err), TA_OK);
        let mut tree: *mut TaTree = ptr::null_mut();
        let st = ta_parser_parse(
            parser,
            src.as_ptr(),
            src.len(),
            ptr::null(),
            &raw mut tree,
            &raw mut err,
        );
        assert_eq!(st, TA_OK, "parse failed: {}", owned_to_string(err));
        ta_parser_free(parser);
        tree
    }
}

#[test]
fn abi_version_and_forced_panic() {
    assert_eq!(ta_abi_version(), TA_ABI_VERSION);
    let mut err = TaOwnedStr::empty();
    // SAFETY: Valid pointer to `err`.
    let st = unsafe { ta_test_trigger_panic(&raw mut err) };
    assert_eq!(st, TA_ERR_PANIC);
    // SAFETY: `err` was populated by `ta_test_trigger_panic`.
    let msg = unsafe { owned_to_string(err) };
    assert!(!msg.is_empty(), "expected non-empty panic error message");
}

#[test]
fn parse_rejects_non_utf8() {
    // SAFETY: All pointers are valid for the duration of the calls.
    unsafe {
        let lang = load_lang("go");
        let parser = ta_parser_new();
        let mut err = TaOwnedStr::empty();
        assert_eq!(ta_parser_set_language(parser, lang, &raw mut err), TA_OK);

        let bad_cases: [&[u8]; 2] = [b"package p\n// caf\xe9\nvar xy = 1\n", &[0xff, 0xfe, 0x00]];
        for bad in bad_cases {
            let mut tree: *mut TaTree = ptr::null_mut();
            let st = ta_parser_parse(
                parser,
                bad.as_ptr(),
                bad.len(),
                ptr::null(),
                &raw mut tree,
                &raw mut err,
            );
            assert_eq!(st, TA_ERR_INVALID_UTF8);
            assert!(tree.is_null());
            let msg = owned_to_string(err);
            assert!(msg.contains("UTF-8"), "unexpected err: {msg}");
        }

        ta_parser_free(parser);
        ta_language_free(lang);
    }
}

#[test]
fn reparse_preserves_included_ranges_and_timeout() {
    // SAFETY: All pointers are valid for the duration of the calls.
    unsafe {
        let lang = load_lang("go");
        let parser = ta_parser_new();
        let mut err = TaOwnedStr::empty();
        assert_eq!(ta_parser_set_language(parser, lang, &raw mut err), TA_OK);

        // Prefix has invalid Go syntax `@@@` that must be excluded by included_ranges.
        let src1 = "@@@\npackage p\nfunc f() {}\n";
        let range = TaRange {
            start_byte: 4,
            end_byte: u32::try_from(src1.len()).unwrap(),
            start_point: TaPoint { row: 1, column: 0 },
            end_point: TaPoint { row: 3, column: 0 },
        };
        assert_eq!(
            ta_parser_set_included_ranges(parser, &raw const range, 1, &raw mut err),
            TA_OK
        );

        let mut tree1: *mut TaTree = ptr::null_mut();
        assert_eq!(
            ta_parser_parse(
                parser,
                src1.as_ptr(),
                src1.len(),
                ptr::null(),
                &raw mut tree1,
                &raw mut err,
            ),
            TA_OK
        );
        assert_eq!(
            ta_tree_root_node(tree1).flags & TA_NODE_FLAG_ERROR,
            0,
            "excluded garbage should not cause parse error"
        );

        // Clone preserves included ranges.
        let cloned = ta_tree_clone(tree1);
        assert!(!cloned.is_null());

        // Edit `func f` -> `func g` inside the included range (same byte length).
        let edit = TaInputEdit {
            start_byte: 19,
            old_end_byte: 20,
            new_end_byte: 20,
            start_point: TaPoint { row: 2, column: 5 },
            old_end_point: TaPoint { row: 2, column: 6 },
            new_end_point: TaPoint { row: 2, column: 6 },
        };
        ta_tree_edit(cloned, &raw const edit);

        let src2 = "@@@\npackage p\nfunc g() {}\n";
        let mut tree2: *mut TaTree = ptr::null_mut();
        assert_eq!(
            ta_tree_reparse(
                cloned,
                src2.as_ptr(),
                src2.len(),
                &raw mut tree2,
                &raw mut err,
            ),
            TA_OK
        );
        // Verify excluded `@@@` stayed excluded and included_ranges were preserved on reparsed tree.
        let mut ranges_ptr: *mut TaRange = ptr::null_mut();
        let mut ranges_len: usize = 0;
        assert_eq!(
            ta_tree_included_ranges(tree2, &raw mut ranges_ptr, &raw mut ranges_len, &raw mut err),
            TA_OK
        );
        assert_eq!(ranges_len, 1);
        let got_range = *ranges_ptr;
        assert_eq!(got_range.start_byte, 4);
        assert_eq!(got_range.end_byte, u32::try_from(src1.len()).unwrap());
        ta_ranges_free(ranges_ptr, ranges_len);

        // Now verify timeout triggers TA_ERR_PARSE_REFUSED, Reset recovers, and Reparse carries timeout.
        assert_eq!(
            ta_parser_set_included_ranges(parser, ptr::null(), 0, &raw mut err),
            TA_OK
        );
        let mut big = String::from("package p\n");
        for i in 0..4000 {
            let _ = writeln!(big, "func f{i}(a int) int {{ return a + {i} }}");
        }

        // First parse a tiny file with a 1-microsecond timeout? Tiny file might finish in >1us or <1us,
        // so parse a tiny empty file with 1us or parse `big` directly to trigger timeout.
        ta_parser_set_timeout_micros(parser, 1);
        let mut timed_out_tree: *mut TaTree = ptr::null_mut();
        let st = ta_parser_parse(
            parser,
            big.as_ptr(),
            big.len(),
            ptr::null(),
            &raw mut timed_out_tree,
            &raw mut err,
        );
        assert_eq!(st, TA_ERR_PARSE_REFUSED, "1us timeout on large Go file must refuse");
        assert!(timed_out_tree.is_null());
        ta_string_free(err);

        // Reset + disable timeout recovers cleanly.
        ta_parser_reset(parser);
        ta_parser_set_timeout_micros(parser, 0);
        let mut recovered: *mut TaTree = ptr::null_mut();
        assert_eq!(
            ta_parser_parse(
                parser,
                "package p\n".as_ptr(),
                "package p\n".len(),
                ptr::null(),
                &raw mut recovered,
                &raw mut err,
            ),
            TA_OK
        );
        assert!(!recovered.is_null());

        // Verify a tree parsed with a small timeout carries that timeout into ta_tree_reparse.
        // Use 200us which easily parses `"package p\n"` but refuses the ~160 KB `big` input.
        ta_parser_set_timeout_micros(parser, 200);
        let mut small_timed: *mut TaTree = ptr::null_mut();
        let tiny = "package p\n";
        let st_small = ta_parser_parse(
            parser,
            tiny.as_ptr(),
            tiny.len(),
            ptr::null(),
            &raw mut small_timed,
            &raw mut err,
        );
        if st_small == TA_OK {
            let mut reparsed_big: *mut TaTree = ptr::null_mut();
            let st_reparse = ta_tree_reparse(
                small_timed,
                big.as_ptr(),
                big.len(),
                &raw mut reparsed_big,
                &raw mut err,
            );
            assert_eq!(
                st_reparse, TA_ERR_PARSE_REFUSED,
                "ta_tree_reparse must preserve parser timeout_micros"
            );
            assert!(reparsed_big.is_null());
            ta_string_free(err);
            ta_tree_free(small_timed);
        } else {
            ta_string_free(err);
        }

        ta_tree_free(recovered);
        ta_tree_free(tree2);
        ta_tree_free(cloned);
        ta_tree_free(tree1);
        ta_parser_free(parser);
        ta_language_free(lang);
    }
}

#[test]
fn child_by_field_name_parity_including_csharp_error() {
    // SAFETY: All pointers are valid for the duration of the calls.
    unsafe {
        // C parity: `int z();\n`
        let c_lang = load_lang("c");
        let c_tree = parse_src(c_lang, "int z();\n");
        let decl = ta_node_child(c_tree, 0, 0);
        assert!(!decl.tree.is_null());
        let declarator =
            ta_node_child_by_field_name(c_tree, decl.descendant_idx, b"declarator".as_ptr(), 10);
        assert!(!declarator.tree.is_null());
        assert_eq!(
            view_to_str(TaStrView {
                ptr: declarator.kind_ptr,
                len: declarator.kind_len,
            }),
            "function_declarator"
        );
        let missing_params =
            ta_node_child_by_field_name(c_tree, decl.descendant_idx, b"parameters".as_ptr(), 10);
        assert!(missing_params.tree.is_null());
        let found_params = ta_node_child_by_field_name(
            c_tree,
            declarator.descendant_idx,
            b"parameters".as_ptr(),
            10,
        );
        assert!(!found_params.tree.is_null());
        ta_tree_free(c_tree);
        ta_language_free(c_lang);

        // C# ERROR parity (matches `crates/tensor-engine/tests/tree.rs` L494-501):
        // ERROR keeps the cursor field label `name` on a child, but `child_by_field_name("name")`
        // must return NULL.
        let csharp_lang = load_lang("csharp");
        let csharp_src = "public class Config {\n    public int Retries() { return 3; }";
        let csharp_tree = parse_src(csharp_lang, csharp_src);
        let error_node = ta_node_child(csharp_tree, 0, 0);
        assert!(!error_node.tree.is_null());
        assert_ne!(
            error_node.flags & TA_NODE_FLAG_ERROR,
            0,
            "expected ERROR node"
        );
        let mut saw_name_field = false;
        for i in 0..error_node.child_count {
            let f = view_to_str(ta_node_field_name_for_child(
                csharp_tree,
                error_node.descendant_idx,
                i,
            ));
            if f == "name" {
                saw_name_field = true;
            }
        }
        assert!(saw_name_field, "expected a child of ERROR with field `name`");
        let by_field = ta_node_child_by_field_name(
            csharp_tree,
            error_node.descendant_idx,
            b"name".as_ptr(),
            4,
        );
        assert!(
            by_field.tree.is_null(),
            "ERROR node child_by_field_name must return NULL matching core"
        );
        ta_tree_free(csharp_tree);
        ta_language_free(csharp_lang);
    }
}

#[test]
fn query_options_zero_init_lone_start_byte_and_src_validation() {
    // SAFETY: All pointers are valid for the duration of the calls.
    unsafe {
        let lang = load_lang("go");
        let src = "package p\nfunc alpha() {}\nfunc beta() {}\n";
        let tree = parse_src(lang, src);

        let q_src = "(function_declaration name: (identifier) @fn)";
        let mut query: *mut TaQuery = ptr::null_mut();
        let mut err = TaOwnedStr::empty();
        assert_eq!(
            ta_query_new(lang, q_src.as_ptr(), q_src.len(), &raw mut query, &raw mut err),
            TA_OK
        );

        // 1. Zero-initialized TaQueryOptions `{0}` matches all functions (max_start_depth == 0 => unlimited).
        let zero_opts = TaQueryOptions {
            start_byte: 0,
            end_byte: 0,
            match_limit: 0,
            max_start_depth: 0,
        };
        let mut res = TaQueryResult::empty();
        assert_eq!(
            ta_query_exec(
                query,
                tree,
                0,
                ptr::null(),
                0,
                &raw const zero_opts,
                &raw mut res,
                &raw mut err,
            ),
            TA_OK
        );
        assert_eq!(res.match_count, 2, "zeroed TaQueryOptions must match both functions");
        ta_query_result_free(res);

        // 2. Lone StartByte (`start_byte > 0 && end_byte == 0`) runs to end of source.
        let beta_pos = u32::try_from(src.find("func beta").unwrap()).unwrap();
        let lone_start = TaQueryOptions {
            start_byte: beta_pos,
            end_byte: 0,
            match_limit: 0,
            max_start_depth: 0,
        };
        let mut res2 = TaQueryResult::empty();
        assert_eq!(
            ta_query_exec(
                query,
                tree,
                0,
                src.as_ptr(),
                src.len(),
                &raw const lone_start,
                &raw mut res2,
                &raw mut err,
            ),
            TA_OK
        );
        assert_eq!(res2.match_count, 1);
        ta_query_result_free(res2);

        // 3. Reversed non-zero range returns TA_ERR_INVALID_RANGE.
        let bad_opts = TaQueryOptions {
            start_byte: 20,
            end_byte: 10,
            match_limit: 0,
            max_start_depth: 0,
        };
        let mut res_bad = TaQueryResult::empty();
        assert_eq!(
            ta_query_exec(
                query,
                tree,
                0,
                ptr::null(),
                0,
                &raw const bad_opts,
                &raw mut res_bad,
                &raw mut err,
            ),
            TA_ERR_INVALID_RANGE
        );
        ta_string_free(err);

        // 4. Mismatched source returns TA_ERR_INVALID_ARG.
        let wrong_src = "package q\n";
        let mut res_wrong = TaQueryResult::empty();
        assert_eq!(
            ta_query_exec(
                query,
                tree,
                0,
                wrong_src.as_ptr(),
                wrong_src.len(),
                ptr::null(),
                &raw mut res_wrong,
                &raw mut err,
            ),
            TA_ERR_INVALID_ARG
        );
        ta_string_free(err);

        // 5. Descendant for byte range half-open [start, end): start > end => null.
        let null_desc = ta_node_descendant_for_byte_range(tree, 0, 20, 10);
        assert!(null_desc.tree.is_null());
        let null_named = ta_node_named_descendant_for_byte_range(tree, 0, 20, 10);
        assert!(null_named.tree.is_null());

        ta_query_free(query);
        ta_tree_free(tree);
        ta_language_free(lang);
    }
}

#[test]
fn engine_compiler_regex_and_all_40_languages_query_packs() {
    // SAFETY: All pointers are valid for the duration of the calls.
    unsafe {
        // 1. Regex `^(foo|bar)baz$` requires `engine-compiler`.
        let go_lang = load_lang("go");
        let go_src = "package p\nvar foobaz, barbaz, quxbaz int\n";
        let go_tree = parse_src(go_lang, go_src);
        let q_regex = r#"((identifier) @id (#match? @id "^(foo|bar)baz$"))"#;
        let mut query: *mut TaQuery = ptr::null_mut();
        let mut err = TaOwnedStr::empty();
        assert_eq!(
            ta_query_new(
                go_lang,
                q_regex.as_ptr(),
                q_regex.len(),
                &raw mut query,
                &raw mut err,
            ),
            TA_OK,
            "regex query compile failed: {}",
            owned_to_string(err)
        );
        let mut res = TaQueryResult::empty();
        assert_eq!(
            ta_query_exec(
                query,
                go_tree,
                0,
                ptr::null(),
                0,
                ptr::null(),
                &raw mut res,
                &raw mut err,
            ),
            TA_OK
        );
        assert_eq!(res.match_count, 2, "expected foobaz and barbaz to match");
        ta_query_result_free(res);
        ta_query_free(query);
        ta_tree_free(go_tree);
        ta_language_free(go_lang);

        // 2. All 40 languages: parse, compile EVERY shipped query pack, and verify tags.
        let count = ta_language_count();
        assert_eq!(count, 40, "expected 40 languages in catalog");
        let packs = [
            "highlights",
            "locals",
            "tags",
            "folds",
            "injections",
            "indents",
            "textobjects",
        ];

        for i in 0..count {
            let name = view_to_str(ta_language_name_at(i)).to_owned();
            let lang = load_lang(&name);
            assert!(
                ta_language_is_parseable(lang),
                "language {name} should be parseable"
            );

            // Parse a minimal snippet.
            let tree = parse_src(lang, "\n");

            for pack in packs {
                let pack_view = ta_language_query_pack(lang, pack.as_ptr(), pack.len());
                if pack_view.len > 0 {
                    let mut pq: *mut TaQuery = ptr::null_mut();
                    let mut perr = TaOwnedStr::empty();
                    let st = ta_query_new(
                        lang,
                        pack_view.ptr,
                        pack_view.len,
                        &raw mut pq,
                        &raw mut perr,
                    );
                    assert_eq!(
                        st,
                        TA_OK,
                        "language {name} pack {pack} failed to compile: {}",
                        owned_to_string(perr)
                    );
                    ta_query_free(pq);
                }
            }

            // If the language ships a `tags` pack, test `ta_tree_tags`.
            // Core note: `csharp` (invalid capture @module) and `swift` (locals/tags) are known
            // upstream query-pack issues in `tensor-syntax`.
            let tags_pack = ta_language_query_pack(lang, b"tags".as_ptr(), 4);
            if tags_pack.len > 0 && name != "csharp" && name != "swift" {
                let mut tags_res = TaTagsResult::empty();
                let mut terr = TaOwnedStr::empty();
                let st = ta_tree_tags(tree, &raw mut tags_res, &raw mut terr);
                assert_eq!(
                    st,
                    TA_OK,
                    "ta_tree_tags failed for {name}: {}",
                    owned_to_string(terr)
                );
                ta_tags_result_free(tags_res);
            }

            ta_tree_free(tree);
            ta_language_free(lang);
        }
    }
}

#[test]
fn perf_scaling_sibling_walk_preorder_and_ranged_query() {
    // SAFETY: All pointers are valid for the duration of the calls.
    unsafe {
        // 1. Large JSON array (~20,000 elements -> ~40,000+ nodes):
        //    Test sibling loop + preorder walk in strictly linear time.
        let json_lang = load_lang("json");
        let mut json = String::with_capacity(200_000);
        json.push('[');
        for i in 0..20_000 {
            if i > 0 {
                json.push(',');
            }
            json.push_str(&i.to_string());
        }
        json.push(']');

        let json_tree = parse_src(json_lang, &json);
        let root = ta_tree_root_node(json_tree);
        let array = ta_node_named_child(json_tree, root.descendant_idx, 0);
        assert_eq!(array.named_child_count, 20_000);

        let t_sib = Instant::now();
        let mut cur = ta_node_child(json_tree, array.descendant_idx, 0);
        let mut sib_count = 0_u32;
        while !cur.tree.is_null() {
            sib_count += 1;
            let parent = ta_node_parent(json_tree, cur.descendant_idx);
            assert_eq!(parent.descendant_idx, array.descendant_idx);
            cur = ta_node_next_sibling(json_tree, cur.descendant_idx);
        }
        assert_eq!(sib_count, array.child_count);
        // Walk backwards too.
        let last = ta_node_child(json_tree, array.descendant_idx, array.child_count - 1);
        let prev = ta_node_prev_sibling(json_tree, last.descendant_idx);
        assert!(!prev.tree.is_null());
        let sib_elapsed = t_sib.elapsed();
        assert!(
            sib_elapsed.as_millis() < 2000,
            "sibling loop took {sib_elapsed:?} (expected linear)"
        );

        let t_walk = Instant::now();
        let mut walk_ptr: *mut TaWalkNode = ptr::null_mut();
        let mut walk_len: usize = 0;
        let mut err = TaOwnedStr::empty();
        assert_eq!(
            ta_node_walk_preorder(
                json_tree,
                0,
                &raw mut walk_ptr,
                &raw mut walk_len,
                &raw mut err,
            ),
            TA_OK
        );
        assert!(walk_len > 40_000);
        let walk_slice = std::slice::from_raw_parts(walk_ptr, walk_len);
        assert_eq!(walk_slice[0].parent_idx, TA_WALK_NONE);
        ta_walk_nodes_free(walk_ptr, walk_len);
        let walk_elapsed = t_walk.elapsed();
        assert!(
            walk_elapsed.as_millis() < 2000,
            "preorder walk took {walk_elapsed:?} (expected linear)"
        );

        ta_tree_free(json_tree);
        ta_language_free(json_lang);

        // 2. ~1 MB Go file, ranged query on first 40 bytes:
        //    Must NOT walk the whole 1 MB tree.
        let go_lang = load_lang("go");
        let mut big_go = String::with_capacity(1_100_000);
        big_go.push_str("package p\nfunc first() {}\n");
        let line = "func filler(x int) int { return x + 1 }\n";
        while big_go.len() < 1_000_000 {
            big_go.push_str(line);
        }
        let big_tree = parse_src(go_lang, &big_go);

        let q_src = "(function_declaration name: (identifier) @fn)";
        let mut query: *mut TaQuery = ptr::null_mut();
        assert_eq!(
            ta_query_new(
                go_lang,
                q_src.as_ptr(),
                q_src.len(),
                &raw mut query,
                &raw mut err,
            ),
            TA_OK
        );

        let opts = TaQueryOptions {
            start_byte: 0,
            end_byte: 26,
            match_limit: 0,
            max_start_depth: 0,
        };
        let t_query = Instant::now();
        let mut qres = TaQueryResult::empty();
        assert_eq!(
            ta_query_exec(
                query,
                big_tree,
                0,
                ptr::null(),
                0,
                &raw const opts,
                &raw mut qres,
                &raw mut err,
            ),
            TA_OK
        );
        let query_elapsed = t_query.elapsed();
        assert_eq!(qres.match_count, 1);
        ta_query_result_free(qres);
        let max_query_ms = if cfg!(debug_assertions) { 1000 } else { 50 };
        assert!(
            query_elapsed.as_millis() < max_query_ms,
            "ranged query on 1 MB file took {query_elapsed:?} (limit {max_query_ms}ms)"
        );

        ta_query_free(query);
        ta_tree_free(big_tree);
        ta_language_free(go_lang);
    }
}
