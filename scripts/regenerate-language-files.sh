#!/bin/sh
# Regenerate every shipped language file from `grammars/` data.
#
# The catalog is the authority: one row per language
# (`crates/tensor-syntax/catalog.tsv`), the build script refuses a file
# without a row and a row without a file. For each row this script
#
#   1. compiles `grammars/<grammar dir>` (grammar.json + optional scanner.json,
#      query packs from the grammar or its pin directory) into a raw image under
#      the target directory,
#   2. validates that raw image by loading it through the runtime loader,
#   3. compresses it deterministically (`gzip -9 -n`: no timestamp, no original
#      name) and replaces `src/languages/<name>.tlang.gz` atomically,
#   4. replaces the row's receipt in `src/languages/receipts.tsv`: the recipe key
#      and key inputs (grammar, scanner, query packs) the image was built from
#      and its raw SHA-256, printed by the `language_receipts` example; the build
#      script refuses an image whose receipt no longer matches its recipe,
#   5. records raw/compressed SHA-256 and sizes in `target/langfile/manifest.tsv`
#      (a complete catalog run only; a named-row run writes
#      `target/langfile/manifest.partial.tsv` and leaves the full manifest alone).
#
# A refusal leaves the previous image in place and exits non-zero. One compiler
# invocation runs at a time: this serializes heavy grammar compilation. The
# target budget (`TENSORAST_TARGET_LIMIT_GIB`, default 12) is checked before the
# first compile and after the last one; an exceeded budget exits 3.
#
#   sh scripts/regenerate-language-files.sh              # every catalog row
#   sh scripts/regenerate-language-files.sh rust python   # named rows only
#   sh scripts/regenerate-language-files.sh --stage-images # step 3 writes to
#       target/langfile/staged instead of src/languages (used by
#       scripts/check_language_files.sh); must be the first argument
#
# `gzip` bytes are only reproducible on the same gzip implementation: compare
# the raw SHA-256 column (host-independent) when regenerating on another host.
#
# TENSOR_ENGINE_COMPILE_SECS (default 1800) is the offline build allowance;
# the dump writer also scales charged-work limits for offline builds (see
# crates/tensor-engine/examples/dump.rs). Neither is a public-default limit claim.
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"

catalog=crates/tensor-syntax/catalog.tsv
languages=crates/tensor-syntax/src/languages
for path in "$catalog" "$languages"; do
    [ -e "$path" ] || {
        printf 'not the TensorAST checkout (missing %s)\n' "$path" >&2
        exit 2
    }
done

