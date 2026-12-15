#!/bin/sh
# Check that every shipped language file still matches what `grammars/` builds.
#
# The `.tlang.gz` images in `crates/tensor-syntax/src/languages` are generated
# artifacts. A compiler change or a grammar edit without a regeneration leaves
# them describing an older build, and nothing else in CI notices. This script
#
#   1. records the SHA-256 of each shipped image after `gzip -dc` (the raw
#      bytes, which are host-independent unlike gzip output),
#   2. runs `scripts/regenerate-language-files.sh` on every catalog row,
#   3. compares each recorded digest with the raw SHA-256 column of the new
#      `target/langfile/manifest.tsv`,
#   4. restores the shipped `.tlang.gz` files so the checkout is unchanged.
#
# Exit 1 names every image that differs; run the regeneration script and
# commit the result to fix it.
#
#   sh scripts/check_language_files.sh
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"

languages=crates/tensor-syntax/src/languages
target=${CARGO_TARGET_DIR:-$root/target}
case "$target" in /*) ;; *) target="$root/$target" ;; esac

sha256() {
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 | cut -d' ' -f1
    else
        sha256sum | cut -d' ' -f1
    fi
}

saved=$(mktemp -d)
trap 'cp "$saved"/*.tlang.gz "$languages"/ 2>/dev/null || true; rm -rf "$saved"' EXIT
cp "$languages"/*.tlang.gz "$saved"/

shipped="$saved/shipped.tsv"
: >"$shipped"
for packed in "$saved"/*.tlang.gz; do
    name=$(basename "$packed" .tlang.gz)
    printf '%s\t%s\n' "$name" "$(gzip -dc "$packed" | sha256)" >>"$shipped"
done

sh scripts/regenerate-language-files.sh

manifest="$target/langfile/manifest.tsv"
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
