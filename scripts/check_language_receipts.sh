#!/bin/sh
# Check that the build script refuses a stale shipped language file.
#
# Copies the checkout's sources, recipes, grammars and shipped language files to
# a temporary directory and runs `cargo check -p tensor-syntax --features
# lang-<name>` there once per case:
#
#   untouched tree                               builds
#   bundled scanner edited, recipe line updated  refuses: names <name>, `scanner`
#   bundled query pack edited, recipe updated    refuses: names <name>, `query <pack>`
#   image payload changed, receipt kept          refuses: names the raw SHA-256
#   receipts.tsv removed from src/languages      refuses
#   TENSORAST_LANG_DIR with <name>.tlang.gz only builds (header check alone)
#   override dir with invalid UTF-8 receipts      refuses
#   TENSORAST_LANG_DIR with <recipe key>.tlang   builds (keyed by construction)
#
# The recipe update stands in for scripts/generate-recipes.py, which rewrites
# the SHA-256 of an edited `@` file the same way. The store is an empty
# temporary directory and TENSORAST_NO_FETCH is set, so nothing is fetched.
#
#   sh scripts/check_language_receipts.sh          # toml
#   sh scripts/check_language_receipts.sh NAME     # a row with an `@` scanner and `@` query
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"
name=${1:-toml}
cargo=${CARGO:-cargo}

