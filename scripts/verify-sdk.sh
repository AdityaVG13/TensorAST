#!/bin/sh
# Qualify an extracted SDK on the native host it is running on.
#
# `scripts/verify-native.sh` runs inside this checkout and cannot qualify an
# installed SDK: it `cd`s to the repository root, uses `.cargo` aliases and its
# `verify-syntax` alias runs the corpus lane of `tests/roster.rs`, which reads
# `grammars/` and `corpora/` that no archive contains. This script is the
# package lane instead: it takes an extraction, refuses anything that still looks
# like the checkout, and runs every advertised contract with `rustup run <pin>`
# (never `mbx`, whose external-SDK preflight is a recorded failure).
#
#   sh scripts/verify-sdk.sh --check SDK_ROOT   # storage and shape only
#   sh scripts/verify-sdk.sh --run   SDK_ROOT   # build, test, run, native module
#
# `--run` fetches the registry dependencies named in the shipped `Cargo.lock`
# first. The package ships recipes, not compiled language files, so the first
# build also installs every language into the store through `tensorast add`,
# which downloads the pinned upstream inputs unless installed already. The store
# is a fresh per-run directory unless `TENSORAST_STORE` names one; a named store
# is kept and labelled, because `add` re-verifies existing files instead of
# fetching them, and a relative path is resolved against the invoking directory
# so the CLI and build scripts share one store. For offline runs, seed a store
# with `tensorast add --all --from <local mirror>` and pass it as
# `TENSORAST_STORE`. `TENSORAST_LANG_DIR` is forced empty so the build resolves
# languages from the store, never from a checkout's `src/languages`. The
# consumer runs twice with a name-colliding built-in image as its second
# argument, so "a supplied file never takes a roster entry's owner" is executed
# rather than assumed.
#
# SDK_ROOT holds `LICENSE NOTICE.md THIRD-PARTY-GRAMMARS.md README.md mini.tlang
# packages/`. Run one target at a time on its native host; never send a Darwin target to a Linux runner.
#
# NOT APPLICABLE in an extraction (the data they read is not shipped):
#   roster: shipped_public_vocabularies_match_frozen_oracle_tables
#   roster: shipped_public_metadata_and_kind_lookups_match_frozen_reference
#   roster: repeated_public_parses_preserve_recovery_tokens
#   roster: shipped_recovery_* (scanner and word context cases)
#   roster: every_roster_corpus_matches_the_frozen_oracle
#   roster: every_shipped_query_pack_compiles_and_is_carried_by_its_language_file
#   roster: every_tags_pack_matches_the_frozen_tags_oracle
# They stay unweakened in the repository lane (prompt 10).
set -eu

# The directory this script was invoked from. A relative `TENSORAST_STORE` is
# resolved against it, so the CLI and every build script agree on one store
# instead of each resolving the same relative path against its own directory.
invoked=$(pwd -P)

if [ "$#" -ne 2 ]; then
    printf 'usage: sh scripts/verify-sdk.sh [--check|--run] SDK_ROOT\n' >&2
    exit 2
fi
mode=$1
case "$mode" in
    --check|--run) ;;
    *) printf 'unknown mode: %s\n' "$mode" >&2; exit 2 ;;
esac

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)
[ -d "$2" ] || {
    printf 'no such directory: %s\n' "$2" >&2
    exit 2
}
sdk=$(CDPATH='' cd -- "$2" && pwd -P)
manifest="$sdk/packages/Cargo.toml"
syntax="$sdk/packages/tensor-syntax-0.1.0"
for path in "$manifest" "$sdk/LICENSE" "$sdk/NOTICE.md" \
    "$sdk/THIRD-PARTY-GRAMMARS.md" "$sdk/mini.tlang" "$syntax/recipes"; do
    [ -e "$path" ] || {
        printf 'not an extracted SDK: %s is absent\n' "$path" >&2
        exit 2
    }
done
for forbidden in .git grammars corpora; do
    [ ! -e "$sdk/$forbidden" ] || {
        printf '%s holds %s; this is not a clean extraction\n' "$sdk" "$forbidden" >&2
        exit 2
    }