# Tab-separated rows: name, tier, grammar_dir, ...
rows=$(awk -F '\t' '
    { sub(/\r$/, "") }
    /^($|#)/ { next }
    NF != 7 { printf "catalog.tsv:%d: expected 7 columns, found %d\n", NR, NF > "/dev/stderr"; exit 2 }
    { print $1, $2, $3 }
' "$catalog")
count=$(printf '%s\n' "$rows" | awk 'NF == 3 { n++ } END { print n + 0 }')
expected_count=$(printf '%s\n' "$rows" | awk 'NF == 3 && $2 != "extended" { n++ } END { print n + 0 }')
# The catalog and the recipes are the same list: one row and one recipe per
# shipped image, so neither is a constant to edit when a language is added.
recipes=$(ls recipes/*.recipe 2>/dev/null | wc -l | tr -d ' ')
if [ "$count" -eq 0 ] || [ "$count" -ne "$recipes" ]; then
    printf 'catalog rows: parsed %s, recipes %s (row syntax or recipe list changed?)\n' \
        "$count" "$recipes" >&2
    exit 2
fi

unset RUSTUP_TOOLCHAIN RUSTC
toolchain=$(awk -F '"' '
    $1 ~ /^[[:space:]]*channel[[:space:]]*=[[:space:]]*$/ &&
    $2 ~ /^(stable|[0-9]+[.][0-9]+[.][0-9]+)$/ { value = $2; count++ }
    END { if (count != 1) exit 2; print value }
' rust-toolchain.toml) || {
    printf 'rust-toolchain.toml must name one quoted release channel\n' >&2
    exit 2
}

target=${CARGO_TARGET_DIR:-$root/target}
case "$target" in /*) ;; *) target="$root/$target" ;; esac
limit="${TENSORAST_TARGET_LIMIT_GIB:-12}"
case "$limit" in
    ""|*[!0-9]*|0*) printf 'target limit must be an integer from 1 to 1024 GiB\n' >&2; exit 2 ;;
esac
if [ "${#limit}" -gt 4 ] || [ "$limit" -gt 1024 ]; then
    printf 'target limit must be an integer from 1 to 1024 GiB\n' >&2
    exit 2
fi
check_storage() {
    used_kib=0
    if [ -e "$target" ]; then
        usage=$(du -skL "$target")
        used_kib=${usage%%[!0-9]*}
    fi
    printf 'target=%s used_kib=%s limit_gib=%s\n' "$target" "$used_kib" "$limit"
    if [ "$used_kib" -gt "$((limit * 1024 * 1024))" ]; then
        printf 'target budget exceeded; preview and approve cache cleanup first\n' >&2
        exit 3
    fi
}
check_storage
images="$target/langfile"
mkdir -p "$images"
if [ "${1:-}" = "--stage-images" ]; then
    # Verification compares the fresh manifest, never files left by an
    # earlier run or a partially completed write to the checkout.
    case "${TENSORAST_CHECK_ID:-}" in
        '') images="$images/staged" ;;
        *[!a-zA-Z0-9._-]*|.|..) exit 2 ;;
        *) images="$images/staged/$TENSORAST_CHECK_ID" ;;
    esac
    languages="$images"
    mkdir -p "$languages"
    shift
fi
manifest="$images/manifest.tsv"
run_tmp=$(mktemp -d "$images/run.XXXXXXXX")
manifest_tmp="$run_tmp/manifest.tsv"
packed_tmp=
receipts_tmp=
cleanup() {
    for path in "$packed_tmp" "$receipts_tmp"; do
        [ -n "$path" ] && [ -e "$path" ] && unlink "$path" || true
    done
    if [ -n "$run_tmp" ] && [ -d "$run_tmp" ]; then
        find "$run_tmp" -type f -exec unlink {} \;
        rmdir "$run_tmp"
    fi
}
trap cleanup EXIT

export CARGO_TARGET_DIR="$target" RUSTUP_TOOLCHAIN="$toolchain" RCH_ENABLED=false
export TENSOR_ENGINE_COMPILE_SECS="${TENSOR_ENGINE_COMPILE_SECS:-1800}"

printf 'toolchain=%s target=%s images=%s\n' "$toolchain" "$target" "$images"
# For data-only rebuilds the caller can supply the already built writer and
# receipt printer.
if [ -n "${TENSORAST_DUMP:-}" ]; then
    dump=$TENSORAST_DUMP
else
    rustup run "$toolchain" cargo build --release -p tensor-engine --features compiler \
        --example dump --locked
    dump="$target/release/examples/dump"
fi
if [ -n "${TENSORAST_RECEIPTS:-}" ]; then
    receipt=$TENSORAST_RECEIPTS
else
    rustup run "$toolchain" cargo build --release -p tensor-syntax \
        --example language_receipts --locked
    receipt="$target/release/examples/language_receipts"
fi
for tool in "$dump" "$receipt"; do
    [ -x "$tool" ] || {
        printf 'tool not built at %s\n' "$tool" >&2
        exit 2
    }
done
receipts="$languages/receipts.tsv"
receipts_header='# name, field, sha256 (tab-separated): written by scripts/regenerate-language-files.sh'

# Replace the receipt rows of the catalog rows named in $1 (a file of names)
# using new rows from $2. Never pipe awk/cat into sort, so read errors fail.
write_receipts() {
    merged="$run_tmp/receipts.merged"
    : >"$merged"
    if [ -e "$receipts" ]; then
        # The full-run prune passes an empty list when no names were retired.
        awk -F '\t' 'FILENAME == ARGV[1] { drop[$1] = 1; next } !/^#/ && !($1 in drop)' \
            "$1" "$receipts" >"$merged"
    fi
    cat "$2" >>"$merged"
    receipts_tmp=$(mktemp "$languages/.receipts.tsv.XXXXXXXX")
    printf '%s\n' "$receipts_header" >"$receipts_tmp"
    LC_ALL=C sort "$merged" >>"$receipts_tmp"
    mv "$receipts_tmp" "$receipts"
    receipts_tmp=
}

sha256() {
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d' ' -f1
    else
        sha256sum "$1" | cut -d' ' -f1
    fi
}

selected=${*:-}
rows_file="$run_tmp/rows.txt"
receipt_rows="$run_tmp/receipt.tsv"
receipt_names="$run_tmp/receipt.names"
printf '%s\n' "$rows" >"$rows_file"
: >"$manifest_tmp"
if [ -n "$selected" ]; then
    for want in $selected; do
        awk -v want="$want" '$1 == want { found = 1 } END { exit !found }' \
            "$rows_file" || {
            printf '%s: not a catalog row name\n' "$want" >&2
            exit 2
        }
    done
fi
while read -r name tier grammar; do
    [ -n "$name" ] || continue
    if [ -n "$selected" ]; then
        match=0
        for want in $selected; do
            [ "$want" = "$name" ] && match=1
        done
        [ "$match" -eq 1 ] || continue
    elif [ "$tier" = "extended" ]; then
        continue
    fi
    [ -f "grammars/$grammar/grammar.json" ] || {
        printf '%s: grammars/%s/grammar.json is absent\n' "$name" "$grammar" >&2
        exit 1
    }
    raw="$images/$name.tlang"
    inputs="$run_tmp/$name.inputs.tsv"
    printf 'compile name=%s grammar=%s\n' "$name" "$grammar"
    "$dump" --inputs-out "$inputs" "$grammar" /dev/null "$raw" >/dev/null
    # Validation: the loader must accept what was just written, before embedding.
    "$dump" "$raw" /dev/null >/dev/null
    packed="$languages/$name.tlang.gz"
    "$receipt" --compiled-inputs "$inputs" "$images" "recipes/$name.recipe" >"$receipt_rows"
    packed_tmp=$(mktemp "$languages/.$name.tlang.gz.XXXXXXXX")
    gzip -9 -n -c "$raw" >"$packed_tmp"
    mv "$packed_tmp" "$packed"
    packed_tmp=
    printf '%s\n' "$name" >"$receipt_names"
    write_receipts "$receipt_names" "$receipt_rows"
    printf '%s\t%s\t%s\t%s\t%s\t%s\n' \
        "$name" "$grammar" \
        "$(sha256 "$raw")" \
        "$(sha256 "$packed")" \
        "$(wc -c <"$raw" | tr -d ' ')" \
        "$(wc -c <"$packed" | tr -d ' ')" >>"$manifest_tmp"
done <"$rows_file"

kept=$(wc -l <"$manifest_tmp" | tr -d ' ')
if [ -z "$selected" ]; then
    [ "$kept" -eq "$expected_count" ] || {
        printf 'wrote %s images, expected %s\n' "$kept" "$expected_count" >&2
        exit 1
    }
    mv "$manifest_tmp" "$manifest"
    printf 'manifest=%s rows=%s\n' "$manifest" "$kept"
    : >"$receipt_rows"
    awk -F '\t' 'NR == FNR { keep[$1] = 1; next } !/^#/ && !($1 in keep) { print $1 }' \
        "$manifest" "$receipts" >"$run_tmp/receipt.stale"
    sort -u "$run_tmp/receipt.stale" >"$receipt_names"
    write_receipts "$receipt_names" "$receipt_rows"
    printf 'receipts=%s rows=%s\n' "$receipts" "$(grep -vc '^#' "$receipts")"
else
    partial="$images/manifest.partial.tsv"
    mv "$manifest_tmp" "$partial"
    printf 'manifest=%s rows=%s (named rows only; %s is the full-run record)\n' \
        "$partial" "$kept" "$manifest"
fi
check_storage
printf 'the gzip images are the record; compare each digest against the recorded\n'
printf 'pre-regeneration table (git diff is empty when src/languages is untracked)\n'
printf 'then: cargo test -p tensor-engine --features compiler --test langfile --test engine --locked --release -- --ignored roster_\n'
printf 'then: cargo test -p tensor-syntax --test roster --locked --release\n'
