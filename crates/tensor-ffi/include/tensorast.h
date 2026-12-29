#ifndef TENSORAST_H
#define TENSORAST_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* C99 ABI version exposed by this header; compare against ta_abi_version() at startup. */
#define TA_ABI_VERSION 1u

typedef struct TaLanguage TaLanguage;
typedef struct TaParser TaParser;
typedef struct TaTree TaTree;
typedef struct TaQuery TaQuery;
typedef struct TaTagsConfig TaTagsConfig;

typedef int32_t TaStatus;
enum {
    TA_OK                   = 0,
    TA_ERR_NULL_ARG         = 1,
    TA_ERR_INVALID_UTF8     = 2,
    TA_ERR_UNKNOWN_LANGUAGE = 3,
    TA_ERR_LANGUAGE_LOAD    = 4,
    TA_ERR_PARSE_REFUSED    = 5,
    TA_ERR_INVALID_RANGE    = 6,
    TA_ERR_QUERY            = 7,
    TA_ERR_TAGS             = 8,
    TA_ERR_OUT_OF_RANGE     = 9,
    TA_ERR_PANIC            = 10,
    TA_ERR_INVALID_ARG      = 11
};

/*
 * Error output contract (`TaOwnedStr *err_out`):
 * - `err_out` may be NULL if the caller does not need error text.
 * - If non-NULL, the function overwrites `*err_out` without freeing any prior value:
 *   callers MUST call `ta_string_free(*err_out)` before reusing a previously populated slot.
 * - On return, the caller owns `*err_out` and must free it with `ta_string_free`.
 */

/* Borrowed UTF-8 view (NOT NUL-terminated; valid while owning handle is alive, or static). */
typedef struct {
    const uint8_t *ptr;
    size_t len;
} TaStrView;

/* Heap-owned UTF-8 buffer (NOT NUL-terminated; free with ta_string_free). */
typedef struct {
    uint8_t *ptr;
    size_t len;
} TaOwnedStr;

typedef struct {
    uint32_t row;
    uint32_t column;
} TaPoint;

typedef struct {
    uint32_t start_byte;
    uint32_t end_byte;
    TaPoint start_point;
    TaPoint end_point;
} TaRange;

typedef struct {
    uint32_t start_byte;
    uint32_t old_end_byte;
    uint32_t new_end_byte;
    TaPoint start_point;
    TaPoint old_end_point;
    TaPoint new_end_point;
} TaInputEdit;

/* TaNode.flags bitmask */
enum {
    TA_NODE_FLAG_NAMED       = 1 << 0,
    TA_NODE_FLAG_EXTRA       = 1 << 1,
    TA_NODE_FLAG_MISSING     = 1 << 2,
    TA_NODE_FLAG_ERROR       = 1 << 3,
    TA_NODE_FLAG_HAS_ERROR   = 1 << 4,
    TA_NODE_FLAG_HAS_CHANGES = 1 << 5
};

/* POD node snapshot. tree == NULL denotes a null/absent node. */
typedef struct {
    const TaTree *tree;
    uint32_t descendant_idx;
    uint32_t child_count;
    uint32_t named_child_count;
    uint32_t start_byte;
    uint32_t end_byte;
    TaPoint start_point;
    TaPoint end_point;
    uint16_t kind_id;
    uint16_t grammar_id;
    uint8_t flags;
    uint8_t _pad[3];
    const uint8_t *kind_ptr;
    size_t kind_len;
    const uint8_t *field_ptr;
    size_t field_len;
    uint64_t node_id;
} TaNode;

/* Sentinel index in TaWalkNode indicating no parent, child, or sibling. */
#define TA_WALK_NONE UINT32_MAX

/* One node in a flat preorder walk returned by ta_node_walk_preorder. */
typedef struct {
    TaNode node;
    uint32_t parent_idx;
    uint32_t first_child_idx;
    uint32_t next_sibling_idx;
    uint32_t _pad;
} TaWalkNode;

typedef struct {
    /*
     * Byte range filter:
     * - start_byte == 0 && end_byte == 0 => unbounded (full document)
     * - start_byte > 0  && end_byte == 0 => [start_byte, src_len)
     * - start_byte == 0 && end_byte > 0  => [0, end_byte)
     * - start_byte > end_byte (with end_byte > 0) => TA_ERR_INVALID_RANGE
     */
    uint32_t start_byte;
    uint32_t end_byte;
    uint32_t match_limit;     /* 0 => unlimited */
    uint32_t max_start_depth; /* 0 or UINT32_MAX => unlimited (zero-init {0} is valid) */
} TaQueryOptions;