grammar=$(awk -v want="$name" '
    /^[[:space:]]*[A-Z][A-Z0-9_]*[[:space:]]+"[^"]+"[[:space:]]+"[^"]+"/ {
        row = $2
        dir = $3
        gsub(/"/, "", row)
        gsub(/"/, "", dir)
        if (row == want) print dir
    }
' crates/tensor-syntax/src/facade/catalog.rs)
[ -n "$grammar" ] || {
    printf '%s: not a catalog row\n' "$name" >&2
    exit 2
}
scanner=$(awk '$1 == "file" && $2 == "scanner" && $3 ~ /^@/ { print substr($3, 2); exit }' \
    "recipes/$name.recipe")
pack=$(awk '$1 == "file" && $2 == "query" && $4 ~ /^@/ { print $3; exit }' "recipes/$name.recipe")
query=$(awk -v pack="$pack" '$1 == "file" && $2 == "query" && $3 == pack { print substr($4, 2) }' \
    "recipes/$name.recipe")
[ -n "$scanner" ] && [ -f "grammars/$grammar/$scanner" ] &&
    [ -n "$query" ] && [ -f "grammars/$grammar/queries/$query" ] || {
    printf '%s: needs an @ scanner and an @ query pack under grammars/%s\n' "$name" "$grammar" >&2
    exit 2
}

sha256() {
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d' ' -f1
    else
        sha256sum "$1" | cut -d' ' -f1
    fi
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Exercise full regeneration with no retired names, without compiling grammars.
(
    mkdir -p "$work/regenerate"
    cd "$work/regenerate"
    src=crates/tensor-syntax/src
    mkdir -p "$src/facade" "$src/languages" recipes grammars/a scripts
    cp "$root/rust-toolchain.toml" .
    cp "$root/scripts/regenerate-language-files.sh" scripts/
    printf 'A "a" "a"\n' >"$src/facade/catalog.rs"
    : >recipes/a.recipe
    : >grammars/a/grammar.json
    printf 'a\tkey\t%064d\n' 1 >expected
    printf '#!/bin/sh\nif [ "$#" -eq 3 ]; then printf a >"$3"; else test -s "$1"; fi\n' >dump
    printf '#!/bin/sh\ncat expected\n' >receipt
    chmod +x dump receipt
    TENSORAST_DUMP="$PWD/dump" TENSORAST_RECEIPTS="$PWD/receipt" CARGO_TARGET_DIR="$PWD/target" \
        sh scripts/regenerate-language-files.sh >/dev/null
    sed '/^#/d' "$src/languages/receipts.tsv" >actual
    diff -u expected actual
    printf 'ok    full regeneration preserves receipts when no rows retire\n'
)

copy="$work/checkout"
mkdir -p "$copy" "$work/store" "$work/override"
tar -cf - Cargo.toml Cargo.lock rust-toolchain.toml .cargo crates recipes grammars |
    (cd "$copy" && tar -xf -)
languages="$copy/crates/tensor-syntax/src/languages"
log="$work/build.log"
failures=0
needle=

build() {
    (
        cd "$copy"
        env CARGO_TARGET_DIR="$work/target" TENSORAST_STORE="$work/store" TENSORAST_NO_FETCH=1 \
            "$@" "$cargo" check --offline --quiet -p tensor-syntax --features "lang-$name"
    ) >"$log" 2>&1
}

expect() {
    label=$1
    want=$2
    shift 2
    if build "$@"; then
        status=builds
    else
        status=refuses
    fi
    if [ "$status" = "$want" ] && { [ -z "$needle" ] || grep -F -- "$needle" "$log" >/dev/null; }; then
        printf 'ok    %-52s %s\n' "$label" "$status"
        [ -z "$needle" ] || grep -F -- "$needle" "$log" | head -1 | sed 's/^ */      /'
    else
        printf 'FAIL  %-52s %s (wanted %s%s)\n' "$label" "$status" "$want" \
            "${needle:+ with: $needle}"
        grep -F 'error:' "$log" | head -5
        failures=$((failures + 1))
    fi
    needle=
}

# set_sha ROLE PACK SHA256: rewrite the digest of one recipe `file` line.
set_sha() {
    awk -v role="$1" -v pack="$2" -v sha="$3" '
        $1 == "file" && $2 == role && (pack == "" || $3 == pack) { $NF = sha }
        { print }
    ' "$recipe_saved" >"$copy/recipes/$name.recipe"
}

recipe_saved="$work/recipe.saved"
cp "$copy/recipes/$name.recipe" "$recipe_saved"

expect "untouched tree" builds

edited="$copy/grammars/$grammar/$scanner"
cp "$edited" "$work/scanner.saved"
printf '\n' >>"$edited"
set_sha scanner "" "$(sha256 "$edited")"
needle="$name.tlang.gz is stale: recipes/$name.recipe changed scanner @$scanner since"
expect "scanner @$scanner edited" refuses
cp "$work/scanner.saved" "$edited"
cp "$recipe_saved" "$copy/recipes/$name.recipe"

edited="$copy/grammars/$grammar/queries/$query"
cp "$edited" "$work/query.saved"
printf '; edited\n' >>"$edited"
set_sha query "$pack" "$(sha256 "$edited")"
needle="$name.tlang.gz is stale: recipes/$name.recipe changed query $pack @$query since"
expect "query $pack @$query edited" refuses
cp "$work/query.saved" "$edited"
cp "$recipe_saved" "$copy/recipes/$name.recipe"

packed="$languages/$name.tlang.gz"
cp "$packed" "$work/packed.saved"
gzip -dc "$work/packed.saved" >"$work/raw.tlang"
{ cat "$work/raw.tlang"; printf '\0'; } | gzip -9 -n >"$packed"
needle="$name.tlang.gz has raw SHA-256 "
expect "image payload changed, receipt kept" refuses
cp "$work/packed.saved" "$packed"

mv "$languages/receipts.tsv" "$work/receipts.saved"
needle="receipts.tsv: "
expect "receipts.tsv removed" refuses
mv "$work/receipts.saved" "$languages/receipts.tsv"

cp "$packed" "$work/override/$name.tlang.gz"
expect "override dir with $name.tlang.gz, no receipts" builds \
    TENSORAST_LANG_DIR="$work/override"
rm "$work/override/$name.tlang.gz"

mkdir "$work/invalid-receipts"
cp "$packed" "$work/invalid-receipts/$name.tlang.gz"
printf '\377\n' >"$work/invalid-receipts/receipts.tsv"
needle="receipts.tsv: "
expect "override dir with invalid UTF-8 receipts" refuses TENSORAST_LANG_DIR="$work/invalid-receipts"

key=$(awk -F '\t' -v name="$name" '$1 == name && $2 == "key" { print $3 }' "$languages/receipts.tsv")
cp "$work/raw.tlang" "$work/override/$key.tlang"
expect "override dir with <recipe key>.tlang" builds TENSORAST_LANG_DIR="$work/override"

expect "untouched tree again" builds

[ "$failures" -eq 0 ] || {
    printf '%s case(s) failed\n' "$failures" >&2
    exit 1
}
printf 'all cases passed for %s\n' "$name"
