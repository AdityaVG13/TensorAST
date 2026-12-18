#!/bin/sh
# Check that the build script refuses a stale shipped language file and that
# receipt generation fails closed on mismatched inputs or unreadable receipts.
#
# Copies the checkout's sources, recipes, grammars and shipped language files to
# a temporary directory and runs `cargo check -p tensor-syntax --features
# lang-<name>` there once per case:
#
#   untouched tree                               builds
#   crate version bumped (0.1.0 -> 0.1.99)       builds (receipt key omits version)
#   bundled scanner edited, recipe line updated  refuses: names <name>, `scanner`
#   bundled scanner edited, recipe NOT updated   refuses (grammars/ check)
#   unlisted query file added under queries/     refuses (grammars/ check)
#   bundled query pack edited, recipe updated    refuses: names <name>, `query <pack>`
#   per-input receipt row corrupted, key kept    refuses (inconsistent receipt rows)
#   image payload changed, receipt kept          refuses: names the raw SHA-256
#   receipts.tsv removed from src/languages      refuses
#   TENSORAST_LANG_DIR with <name>.tlang.gz only builds (header check alone)
#   override dir with invalid UTF-8 receipts     refuses
#   TENSORAST_LANG_DIR with <store key>.tlang    builds (keyed by construction)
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
cleanup() {
    find "$work" -type f -exec chmod u+w {} + 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

# Exercise full regeneration with no retired names, and fail-closed write_receipts
# on unreadable existing receipts, without compiling grammars.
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
    cat >dump <<'EOF'
#!/bin/sh
if [ "${1:-}" = "--inputs-out" ]; then
    : >"$2"
    shift 2
fi
if [ "$#" -eq 3 ]; then
    printf a >"$3"
else
    test -s "$1"
fi
EOF
    cat >receipt <<'EOF'
#!/bin/sh
if [ "${1:-}" = "--compiled-inputs" ]; then
    test -f "$2"
    shift 2
fi
cat expected
EOF
    chmod +x dump receipt
    TENSORAST_DUMP="$PWD/dump" TENSORAST_RECEIPTS="$PWD/receipt" CARGO_TARGET_DIR="$PWD/target" \
        sh scripts/regenerate-language-files.sh >/dev/null
    sed '/^#/d' "$src/languages/receipts.tsv" >actual
    diff -u expected actual
    printf 'ok    %-52s\n' "full regeneration preserves receipts when no rows retire"

    if [ "$(id -u)" -ne 0 ]; then
        printf '# header\nb\tkey\t%064d\n' 2 >"$src/languages/receipts.tsv"
        chmod 000 "$src/languages/receipts.tsv"
        if TENSORAST_DUMP="$PWD/dump" TENSORAST_RECEIPTS="$PWD/receipt" CARGO_TARGET_DIR="$PWD/target" \
            sh scripts/regenerate-language-files.sh a >/dev/null 2>&1; then
            chmod 600 "$src/languages/receipts.tsv"
            printf 'FAIL  unreadable receipts.tsv should fail regeneration\n' >&2
            exit 1
        fi
        chmod 600 "$src/languages/receipts.tsv"
        grep -q '^b	key	' "$src/languages/receipts.tsv"
        printf 'ok    %-52s\n' "unreadable receipts.tsv fails closed and keeps rows"
    fi
)

# Verify language_receipts --compiled-inputs rejects mismatched input digests.
receipt_bin="${CARGO_TARGET_DIR:-$root/target}/release/examples/language_receipts"
if [ ! -x "$receipt_bin" ]; then
    "$cargo" build --release -p tensor-syntax --example language_receipts --locked >/dev/null
fi
(
    mkdir -p "$work/printer"
    gzip -dc "crates/tensor-syntax/src/languages/$name.tlang.gz" >"$work/printer/$name.tlang"
    img_sha=$(sha256 "$work/printer/$name.tlang")
    printf 'abi\t0\nversion\tnone\nimage\t%s\ngrammar\t%064d\n' "$img_sha" 0 >"$work/printer/bad.inputs"
    if "$receipt_bin" --compiled-inputs "$work/printer/bad.inputs" "$work/printer" "recipes/$name.recipe" \
        >"$work/printer/out" 2>"$work/printer/err"; then
        printf 'FAIL  language_receipts accepted mismatched --compiled-inputs\n' >&2
        exit 1
    fi
    printf 'ok    %-52s\n' "language_receipts refuses mismatched compiled inputs"
)

