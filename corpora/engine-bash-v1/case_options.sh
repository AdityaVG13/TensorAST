while (($#)); do
    case "$1" in
        --root) root=$2; shift 2 ;;
        --verbose|-v) verbose=1; shift ;;
        *) echo "unknown: $1" >&2; exit 2 ;;
    esac
done
