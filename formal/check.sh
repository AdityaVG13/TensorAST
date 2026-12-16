#!/bin/sh
# Each spec must pass clean and each mutant must violate the target property.
# A control may also omit that property to check whether the others still hold.
#
# usage: formal/check.sh [filter]
#   TLA2TOOLS   path to tla2tools.jar (default: formal/tla2tools.jar)
#   TLC_WORKERS TLC worker threads (default: 4)
#   filter      run only the checks whose name contains it
set -u
if [ "$#" -gt 1 ]; then
    echo "usage: $0 [filter]" >&2
    exit 2
fi
# Each check runs in its model's directory. Resolve caller-relative inputs
# before changing directory, including a relative TMPDIR.
unset CDPATH
here=$(cd "$(dirname "$0")" && pwd) || exit 2
jar=${TLA2TOOLS:-$here/tla2tools.jar}
workers=${TLC_WORKERS:-4}
filter=${1:-}
if [ ! -f "$jar" ]; then
    echo "tla2tools.jar not found at $jar; set TLA2TOOLS" >&2
    exit 2
fi
case "$jar" in /*) ;; *) jar=$PWD/$jar ;; esac
tmp=
failures=0
checks=0

# check <dir> <spec> <mutant> <what the mutant must violate, - for nothing> [invariant to leave out]
check() {
    name="$2:$3${5:+ without $5}"
    case "$name" in *"$filter"*) ;; *) return ;; esac
    if [ -z "$tmp" ]; then
        tmp=$(mktemp -d) || exit 2
        case "$tmp" in /*) ;; *) tmp=$PWD/$tmp ;; esac
        printf 'TLC run files: %s\n' "$tmp" >&2
    fi
    checks=$((checks + 1))
    run="$tmp/$2-$3-${5:-all}"
    sed -e "s/Mutant = \"none\"/Mutant = \"$3\"/" -e "/^    ${5:-@}\$/d" "$here/$1/$2.cfg" > "$run.cfg" || exit 2
    start=$(date +%s)
    (cd "$here/$1" && java -XX:+UseParallelGC -cp "$jar" tlc2.TLC \
        -workers "$workers" -deadlock -noGenerateSpecTE -metadir "$run.meta" \
        -config "$run.cfg" "$2.tla") > "$run.log" 2>&1
    status=$?
    seconds=$(( $(date +%s) - start ))
    states=$(grep -E "^[0-9]+ states generated" "$run.log" | tail -1 | sed -E 's/, [0-9]+ states left on queue\.//')
    depth=$(grep -oE "search is [0-9]+" "$run.log" | tail -1 | sed 's/search is //')
    violated=$(grep -oE "(Invariant|Action property|Temporal property) [A-Za-z_][A-Za-z_0-9]* (is|was) violated" "$run.log" | head -1)
    if [ "$4" = "-" ]; then
        if [ "$status" -eq 0 ] && [ -z "$violated" ] && grep -q "No error has been found" "$run.log"; then
            verdict="pass"
        else
            verdict="FAIL (exit $status, ${violated:-no verdict})"
        fi
    else
        # TLC reports invariant violations as 12, and action or temporal
        # property violations as 13. A matching substring or a failed JVM
        # with a partial log is not evidence that a mutant was caught.
        case "$status:$violated" in
            "12:Invariant $4 is violated" | "13:Action property $4 is violated" | \
            "13:Temporal property $4 was violated") verdict="caught: $violated" ;;
            *) verdict="FAIL (expected $4, exit $status, got ${violated:-no violation})" ;;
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
check recovery RecoveryFuel flat_round IterationsCharged
check recovery RecoveryFuel flat_round - IterationsCharged
check recovery RecoveryFuel overdraw FuelNeverOverdrawn

if [ "$checks" -eq 0 ]; then
    echo "no formal checks matched: $filter" >&2
    exit 2
fi
[ "$failures" -eq 0 ]
