#!/bin/sh
# Assemble the downloadable alpha SDK archive.
#
# Owner route (2026-11-16): no crates.io release, no per-crate registry publish.
# The product ships as one archive attached to a future GitHub alpha release:
# MIT `LICENSE` at the top level, a `cargo package` archive per product crate
# extracted into a self-contained `packages/` workspace, the caller that
# qualifies the core surface, and one caller-supplied language artifact rebuilt
# from `grammars/mini`.
#
#   sh scripts/build-sdk-archive.sh [STAMP]
#
# Everything the archive needs is generated here from this checkout; nothing is
# uploaded, published or installed. `cargo package` verifies every crate by
# building it (no `--no-verify`). Verification resolves the exact-version path
# dependencies through a `[patch.crates-io]` config file because those crates
# are not published anywhere; that patch never reaches the archive.
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"

# Product crates. `tensor-measure` (dev harness) and `tensor-ffi` (unpublished
# C99/cgo binding crate) are excluded; no shipped Rust SDK caller links them.
# Every other workspace member must appear here; the check below fails on drift
# in either direction.
crates='tensor-digest tensor-json tensor-vault tensor-epoch tensor-engine tensor-syntax
tensor-identity tensor-index tensor-relation tensor-receipt tensor-lens
tensor-cache tensor-codemode tensor-node tensor-adapter'
excluded='tensor-measure tensor-ffi'