typedef struct {
    TaNode node;
    uint32_t capture_index;
    uint32_t _pad;
} TaQueryCapture;

typedef struct {
    uint32_t pattern_index;
    uint32_t capture_start;
    uint32_t capture_count;
    uint32_t _pad;
} TaQueryMatch;

typedef struct {
    TaQueryMatch *matches;
    size_t match_count;
    TaQueryCapture *captures;
    size_t capture_count;
    bool did_exceed_match_limit;
} TaQueryResult;

/*
 * One extracted code-navigation tag.
 * Note: `start_byte`/`end_byte` cover the whole matched construct, whereas
 * `start_point`/`end_point` cover the `@name` range (matching `tensor-tags`).
 */
typedef struct {
    uint32_t start_byte;
    uint32_t end_byte;
    uint32_t name_start_byte;
    uint32_t name_end_byte;
    uint32_t line_start_byte;
    uint32_t line_end_byte;
    TaPoint start_point;
    TaPoint end_point;
    uint32_t utf16_col_start;
    uint32_t utf16_col_end;
    uint32_t syntax_type_id;
    bool is_definition;
    uint8_t _pad[3];
    uint8_t *syntax_type_ptr;
    size_t syntax_type_len;
    uint8_t *docs_ptr;
    size_t docs_len;
} TaTag;

typedef struct {
    TaTag *tags;
    size_t count;
    bool has_error;
} TaTagsResult;

/* Version & Memory */
uint32_t ta_abi_version(void);
uint32_t ta_language_abi_version(void);
void ta_string_free(TaOwnedStr s);
void ta_ranges_free(TaRange *ptr, size_t len);
/* Internal test hook: unconditionally panics inside catch_unwind and returns TA_ERR_PANIC. */
TaStatus ta_test_trigger_panic(TaOwnedStr *err_out);

/* Language (ta_language_named accepts exact canonical catalog names only, no aliases) */
size_t ta_language_count(void);
TaStrView ta_language_name_at(size_t index);
TaStatus ta_language_named(const uint8_t *name, size_t len, TaLanguage **out, TaOwnedStr *err_out);
TaStatus ta_language_from_path(const uint8_t *path, size_t len, TaLanguage **out, TaOwnedStr *err_out);
TaStatus ta_language_from_source(const uint8_t *src, size_t len, TaLanguage **out, TaOwnedStr *err_out);
TaStatus ta_language_from_bytes(const uint8_t *bytes, size_t len, TaLanguage **out, TaOwnedStr *err_out);
TaStatus ta_language_load_installed(const uint8_t *name, size_t len, TaLanguage **out, TaOwnedStr *err_out);
void ta_language_free(TaLanguage *lang);
TaStrView ta_language_selection_name(const TaLanguage *lang);
TaStrView ta_language_name(const TaLanguage *lang);
uint32_t ta_language_abi_version_of(const TaLanguage *lang);
bool ta_language_is_parseable(const TaLanguage *lang);
TaStrView ta_language_query_pack(const TaLanguage *lang, const uint8_t *pack, size_t pack_len);

/*
 * Parser:
 * - `ta_parser_parse` rejects non-UTF-8 input with TA_ERR_INVALID_UTF8.
 * - Parse timeouts (set via `ta_parser_set_timeout_micros`) return TA_ERR_PARSE_REFUSED.
 */
TaParser *ta_parser_new(void);
void ta_parser_free(TaParser *parser);
TaStatus ta_parser_set_language(TaParser *parser, const TaLanguage *lang, TaOwnedStr *err_out);
void ta_parser_set_timeout_micros(TaParser *parser, uint64_t micros);
TaStatus ta_parser_set_included_ranges(TaParser *parser, const TaRange *ranges, size_t len, TaOwnedStr *err_out);
void ta_parser_reset(TaParser *parser);
TaStatus ta_parser_parse(TaParser *parser, const uint8_t *src, size_t len, const TaTree *old_tree, TaTree **out, TaOwnedStr *err_out);

/*
 * Tree:
 * - `ta_tree_reparse` preserves the `timeout_micros` from the parser that produced `tree`
 *   (and across `ta_tree_clone`). A tree parsed over the whole input is reparsed over all
 *   of `src`, even after an insertion at the start; a tree parsed with restricted ranges
 *   keeps its edited `included_ranges`.
 */
