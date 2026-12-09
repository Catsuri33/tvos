#!/usr/bin/env bash
# Run a command with compact output for coding agents (MATTE_AGENT=true just <recipe>).
#   tools/agent-run.sh <command> [args...]   run it, print a summary
#   tools/agent-run.sh log [name] [regex]    grep a log (default: the last one)
# The full output goes to $MATTE_AGENT_LOGS (default $XDG_RUNTIME_DIR/matte/agent-logs)
# as <name>.log, where <name> is the command (cargo-test, make, qemu-smoke...).
# Printed: one status line, then only what matters. For cargo, the compiler's
# errors and deduplicated warnings, each failing test's output and the list of
# failing tests. For anything else, its error lines and the end of its output.
# Exits with the command's status. AGENT_MAX_LINES (default 60) caps the output.
set -uo pipefail
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help|"") help ;; esac

logs=${MATTE_AGENT_LOGS:-${XDG_RUNTIME_DIR:-/tmp}/matte/agent-logs}
mkdir -p "$logs"
max=${AGENT_MAX_LINES:-60}

# Print at most $max lines of stdin, saying how many were left out.
cap() {
    awk -v max="$max" -v lname="$1" 'NR<=max {print}
        END {if (NR>max) printf "... %d more lines: tools/agent-run.sh log %s\n", NR-max, lname}'
}

if [ "$1" = log ]; then
    shift
    if [ $# -ge 1 ] && [ -f "$logs/$1.log" ]; then log="$logs/$1.log"; shift
    else log=$(cat "$logs/.last" 2>/dev/null); fi
    [ -f "${log:-}" ] || { echo "no log yet in $logs"; exit 2; }
    if [ $# -ge 1 ]; then grep -nE -- "$1" "$log" | cap "$(basename "$log" .log)"
    else tail -n "$max" "$log"; fi
    exit 0
fi

# Name the log after the command; give cargo's compiler messages one line each.
cmd=("$@")
name=$(basename "$1"); name=${name%.*}
kind=other
if [ "$name" = cargo ] && [ $# -ge 2 ]; then
    name="cargo-$2"
    case $2 in
    test | build | check | clippy)
        kind=$2
        case " $* " in *" --message-format"*) ;; *) cmd=(cargo "$2" --message-format short "${@:3}") ;; esac
        ;;
    esac
fi
log="$logs/$name.log"
echo "$log" >"$logs/.last"

t0=$SECONDS
"${cmd[@]}" >"$log" 2>&1
rc=$?
secs=$((SECONDS - t0))
status=OK; [ $rc -ne 0 ] && status="FAILED (exit $rc)"

# Compiler diagnostics: errors in full, warnings deduplicated.
diagnostics() {
    local errs warns
    errs=$(grep -E '(^|: )error(\[E[0-9]+\])?:|^error: failed to run custom build|cargo:warning=.*(fatal error|error:)|^error occurred' "$log" \
        | grep -vE '^error: (could not compile|test failed, to rerun)|aborting due to' \
        | sed -E 's/^ +//; s/^cargo:warning=//' | cut -c1-240)
    warns=$(grep -E ': warning:' "$log" | sort -u)
    [ -n "$errs" ] && echo "$errs" | cap "$name"
    if [ -n "$warns" ]; then
        echo "warnings: $(echo "$warns" | wc -l)"
        echo "$warns" | max=15 cap "$name"
    fi
}

case $kind in
test)
    read -r passed failed ignored < <(awk '/^test result:/ {
        for (i = 1; i < NF; i++) {
            if ($(i+1) ~ /^passed/) p += $i; if ($(i+1) ~ /^failed/) f += $i; if ($(i+1) ~ /^ignored/) g += $i }
        } END {print p+0, f+0, g+0}' "$log")
    echo "${cmd[*]}: $status in ${secs}s, $passed passed, $failed failed, $ignored ignored (log: $log)"
    diagnostics
    if [ $rc -ne 0 ]; then
        # Each failing test's output, then the names of the failing tests.
        awk '/^test result:/ {list = 0; seen = 0}
             /^---- .* stdout ----$/ {on = 1}
             /^failures:$/ && seen++ {on = 0; list = 1}
             on && NF && !/^note: run with `RUST_BACKTRACE/ {print}
             list && /^    / {print "FAILED" $0}' "$log" | cap "$name"
        grep -qE 'error|FAILED|panicked' "$log" || tail -n 20 "$log"
    fi
    ;;
build | check | clippy)
    echo "${cmd[*]}: $status in ${secs}s (log: $log)"
    diagnostics
    [ $rc -ne 0 ] && ! grep -qE '(^|: )error' "$log" && tail -n 20 "$log"
    ;;
*)
    echo "$*: $status in ${secs}s (log: $log)"
    if [ $rc -eq 0 ]; then
        tail -n 5 "$log"
    else
        echo "--- error lines"
        grep -nE '(^|[^a-zA-Z_])(error|Error|ERROR|FAILED|FAIL|panicked|Traceback|No such file|not found)([^a-zA-Z_]|$)' "$log" \
            | grep -vi 'warning' | cut -c1-240 | tail -n 25
        echo "--- end of output"
        tail -n 15 "$log" | cut -c1-240
    fi
    ;;
esac
exit $rc
