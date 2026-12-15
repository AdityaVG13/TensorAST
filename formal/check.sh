#!/bin/sh
# Model-check every spec in formal/ with TLC: each must pass clean and each
# deliberate mutant must violate the property it targets.
#
# usage: formal/check.sh [filter]
#   TLA2TOOLS   path to tla2tools.jar (default: formal/tla2tools.jar)
#   TLC_WORKERS TLC worker threads (default: 4)
#   filter      run only the checks whose name contains it
set -u
here=$(cd "$(dirname "$0")" && pwd)
jar=${TLA2TOOLS:-$here/tla2tools.jar}
workers=${TLC_WORKERS:-4}
filter=${1:-}
if [ ! -f "$jar" ]; then
    echo "tla2tools.jar not found at $jar; set TLA2TOOLS" >&2
    exit 2
fi
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
failures=0

# check <dir> <spec> <mutant> <what the mutant must violate, - for nothing> [invariant to leave out]
check() {
    name="$2:$3${5:+ without $5}"
    case "$name" in *"$filter"*) ;; *) return ;; esac
    run="$tmp/$2-$3-${5:-all}"
    sed -e "s/Mutant = \"none\"/Mutant = \"$3\"/" -e "/^    ${5:-@}\$/d" "$here/$1/$2.cfg" > "$run.cfg"
    start=$(date +%s)
    (cd "$here/$1" && java -XX:+UseParallelGC -cp "$jar" tlc2.TLC \
        -workers "$workers" -deadlock -noGenerateSpecTE -metadir "$run.meta" \
        -config "$run.cfg" "$2.tla") > "$run.log" 2>&1
    seconds=$(( $(date +%s) - start ))
    states=$(grep -E "^[0-9]+ states generated" "$run.log" | tail -1 | sed -E 's/, [0-9]+ states left on queue\.//')
    depth=$(grep -oE "search is [0-9]+" "$run.log" | tail -1 | sed 's/search is //')
    violated=$(grep -oE "(Invariant|Action property|Temporal property) [A-Za-z]+ (is|was) violated" "$run.log" | head -1)
    if [ "$4" = "-" ]; then
        if grep -q "No error has been found" "$run.log"; then
            verdict="pass"
        else
            verdict="FAIL (${violated:-no verdict})"
        fi
    else
        case "$violated" in
            *"$4 "*) verdict="caught: $violated" ;;
            *) verdict="FAIL (expected $4, got ${violated:-no violation})" ;;
        esac
    fi
    echo "$name: $verdict; $states; depth ${depth:-?}; ${seconds}s"
    case "$verdict" in
        FAIL*) failures=$((failures + 1)); tail -20 "$run.log" ;;
    esac
}

check epoch EpochPublish none -
check epoch EpochPublish stale_repair RepairNoRollback
check epoch EpochPublish no_veto ShortDigitsVeto
check epoch EpochPublish short_identifies ShortDigitsNeverSelect
check epoch EpochPublish check_outside_lease PublishCheckHolds
check epoch EpochPublish journal_before_rename JournalOnlyPublished
check recovery RecoveryFuel none -
check recovery RecoveryFuel uncharged_round IterationsCharged
check recovery RecoveryFuel uncharged_round Terminates IterationsCharged
check recovery RecoveryFuel overdraw FuelNeverOverdrawn

[ "$failures" -eq 0 ]