void ta_tree_free(TaTree *tree);
TaTree *ta_tree_clone(const TaTree *tree);
TaNode ta_tree_root_node(const TaTree *tree);
bool ta_tree_has_error(const TaTree *tree);
TaStrView ta_tree_source(const TaTree *tree);
TaLanguage *ta_tree_language(const TaTree *tree);
void ta_tree_edit(TaTree *tree, const TaInputEdit *edit);
TaStatus ta_tree_reparse(const TaTree *tree, const uint8_t *src, size_t len, TaTree **out, TaOwnedStr *err_out);
TaStatus ta_tree_changed_ranges(const TaTree *old_tree, const TaTree *new_tree, TaRange **out_ptr, size_t *out_len, TaOwnedStr *err_out);
TaStatus ta_tree_included_ranges(const TaTree *tree, TaRange **out_ptr, size_t *out_len, TaOwnedStr *err_out);

/* Node Navigation */
TaNode ta_node_child(const TaTree *tree, uint32_t desc_idx, uint32_t child_idx);
TaNode ta_node_named_child(const TaTree *tree, uint32_t desc_idx, uint32_t child_idx);
TaNode ta_node_child_by_field_name(const TaTree *tree, uint32_t desc_idx, const uint8_t *field, size_t field_len);
TaStrView ta_node_field_name_for_child(const TaTree *tree, uint32_t desc_idx, uint32_t child_idx);
TaNode ta_node_parent(const TaTree *tree, uint32_t desc_idx);
TaNode ta_node_next_sibling(const TaTree *tree, uint32_t desc_idx);
TaNode ta_node_prev_sibling(const TaTree *tree, uint32_t desc_idx);
TaNode ta_node_next_named_sibling(const TaTree *tree, uint32_t desc_idx);
TaNode ta_node_prev_named_sibling(const TaTree *tree, uint32_t desc_idx);
/* Half-open [start, end) byte range lookup; start > end returns null; empty range prefers right child. */
TaNode ta_node_descendant_for_byte_range(const TaTree *tree, uint32_t desc_idx, uint32_t start, uint32_t end);
TaNode ta_node_named_descendant_for_byte_range(const TaTree *tree, uint32_t desc_idx, uint32_t start, uint32_t end);
TaOwnedStr ta_node_to_sexp(const TaTree *tree, uint32_t desc_idx);
TaStatus ta_node_walk_preorder(const TaTree *tree, uint32_t root_desc_idx, TaWalkNode **out_ptr, size_t *out_len, TaOwnedStr *err_out);
void ta_walk_nodes_free(TaWalkNode *ptr, size_t len);

/*
 * Query:
 * - `ta_query_exec`: if `src == NULL && len == 0`, uses `tree`'s stored source; otherwise
 *   `src[0..len]` must match `tree`'s stored source bytes or TA_ERR_INVALID_ARG is returned.
 * - `#set!` query properties are not exposed by the C ABI.
 */
TaStatus ta_query_new(const TaLanguage *lang, const uint8_t *src, size_t len, TaQuery **out, TaOwnedStr *err_out);
void ta_query_free(TaQuery *query);
size_t ta_query_pattern_count(const TaQuery *query);
size_t ta_query_capture_count(const TaQuery *query);
TaStrView ta_query_capture_name(const TaQuery *query, uint32_t index);
bool ta_query_capture_index_for_name(const TaQuery *query, const uint8_t *name, size_t len, uint32_t *out_idx);
void ta_query_disable_capture(TaQuery *query, const uint8_t *name, size_t len);
void ta_query_disable_pattern(TaQuery *query, size_t pattern_idx);
TaStatus ta_query_exec(const TaQuery *query, const TaTree *tree, uint32_t root_desc_idx, const uint8_t *src, size_t len, const TaQueryOptions *opts, TaQueryResult *out, TaOwnedStr *err_out);
void ta_query_result_free(TaQueryResult res);

/* Tags */
TaStatus ta_tree_tags(const TaTree *tree, TaTagsResult *out, TaOwnedStr *err_out);
TaStatus ta_tags_config_new(const TaLanguage *lang, const uint8_t *tags_q, size_t tags_len, const uint8_t *locals_q, size_t locals_len, TaTagsConfig **out, TaOwnedStr *err_out);
void ta_tags_config_free(TaTagsConfig *cfg);
TaStatus ta_tags_generate(const TaTagsConfig *cfg, const uint8_t *src, size_t len, TaTagsResult *out, TaOwnedStr *err_out);
void ta_tags_result_free(TaTagsResult res);

#ifdef __cplusplus
}
#endif

#endif /* TENSORAST_H */