copy="$work/checkout"
mkdir -p "$copy" "$work/store" "$work/override"
tar_items="Cargo.toml Cargo.lock rust-toolchain.toml crates recipes grammars"
[ -d .cargo ] && tar_items="$tar_items .cargo"
# shellcheck disable=SC2086
tar -cf - $tar_items | (cd "$copy" && tar -xf -)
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

set_sha() {
    awk -v role="$1" -v pack="$2" -v sha="$3" '
        $1 == "file" && $2 == role && (pack == "" || $3 == pack) { $NF = sha }
        { print }
    ' "$recipe_saved" >"$copy/recipes/$name.recipe"
}

recipe_saved="$work/recipe.saved"
cp "$copy/recipes/$name.recipe" "$recipe_saved"
(cd "$copy" && tar -cf "$work/manifests.tar" Cargo.toml Cargo.lock crates/*/Cargo.toml)

expect "untouched tree" builds

# Simulate a workspace version bump (0.1.0 -> 0.1.99) including exact sibling pins.
for mf in "$copy/Cargo.toml" "$copy"/crates/*/Cargo.toml; do
    sed -e 's/^version = "0\.1\.0"/version = "0.1.99"/' \
        -e 's/version = "=0\.1\.0"/version = "=0.1.99"/g' "$mf" >"$mf.tmp"
    mv "$mf.tmp" "$mf"
done
expect "workspace crate version bump (0.1.99)" builds
(cd "$copy" && tar -xf "$work/manifests.tar")

edited="$copy/grammars/$grammar/$scanner"
cp "$edited" "$work/scanner.saved"
printf '\n' >>"$edited"
expect "scanner @$scanner edited, recipe untouched" refuses
set_sha scanner "" "$(sha256 "$edited")"
needle="$name.tlang.gz is stale: recipes/$name.recipe changed scanner @$scanner since"
expect "scanner @$scanner edited, recipe updated" refuses
cp "$work/scanner.saved" "$edited"
cp "$recipe_saved" "$copy/recipes/$name.recipe"

extra="$copy/grammars/$grammar/queries/extra_unlisted.scm"
printf '; unlisted\n' >"$extra"
needle="unlisted query extra_unlisted"
expect "unlisted query file added under grammars/" refuses
rm "$extra"

edited="$copy/grammars/$grammar/queries/$query"
cp "$edited" "$work/query.saved"
printf '; edited\n' >>"$edited"
set_sha query "$pack" "$(sha256 "$edited")"
needle="$name.tlang.gz is stale: recipes/$name.recipe changed query $pack @$query since"
expect "query $pack @$query edited" refuses
cp "$work/query.saved" "$edited"
cp "$recipe_saved" "$copy/recipes/$name.recipe"

receipts_saved="$work/receipts.saved.orig"
cp "$languages/receipts.tsv" "$receipts_saved"
awk -F '\t' -v OFS='\t' -v name="$name" '
    $1 == name && $2 == "scanner" { $3 = sprintf("%064d", 0) }
    { print }
' "$receipts_saved" >"$languages/receipts.tsv"
needle="inconsistent receipt rows for $name"
expect "corrupted per-input row with matching key" refuses
cp "$receipts_saved" "$languages/receipts.tsv"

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

key=$("$receipt_bin" --store-key "$copy/recipes/$name.recipe")
cp "$work/raw.tlang" "$work/override/$key.tlang"
expect "override dir with <store key>.tlang" builds TENSORAST_LANG_DIR="$work/override"

expect "untouched tree again" builds

[ "$failures" -eq 0 ] || {
    printf '%s case(s) failed\n' "$failures" >&2
    exit 1
}
printf 'all cases passed for %s\n' "$name"