done
# Catalog row ids, in roster order, read from the extraction's own manifest.
catalog_ids() {
    awk -F '\t' '
        { sub(/\r$/, "") }
        /^($|#)/ { next }
        NF != 7 { printf "%s:%d: expected 7 columns, found %d\n", FILENAME, NR, NF > "/dev/stderr"; bad = 1; exit 2 }
        { n++; print $1 }
        END { if (!bad && n == 0) { printf "%s: contains no language rows\n", FILENAME > "/dev/stderr"; exit 2 } }
    ' "$1"
}
catalog="$syntax/catalog.tsv"
[ -f "$catalog" ] || {
    printf 'not an extracted SDK: %s is absent\n' "$catalog" >&2
    exit 2
}
recipes=$(find "$syntax/recipes" -maxdepth 1 -name '*.recipe' | wc -l | tr -d ' ')
missing=
ids=$(catalog_ids "$catalog")
check_recipe_file() {
    awk '
        { sub(/\r$/, "") }
        /^[[:space:]]*($|#)/ { next }
        $1 == "source" {
            if (NF != 4 || $2 != "git" || $3 !~ /^[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+$/ || $4 !~ /^[0-9a-f]{40}$/) {
                printf "recipe %s:%d carries non-pinned or forbidden source line: %s\n", FILENAME, NR, $0 > "/dev/stderr"
                bad = 1; exit 1
            }
            n = split($3, seg, "/")
            if (n != 2 || seg[1] == "." || seg[1] == ".." || seg[2] == "." || seg[2] == "..") {
                printf "recipe %s:%d carries unsafe repo segment: %s\n", FILENAME, NR, $3 > "/dev/stderr"
                bad = 1; exit 1
            }
            sources++
            next
        }
        $1 == "file" {
            want = ($2 == "query") ? 5 : 4
            if (NF != want) {
                printf "recipe %s:%d carries malformed file line: %s\n", FILENAME, NR, $0 > "/dev/stderr"
                bad = 1; exit 1
            }
            tok = (want == 5) ? $4 : $3
            if (tok ~ /^@/) {
                bundled = substr(tok, 2)
                if (bundled == "" || bundled ~ /^\./ || bundled ~ /[\/\\?#%[:cntrl:]]/) {
                    printf "recipe %s:%d carries unsafe bundled file name: %s\n", FILENAME, NR, tok > "/dev/stderr"
                    bad = 1; exit 1
                }
                next
            }
            need_source = 1
            if (tok == "" || tok ~ /^\// || tok ~ /[\\?#%[:cntrl:]]/ || tok ~ /(^|\/)\.\.?(\/|$)/ || tok ~ /\/\// || tok ~ /\/$/) {
                printf "recipe %s:%d carries unsafe upstream path: %s\n", FILENAME, NR, tok > "/dev/stderr"
                bad = 1; exit 1
            }
            next
        }
        END {
            if (!bad && need_source && sources == 0) {
                printf "recipe %s has non-bundled files without a pinned source git line\n", FILENAME > "/dev/stderr"
                exit 1
            }
        }
    ' "$1"
}
for id in $ids; do
    rfile="$syntax/recipes/$id.recipe"
    if [ ! -f "$rfile" ]; then
        missing="$missing $id"
        continue
    fi
    check_recipe_file "$rfile" || exit 2
done
[ -z "$missing" ] || {
    printf 'no recipe for catalog row(s):%s\n' "$missing" >&2
    exit 2
}

case "$(uname -s)" in
    Darwin) suffix=dylib ;;
    Linux) suffix=so ;;
    *) printf 'native verification requires macOS or Linux\n' >&2; exit 2 ;;
esac

# One bounded cache per host. Cargo packages normalize source timestamps, so
# two extractions of the same version cannot safely reuse build fingerprints.
if [ "${CARGO_TARGET_DIR+x}" = x ]; then
    target=$CARGO_TARGET_DIR
elif [ "$(uname -s)" = Darwin ]; then
    target="$root/target/sdk"
else
    target="${RCH_TARGET_BASE:-${TMPDIR:-/tmp}}/rch_target_tensor-syntax_test"
fi
case "$target" in /*) ;; *) target="$root/$target" ;; esac
base=$target
case "$base/" in "$sdk/packages/"*) printf 'target must be outside SDK packages\n' >&2; exit 2 ;; esac
if command -v sha256sum >/dev/null 2>&1; then
    set -- sha256sum
else
    set -- shasum -a 256
fi
sums=$(cd "$sdk" && find packages -type d -name target -prune -o -type f -exec "$@" {} +)
key=$(printf '%s\n' "$sums" | LC_ALL=C sort | "$@")
target="$base/sdk-${key%% *}"
export CARGO_TARGET_DIR="$target"
limit="${TENSORAST_TARGET_LIMIT_GIB:-8}"
case "$limit" in
    ""|*[!0-9]*|0*) printf 'target limit must be an integer from 1 to 1024 GiB\n' >&2; exit 2 ;;
esac
if [ "${#limit}" -gt 4 ] || [ "$limit" -gt 1024 ]; then
    printf 'target limit must be an integer from 1 to 1024 GiB\n' >&2
    exit 2
fi

check_storage() {
    used_kib=0
    if [ -e "$base" ]; then
        usage=$(du -skL "$base")
        used_kib=${usage%%[!0-9]*}
    fi
    printf 'target=%s cache_used_kib=%s limit_gib=%s\n' "$target" "$used_kib" "$limit"
    if [ "$used_kib" -gt "$((limit * 1024 * 1024))" ]; then
        printf 'target budget exceeded; preview and approve cache cleanup first\n' >&2
        exit 3
    fi
}
check_storage
if [ "$mode" = --check ]; then
    printf 'sdk=%s manifest=%s recipes=%s\n' "$sdk" "$manifest" "$recipes"
    exit 0
fi

unset RUSTUP_TOOLCHAIN RUSTC
if [ -n "${TENSORAST_TOOLCHAIN:-}" ]; then
    toolchain=$TENSORAST_TOOLCHAIN
elif [ -f "$root/rust-toolchain.toml" ]; then
    toolchain=$(awk -F '"' '
        $1 ~ /^[[:space:]]*channel[[:space:]]*=[[:space:]]*$/ &&
        $2 ~ /^(stable|[0-9]+[.][0-9]+[.][0-9]+)$/ { value = $2; count++ }
        END { if (count != 1) exit 2; print value }
    ' "$root/rust-toolchain.toml") || {
        printf 'rust-toolchain.toml must name one quoted release channel\n' >&2
        exit 2
    }
else
    printf 'no toolchain pin: run beside the checkout or set TENSORAST_TOOLCHAIN=stable\n' >&2
    exit 2
fi
export RUSTUP_TOOLCHAIN="$toolchain" RCH_ENABLED=false
run_cargo() { rustup run "$toolchain" cargo "$@"; }

host=$(rustup run "$toolchain" rustc -vV | awk '$1 == "host:" { print $2 }')
if [ -z "$host" ]; then
    printf 'compiler did not report its native host target\n' >&2
    exit 2
fi
command -v node >/dev/null || {
    printf 'node is required for the native module lane\n' >&2
    exit 2
}
printf 'sdk=%s host=%s toolchain=%s\n' "$sdk" "$host" "$toolchain"
rustup run "$toolchain" rustc -vV | sed -n '1,2p'
rustup run "$toolchain" cargo -V
node -v
uname -srm

# The archive ships `packages/Cargo.lock` but not a registry cache, so a first
# build fetches ordinary dependencies. That is the only step that may use the
# network; parsing, loading and querying never do.
# Cargo discovers config from the invoking directory upward, so an extraction
# that lives under a checkout would otherwise pick up that checkout's
# `.cargo/config.toml` `[env] TENSORAST_LANG_DIR` and embed its `src/languages`
# instead of the store. An explicitly empty value is present in the environment,
# so the config entry (which does not `force`) is skipped, and build.rs treats
# empty as unset.
cd "$sdk"
if [ -n "${TENSORAST_LANG_DIR:-}" ]; then
    printf 'lang_dir=overridden caller=%s (the package lane installs from the shipped recipes)\n' \
        "$TENSORAST_LANG_DIR"
fi
export TENSORAST_LANG_DIR=
# A caller-supplied store is kept and labelled: the documented offline path
# seeds one with `tensorast add --all --from <mirror>`, and `add` re-verifies
# existing files instead of fetching them, so it proves the install only for the
# languages it lacks. A relative path is resolved against the invoking directory
# (see `invoked`), because the CLI and build scripts run from different
# directories and would otherwise create two stores. Otherwise a fresh per-run
# store proves the install from the shipped recipes.
if [ -n "${TENSORAST_STORE:-}" ]; then
    case "$TENSORAST_STORE" in
        /*) store=$TENSORAST_STORE ;;
        *) store="$invoked/$TENSORAST_STORE" ;;
    esac
    installed=0
    if [ -d "$store" ]; then
        installed=$(find "$store" -name '*.tlang' | wc -l | tr -d ' ')
    fi
    if [ "$installed" -eq 0 ]; then
        store_origin="caller (missing: no language file is installed, so every language installs from the shipped recipes)"
    else
        store_origin="caller (existing: installed files are re-verified, not re-fetched; missing ones install from the shipped recipes)"
    fi
else
    mkdir -p "$base" || {
        printf 'cannot create the store root under %s; set TENSORAST_STORE\n' "$base" >&2
        exit 2
    }
    store=$(mktemp -d "$base/sdk-store.XXXXXX")
    store_origin="fresh (this run installs every language from the shipped recipes)"
fi
export TENSORAST_STORE="$store"
printf 'store=%s origin=%s lang_dir=forced-empty\n' "$store" "$store_origin"
printf 'fetch: registry dependencies, then languages (runtime use never touches the network)\n'
run_cargo fetch --manifest-path "$manifest" --locked
langs=all-languages
run_cargo run --manifest-path "$manifest" -p tensor-syntax --features cli --bin tensorast \
    --locked --release -- add --all

# Compiler-free dependency boundary: the runtime build must hold no compiler or
# regex payload. `cargo tree` is the observation, not a build.
run_cargo tree --manifest-path "$manifest" -p tensor-syntax --no-default-features \
    --locked >"$sdk/tree-runtime.txt"
if grep -E 'tensor-json|serde_json|regex-syntax|indexmap' "$sdk/tree-runtime.txt" >/dev/null 2>&1; then
    printf 'compiler-free dependency graph carries the compiler payload\n' >&2
    exit 1
fi
printf 'runtime_deps=%s\n' "$(wc -l <"$sdk/tree-runtime.txt" | tr -d ' ')"

# Default (advertised) surface, every language embedded.
run_cargo test --manifest-path "$manifest" -p tensor-syntax --features "$langs" --test api \
    --locked --release
run_cargo test --manifest-path "$manifest" -p tensor-syntax --features "$langs" \
    --test query_names --locked --release
run_cargo test --manifest-path "$manifest" -p tensor-syntax --features "$langs" --test roster \
    every_shipped_file_loads_with_the_current_wire_format --locked --release
run_cargo test --manifest-path "$manifest" -p tensor-syntax --features "$langs" --test roster \
    every_roster_language_is_shipped_and_selectable --locked --release
run_cargo test --manifest-path "$manifest" -p tensor-syntax --features "$langs" --doc \
    --locked --release
run_cargo run --manifest-path "$manifest" -p tensor-syntax --features "$langs" \
    --example parse_query --locked --release
run_cargo run --manifest-path "$manifest" -p tensor-syntax --features "$langs" --example sexp \
    --locked --release -- "$syntax/src/lib.rs"

# The consumer contract, twice: identical transcripts are the repeatable artifact.
# The second argument is one built-in's shipped image, so a supplied file whose
# display name collides with a roster entry must keep its own owner.
collision=$(run_cargo run --manifest-path "$manifest" -p tensor-syntax --features cli \
    --bin tensorast --locked --release -q -- path json)
run_cargo run --manifest-path "$manifest" -p tensor-syntax --features "$langs" \
    --example consumer --locked --release -- mini.tlang "$collision" \
    >"$sdk/consumer-transcript-1.txt"
run_cargo run --manifest-path "$manifest" -p tensor-syntax --features "$langs" \
    --example consumer --locked --release -- mini.tlang "$collision" \
    >"$sdk/consumer-transcript-2.txt"
cmp "$sdk/consumer-transcript-1.txt" "$sdk/consumer-transcript-2.txt"
grep -q '^collision supplied=json roster_owner=json$' "$sdk/consumer-transcript-1.txt" || {
    printf 'consumer did not exercise the name-colliding supplied artifact\n' >&2
    exit 1
}
cat "$sdk/consumer-transcript-1.txt"

# Compiler-free runtime: the same extraction without the compiler feature.
run_cargo test --manifest-path "$manifest" -p tensor-syntax --test api \
    --no-default-features --features "$langs" --locked --release
run_cargo run --manifest-path "$manifest" -p tensor-syntax --example consumer \
    --no-default-features --features "$langs" --locked --release -- mini.tlang "$collision" \
    >"$sdk/consumer-transcript-runtime.txt"
grep -q '^query skipped=compiler-free$' "$sdk/consumer-transcript-runtime.txt" || {
    printf 'compiler-free consumer ran the compiler-only query section\n' >&2
    exit 1
}
cat "$sdk/consumer-transcript-runtime.txt"

# Core surface: the caller that is not the syntax example.
run_cargo run --manifest-path "$manifest" -p tensor-syntax-package-caller --locked \
    --release -- "$sdk/mini.tlang"
run_cargo test --manifest-path "$manifest" -p tensor-json --locked --release
run_cargo test --manifest-path "$manifest" -p tensor-codemode --test codemode \
    --test core_session --locked --release

# Native module on this host: a cross-compiled library is not proof.
run_cargo build --manifest-path "$manifest" -p tensor-node --locked --release \
    --target "$host"
module="$sdk/tensor-node-$host.node"
cp "$target/$host/release/libtensor_node.$suffix" "$module"
node "$sdk/packages/tensor-node-0.1.0/tests/node_core.js" "$module"

if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$sdk/mini.tlang" "$module" | tee "$sdk/module.sha256"
else
    sha256sum "$sdk/mini.tlang" "$module" | tee "$sdk/module.sha256"
fi
check_storage
printf 'SDK_VERIFICATION_PASS host=%s toolchain=%s sdk=%s\n' "$host" "$toolchain" "$sdk"