stamp=${1:-$(date -u +%Y%m%dT%H%M%SZ)}
# Bounded build directory: honour an exported CARGO_TARGET_DIR (RCH convention)
# instead of assuming `<checkout>/target`.
target=${CARGO_TARGET_DIR:-$root/target}
case "$target" in /*) ;; *) target="$root/$target" ;; esac
export CARGO_TARGET_DIR="$target"

out=${TENSORAST_SDK_OUT:-$target/sdk-archive/tensorast-sdk-$stamp}
sdk="$out/sdk"
packages="$sdk/packages"
archive="$out/TensorAST-0.1.0-sdk-$stamp.tar.gz"
mkdir -p "$packages"

# Workspace members must be packaged or explicitly excluded: no silent drift.
workspace_members=$(awk '
    /^[[:space:]]*members[[:space:]]*=[[:space:]]*\[/ { inside = 1 }
    inside { line = $0; gsub(/[][,"]/, " ", line); print line }
    inside && /\]/ { inside = 0 }
' Cargo.toml | tr ' ' '\n' | sed -n 's|^crates/||p' | sort)
for member in $workspace_members; do
    known=0
    for crate in $crates $excluded; do
        [ "$crate" = "$member" ] && known=1
    done
    [ "$known" -eq 1 ] || {
        printf 'workspace member %s is neither packaged nor excluded\n' "$member" >&2
        exit 2
    }
done
for crate in $crates; do
    printf '%s\n' "$workspace_members" | grep -qx "$crate" || {
        printf 'packaged crate %s is not a workspace member\n' "$crate" >&2
        exit 2
    }
done

sha256() {
    [ -f "$1" ] && [ -r "$1" ] || return 1
    if command -v shasum >/dev/null 2>&1; then
        _line=$(shasum -a 256 "$1") || return 1
    else
        _line=$(sha256sum "$1") || return 1
    fi
    _digest=${_line%% *}
    case "$_digest" in
        ""|*[!0-9a-f]*) return 1 ;;
    esac
    [ "${#_digest}" -eq 64 ] || return 1
    printf '%s\n' "$_digest"
}

# Catalog row ids, in roster order. A row without a recipe cannot be installed,
# so the archive's recipe inventory is derived from this list, never remembered.
catalog_ids() {
    awk -F '\t' '
        { sub(/\r$/, "") }
        /^($|#)/ { next }
        NF != 7 { printf "%s:%d: expected 7 columns, found %d\n", FILENAME, NR, NF > "/dev/stderr"; bad = 1; exit 2 }
        { n++; print $1 }
        END { if (!bad && n == 0) { printf "%s: contains no language rows\n", FILENAME > "/dev/stderr"; exit 2 } }
    ' "$1"
}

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

unset RUSTUP_TOOLCHAIN RUSTC
toolchain=$(awk -F '"' '
    $1 ~ /^[[:space:]]*channel[[:space:]]*=[[:space:]]*$/ &&
    $2 ~ /^(stable|[0-9]+[.][0-9]+[.][0-9]+)$/ { value = $2; count++ }
    END { if (count != 1) exit 2; print value }
' rust-toolchain.toml) || {
    printf 'rust-toolchain.toml must name one quoted release channel\n' >&2
    exit 2
}
export RUSTUP_TOOLCHAIN="$toolchain" RCH_ENABLED=false

# `cargo package` refuses a modified tree; the archive must still record exactly
# which checkout state it came from. The content inventory is that record: a
# `git status` path list names no bytes, and a `.git` with no commit makes every
# path untracked, so neither identifies a candidate. Scope is SDK source
# identity: behavior-bearing sources, shipped package inputs (the `.LICENSE`
# texts build.rs turns into `NOTICES` and `third_party_notices()`, the Node
# caller's `node_core.js`), the build scripts, the workspace manifest, the
# lockfile and the toolchain pin. Corpora and observer pins are a separate bind
# in the functional lane and are never folded in here. A real checkout's dirty
# list is kept beside it.
inventory() {
    set -- crates grammars recipes
    if [ -d scripts ]; then
        set -- "$@" scripts
    fi
    list="$out/working-tree-paths.txt"
    : >"$list" || return 1
    for dir in "$@"; do
        find "$dir" -type f \( -name '*.rs' -o -name '*.toml' -o -name '*.json' \
            -o -name '*.scm' -o -name '*.tlang.gz' -o -name '*.tsv' -o -name '*.recipe' \
            -o -name '*.sh' -o -name '*.py' -o -name '*.js' -o -name '*.LICENSE' \) \
            >>"$list" || return 1
    done
    printf '%s\n' Cargo.toml Cargo.lock rust-toolchain.toml >>"$list" || return 1
    LC_ALL=C sort -o "$list" "$list" || return 1
    while IFS= read -r path; do
        digest=$(sha256 "$path") || return 1
        printf '%s  %s\n' "$digest" "$path"
    done <"$list"
}
for path in Cargo.toml Cargo.lock rust-toolchain.toml; do
    [ -f "$path" ] || {
        printf 'missing %s: the source inventory cannot identify this candidate\n' "$path" >&2
        exit 2
    }
done
inventory >"$out/working-tree-inventory.txt.tmp" || {
    printf 'source inventory failed: refusing to record a partial candidate identity\n' >&2
    exit 1
}
mv "$out/working-tree-inventory.txt.tmp" "$out/working-tree-inventory.txt"
inventory_sha=$(sha256 "$out/working-tree-inventory.txt") || {
    printf 'cannot hash the source inventory\n' >&2
    exit 1
}
printf 'inventory sha256=%s files=%s scope=sdk-source\n' \
    "$inventory_sha" "$(wc -l <"$out/working-tree-inventory.txt" | tr -d ' ')" \
    >"$out/working-tree.txt"
# A snapshot built elsewhere carries the checkout's own record; keep it beside
# the inventory this run computed from the bytes it is packaging.
if [ -f "$root/working-tree.txt" ]; then
    cp "$root/working-tree.txt" "$out/working-tree-source.txt"
fi
if git rev-parse --verify HEAD >/dev/null 2>&1; then
    git status --short >"$out/working-tree-dirty.txt"
fi
printf 'toolchain=%s stamp=%s inventory_files=%s\n' \
    "$toolchain" "$stamp" "$(wc -l <"$out/working-tree-inventory.txt" | tr -d ' ')"

# Stage self-contained recipes + `@` authored files outside the checkout (and
# away from symlinked `target/` paths) so `cargo package` builds `recipes/**`
# without duplicating files in the repo or embedding local `/Users/` paths.
stage=$(mktemp -d "${TMPDIR:-/tmp}/tensorast-stage.XXXXXX")
stage=$(CDPATH='' cd -- "$stage" && pwd -P)
trap 'rm -rf "$stage"' EXIT INT TERM
mkdir -p "$stage/crates"
cp "$root/Cargo.toml" "$stage/Cargo.toml"
cp "$root/Cargo.lock" "$stage/Cargo.lock"
for dir in "$root"/crates/*; do
    [ -d "$dir" ] || continue
    name=$(basename "$dir")
    if [ "$name" = tensor-syntax ]; then
        mkdir -p "$stage/crates/tensor-syntax"
        for item in "$dir"/*; do
            base=$(basename "$item")
            [ "$base" = recipes ] && continue
            if [ "$base" = src ]; then
                mkdir -p "$stage/crates/tensor-syntax/src"
                for sub in "$item"/*; do
                    [ "$(basename "$sub")" = languages ] && continue
                    cp -R "$sub" "$stage/crates/tensor-syntax/src/"
                done
            else
                cp -R "$item" "$stage/crates/tensor-syntax/"
            fi
        done
    else
        ln -sfn "$dir" "$stage/crates/$name"
    fi
done
python3 - "$root" "$stage/crates/tensor-syntax/recipes" <<'PY'
import os, shutil, sys
root, dest = sys.argv[1], sys.argv[2]
os.makedirs(dest, exist_ok=True)
rows = {}
with open(os.path.join(root, "crates/tensor-syntax/catalog.tsv"), encoding="utf-8") as fh:
    for lineno, raw in enumerate(fh, 1):
        line = raw.rstrip("\r\n")
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) != 7:
            sys.exit(f"catalog.tsv:{lineno}: expected 7 tab-separated columns, got {len(parts)}")
        rows[parts[0]] = parts[2]
if not rows:
    sys.exit("catalog.tsv contained no language rows")
def is_pin(n):
    return (n.startswith("v") and n[1:2].isdigit()) or (
        len(n) == 40 and all(c in "0123456789abcdefABCDEF" for c in n)
    )
def pack_dir(g):
    own = os.path.join(g, "queries")
    if os.path.isdir(own):
        return own
    for base in (g, os.path.dirname(g)):
        if not os.path.isdir(base):
            continue
        pins = sorted(
            os.path.join(base, e) for e in os.listdir(base)
            if is_pin(e) and not os.path.exists(os.path.join(base, e, "grammar.json"))
            and os.path.isdir(os.path.join(base, e, "queries"))
        )
        if pins:
            return os.path.join(pins[0], "queries")
    return None
recipes_src = os.path.join(root, "recipes")
for name, gdir in sorted(rows.items()):
    rpath = os.path.join(recipes_src, f"{name}.recipe")
    shutil.copyfile(rpath, os.path.join(dest, f"{name}.recipe"))
    gpath = os.path.join(root, "grammars", gdir)
    with open(rpath, encoding="utf-8") as fh:
        for raw in fh:
            words = raw.split()
            if len(words) >= 4 and words[0] == "file":
                path_tok = words[3] if words[1] == "query" else words[2]
                if not path_tok.startswith("@"):
                    continue
                fname = path_tok[1:]
                if words[1] == "query":
                    pdir = pack_dir(gpath)
                    src = os.path.join(pdir, fname) if pdir else ""
                elif words[1] == "license" and not os.path.isfile(os.path.join(gpath, fname)):
                    src = os.path.join(os.path.dirname(gpath), fname)
                else:
                    src = os.path.join(gpath, fname)
                if not os.path.isfile(src):
                    sys.exit(f"missing bundled file for {name}: {fname}")
                os.makedirs(os.path.join(dest, name), exist_ok=True)
                shutil.copyfile(src, os.path.join(dest, name, fname))
PY

# Verification-only path patches: these crates are unpublished by design.
patch="$out/package-patch.toml"
stage_patch="$out/stage-patch.toml"
printf '[patch.crates-io]\n' >"$patch"
printf '[patch.crates-io]\n' >"$stage_patch"
for crate in $crates; do
    printf '%s = { path = "%s/crates/%s" }\n' "$crate" "$root" "$crate" >>"$patch"
    printf '%s = { path = "%s/crates/%s" }\n' "$crate" "$stage" "$crate" >>"$stage_patch"
done

for crate in $crates; do
    printf 'package %s\n' "$crate"
    if [ "$crate" = tensor-syntax ]; then
        rustup run "$toolchain" cargo package --manifest-path "$stage/Cargo.toml" \
            -p "$crate" --locked --allow-dirty --config "$stage_patch"
    else
        rustup run "$toolchain" cargo package -p "$crate" --locked --allow-dirty \
            --config "$patch"
    fi
    tar -xzf "$target/package/$crate-0.1.0.crate" -C "$packages"
done

# The isolated workspace: members are the extracted archives, and the patch makes
# their exact-version dependencies resolve inside the extraction. The lint tables
# repeat this repository's root tables because most product crates declare
# `[lints] workspace = true`; a workspace root without them cannot resolve that
# inheritance.
manifest="$packages/Cargo.toml"
{
    printf '[workspace]\nresolver = "3"\nmembers = [\n'
    printf '    "package-caller",\n'
    for crate in $crates; do
        printf '    "%s-0.1.0",\n' "$crate"
    done
    printf ']\n\n'
    printf '[workspace.lints.rust]\nunsafe_code = "forbid"\nmissing_docs = "warn"\n\n'
    printf '[workspace.lints.clippy]\n'
    printf 'all = { level = "deny", priority = -1 }\n'
    printf 'pedantic = { level = "warn", priority = -1 }\n'
    printf 'undocumented_unsafe_blocks = "forbid"\n'
    printf 'unwrap_used = "warn"\nexpect_used = "warn"\ninline_always = "warn"\n\n'
    printf '[patch.crates-io]\n'
    for crate in $crates; do
        printf '%s = { path = "%s-0.1.0" }\n' "$crate" "$crate"
    done
} >"$manifest"

# Core-surface caller: source only. Its standalone `[workspace]` and its own
# `[patch.crates-io]` would compete with the SDK root, so both tables are dropped
# here; everything else ships verbatim. Its dependency paths already point at
# `../<crate>-0.1.0`, which is the layout this directory has.
caller="$packages/package-caller"
mkdir -p "$caller/src"
cp "$root/scripts/sdk-caller/src/main.rs" "$caller/src/main.rs"
awk '
    /^\[/ { skip = ($0 == "[workspace]" || $0 == "[patch.crates-io]") }
    skip { next }
    { print }
' "$root/scripts/sdk-caller/Cargo.toml" >"$caller/Cargo.toml"

# Caller-supplied language artifact: the repository's own invented grammar, built
# by the same writer as every shipped image. It is not in the catalog, so the
# extraction proves a supplied artifact loads beside (never inside) the roster.
rustup run "$toolchain" cargo build -p tensor-engine --features compiler \
    --example dump --locked --release
"$target/release/examples/dump" mini /dev/null "$sdk/mini.tlang" >/dev/null

# Top level is the install contract: the repository README's SDK archive section,
# plus the license, notice and grammar attributions that cover every package.
for doc in LICENSE NOTICE.md THIRD-PARTY-GRAMMARS.md README.md; do
    cp "$root/$doc" "$sdk/$doc"
done

# The extraction carries its own verifier and toolchain pin. `verify-sdk.sh`
# resolves its root as the parent of its `scripts/` directory and reads
# `rust-toolchain.toml` there, so a clean extraction verifies itself without the
# checkout. Only that one script ships: the archive is not a source tree.
mkdir -p "$sdk/scripts"
cp "$root/scripts/verify-sdk.sh" "$sdk/scripts/verify-sdk.sh"
cp "$root/rust-toolchain.toml" "$sdk/rust-toolchain.toml"

# One freeze of the extracted dependency graph: this writes `packages/Cargo.lock`
# and proves the 14 relative-path patches resolve without any checkout path. Every
# later lane runs `--locked`. This is the archive's only network step.
rustup run "$toolchain" cargo fetch --manifest-path "$manifest"
[ -f "$packages/Cargo.lock" ] || {
    printf 'cargo fetch did not write packages/Cargo.lock\n' >&2
    exit 1
}

cd "$sdk"
case "$(uname -s)" in
    Darwin)
        COPYFILE_DISABLE=1 tar --no-mac-metadata --no-xattrs \
            --exclude='._*' --exclude='.DS_Store' --exclude='*/target' \
            -czf "$archive" LICENSE NOTICE.md THIRD-PARTY-GRAMMARS.md README.md \
            mini.tlang rust-toolchain.toml scripts/verify-sdk.sh packages
        ;;
    *)
        COPYFILE_DISABLE=1 tar --exclude='._*' --exclude='.DS_Store' \
            --exclude='*/target' -czf "$archive" \
            LICENSE NOTICE.md THIRD-PARTY-GRAMMARS.md README.md mini.tlang \
            rust-toolchain.toml scripts/verify-sdk.sh packages
        ;;
