#!/bin/sh
# In-checkout native smoke lane. It cannot qualify an installed SDK (it changes
# to this repository root, uses the `.cargo` aliases and runs the corpus lane of
# `tests/roster.rs`); use `scripts/verify-sdk.sh --run EXTRACTED` for a package.
set -eu

if [ "$#" -gt 1 ]; then
    printf "usage: sh scripts/verify-native.sh [--check|--run]\n" >&2
    exit 2
fi
mode="${1:---check}"
case "$mode" in
    --check|--run) ;;
    *) printf "unknown mode: %s\n" "$mode" >&2; exit 2 ;;
esac
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"
case "$(uname -s)" in
    Darwin)
        target="${CARGO_TARGET_DIR:-$root/target}"
        limit="${TENSORAST_TARGET_LIMIT_GIB:-12}"
        suffix=dylib
        ;;
    Linux)
        target="${CARGO_TARGET_DIR:-${RCH_TARGET_BASE:-${TMPDIR:-/tmp}}/rch_target_tensor-syntax_test}"
        export CARGO_TARGET_DIR="$target"
        limit="${TENSORAST_TARGET_LIMIT_GIB:-8}"
        suffix=so
        ;;
    *) printf "native verification requires macOS or Linux\n" >&2; exit 2 ;;
esac
case "$limit" in
    ""|*[!0-9]*|0*) printf "target limit must be an integer from 1 to 1024 GiB\n" >&2; exit 2 ;;
esac
if [ "${#limit}" -gt 4 ] || [ "$limit" -gt 1024 ]; then
    printf "target limit must be an integer from 1 to 1024 GiB\n" >&2
    exit 2
fi
case "$target" in /*) ;; *) target="$root/$target" ;; esac
if [ "${CARGO_TARGET_DIR+x}" = x ]; then
    export CARGO_TARGET_DIR="$target"
fi
check_storage() {
    used_kib=0
    if [ -e "$target" ]; then
        usage=$(du -skL "$target")
        used_kib=${usage%%[!0-9]*}
    fi
    printf "target=%s used_kib=%s limit_gib=%s\n" "$target" "$used_kib" "$limit"
    if [ "$used_kib" -gt "$((limit * 1024 * 1024))" ]; then
        printf "target budget exceeded; preview and approve cache cleanup before continuing\n" >&2
        exit 3
    fi
}
check_storage
if [ "$mode" = --check ]; then
    exit 0
fi
command -v node >/dev/null
unset RUSTUP_TOOLCHAIN RUSTC
toolchain=$(awk -F '"' '
    $1 ~ /^[[:space:]]*channel[[:space:]]*=[[:space:]]*$/ &&
    $2 ~ /^(stable|[0-9]+[.][0-9]+[.][0-9]+)$/ { value = $2; count++ }
    END { if (count != 1) exit 2; print value }
' rust-toolchain.toml) || {
    printf "rust-toolchain.toml must name one quoted release channel\n" >&2
    exit 2
}
export RUSTUP_TOOLCHAIN="$toolchain" RCH_ENABLED=false
run_cargo() {
    if command -v mbx >/dev/null 2>&1; then
        mbx "+$toolchain" "$@"
    else
        rustup run "$toolchain" cargo "$@"
    fi
}
host=$(rustup run "$toolchain" rustc -vV | awk '$1 == "host:" { print $2 }')
if [ -z "$host" ]; then
    printf "compiler did not report its native host target\n" >&2
    exit 2
fi
run_cargo verify-syntax --target "$host"
check_storage
run_cargo verify-core --target "$host"
check_storage
run_cargo build-napi --target "$host"
check_storage
module="$target/$host/release/tensor-node.node"
cp "$target/$host/release/libtensor_node.$suffix" "$module"
node crates/tensor-node/tests/node_core.js "$module"
run_cargo verify-example --target "$host"
check_storage
printf "NATIVE_VERIFICATION_PASS host=%s toolchain=%s\n" "$host" "$toolchain"
