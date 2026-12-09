#!/usr/bin/env bash
set -euo pipefail
root=${1:-.}
if [[ -d "$root" ]]; then
    echo "Scanning $root"
else
    echo "Missing directory" >&2
    exit 1
fi