esac

member_count=$(tar -tzf "$archive" | wc -l | tr -d ' ')
metadata=$(tar -tzf "$archive" | grep -cE '(^|/)\._|\.DS_Store$' || true)
archive_sha=$(sha256 "$archive") || {
    printf 'cannot hash %s\n' "$archive" >&2
    exit 1
}
printf '%s  %s\n' "$archive_sha" "$(basename "$archive")" >"$out/archive.sha256"
printf 'archive=%s members=%s metadata_entries=%s\n' \
    "$archive" "$member_count" "$metadata"
[ "$metadata" -eq 0 ] || {
    printf 'archive carries AppleDouble/.DS_Store entries\n' >&2
    exit 1
}

# Independent checks a successful packaging must still pass.
mkdir -p "$out/extracted"
tar -xzf "$archive" -C "$out/extracted"
if grep -rn '/Users/' "$out/extracted" --include='*.toml' --include='*.rs' \
    --include='*.json' --include='Cargo.lock' >/dev/null 2>&1; then
    printf 'extraction carries an absolute /Users path\n' >&2
    exit 1
fi
if grep -rln 'tree-sitter' "$out/extracted" --include='Cargo.toml' \
    --include='Cargo.lock' >/dev/null 2>&1; then
    printf 'extraction depends on tree-sitter\n' >&2
    exit 1
