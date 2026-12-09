tmp=$(mktemp -d)
cleanup() { [[ ! -d "$tmp" ]] || rmdir "$tmp"; }
trap cleanup EXIT INT TERM
echo "temporary workspace: $tmp"
