#!/bin/sh
# Check that every shipped language file still matches what `grammars/` builds.
#
# The `.tlang.gz` images in `crates/tensor-syntax/src/languages` are generated
# artifacts. A compiler change or a grammar edit without a regeneration leaves
# them describing an older build, and nothing else in CI notices. This script
#
#   1. records the SHA-256 of each shipped image after `gzip -dc` (the raw
#      bytes, which are host-independent unlike gzip output),
#   2. rebuilds every catalog row under `target/langfile/staged` without
#      replacing or adding any files in the checkout's language directory,
#   3. compares each recorded digest with the raw SHA-256 column of the new
#      manifest in the same private staging directory.
#
# Exit 1 names every image that differs; run the regeneration script and
# commit the result to fix it.
#
#   sh scripts/check_language_files.sh
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"

if [ -n "${TENSORAST_DUMP:-}" ]; then
    printf 'unset TENSORAST_DUMP: verification requires a fresh writer from this checkout\n' >&2
    exit 2
fi

languages=crates/tensor-syntax/src/languages
target=${CARGO_TARGET_DIR:-$root/target}
case "$target" in /*) ;; *) target="$root/$target" ;; esac

sha256() {
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256
    else
        sha256sum
    fi
}

mkdir -p "$target/langfile/staged"
stage=$(mktemp -d "$target/langfile/staged/check.XXXXXXXX")
cleanup() {
    find "$stage" -type f -exec unlink {} \;
    rmdir "$stage"
}
trap cleanup EXIT
shipped="$stage/shipped.tsv"
: >"$shipped"
for packed in "$languages"/*.tlang.gz; do
    [ -f "$packed" ] || { printf 'no shipped language files\n' >&2; exit 1; }
    name=$(basename "$packed" .tlang.gz)
    # A bad trailer can yield the complete payload. A POSIX pipeline
    # reports the hash program's exit status, not gzip's.
    gzip -t "$packed" || exit 1
    digest=$(gzip -dc "$packed" | sha256)
    printf '%s\t%s\n' "$name" "${digest%% *}" >>"$shipped"
done

TENSORAST_CHECK_ID=${stage##*/} sh scripts/regenerate-language-files.sh --stage-images

manifest="$stage/manifest.tsv"
[ -f "$manifest" ] || {
    printf 'regeneration wrote no manifest at %s\n' "$manifest" >&2
    exit 2
}
# manifest.tsv: name, grammar dir, raw sha256, gzip sha256, raw size, gzip size.
awk -F '\t' '
    NR == FNR { built[$1] = $3; next }
    {
        if (!($1 in built)) { printf "%s: shipped but not in the catalog\n", $1; bad++; next }
        if (built[$1] != $2) { printf "%s: shipped %s, rebuilt %s\n", $1, $2, built[$1]; bad++ }
        seen[$1] = 1
    }
    END {
        for (name in built) if (!(name in seen)) { printf "%s: in the catalog but not shipped\n", name; bad++ }
        if (bad) { printf "%d language file(s) differ from a fresh build; run scripts/regenerate-language-files.sh\n", bad; exit 1 }
        printf "all %d language files match a fresh build\n", FNR
    }
' "$manifest" "$shipped"

[ -f "$stage/receipts.tsv" ] || {
    printf 'regeneration wrote no receipts at %s\n' "$stage/receipts.tsv" >&2
    exit 2
}
diff -u "$languages/receipts.tsv" "$stage/receipts.tsv" || {
    printf 'receipts.tsv differs from a fresh build; run scripts/regenerate-language-files.sh\n' >&2
    exit 1
}
printf 'receipts.tsv matches a fresh build\n'