fi
# The bundled verifier is the install contract: it must be present with its
# toolchain pin, and the extraction must not carry any other script.
[ -f "$out/extracted/scripts/verify-sdk.sh" ] || {
    printf 'extraction is missing scripts/verify-sdk.sh\n' >&2
    exit 1
}
[ -f "$out/extracted/rust-toolchain.toml" ] || {
    printf 'extraction is missing rust-toolchain.toml\n' >&2
    exit 1
}
extra=$(find "$out/extracted/scripts" -mindepth 1 -maxdepth 1 \
    ! -name verify-sdk.sh | wc -l | tr -d ' ')
[ "$extra" -eq 0 ] || {
    printf 'extraction carries %s unrelated script(s) under scripts/\n' "$extra" >&2
    exit 1
}
# The package ships recipes, never compiled language files: a build installs
# them into the machine store (`tensorast add`, see the tensor-syntax CONTRACT).
syntax="$out/extracted/packages/tensor-syntax-0.1.0"
[ ! -e "$syntax/src/languages" ] || {
    printf 'extraction ships compiled language files in %s\n' "$syntax/src/languages" >&2
    exit 1
}
recipes=$(find "$syntax/recipes" -maxdepth 1 -name '*.recipe' | wc -l | tr -d ' ')
missing=
ids=$(catalog_ids "$root/crates/tensor-syntax/catalog.tsv")
for id in $ids; do
    rfile="$syntax/recipes/$id.recipe"
    if [ ! -f "$rfile" ]; then
        missing="$missing $id"
        continue
    fi
    check_recipe_file "$rfile" || exit 1
done
supplied=$(sha256 "$sdk/mini.tlang") || {
    printf 'cannot hash %s\n' "$sdk/mini.tlang" >&2
    exit 1
}
printf 'recipes=%s supplied=%s\n' "$recipes" "$supplied"
[ -z "$missing" ] || {
    printf 'no recipe for catalog row(s):%s\n' "$missing" >&2
    exit 1
}
printf 'SDK_ARCHIVE_OK archive=%s sha256=%s\n' "$archive" "$archive_sha"
printf 'next: sh %s/scripts/verify-sdk.sh --check %s\n' "$out/extracted" "$out/extracted"
