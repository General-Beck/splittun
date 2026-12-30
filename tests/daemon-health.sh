#!/usr/bin/env bash
# Ordinary editions: private demo socket only. Never start a live daemon.
set -euo pipefail
bin=$(realpath "${1:?path to ordinary SplitTun binary}")
t=$(mktemp -d)
pid=''
trap 'if [[ -n $pid ]]; then kill "$pid" 2>/dev/null || :; wait "$pid" || :; fi; rm -rf -- "$t"' EXIT
export SPLITTUN_SOCKET="$t/demo.sock"
"$bin" daemon --help >"$t/help"
grep -Fq -- '--monitor-routes' "$t/help"
grep -Fq -- '--failback-delay' "$t/help"
grep -Fq -- '--primary-stable' "$t/help"
for opt in --failback-delay --primary-stable; do
    if "$bin" daemon "$opt" 3601 >/dev/null 2>&1; then exit 1; else [[ $? == 2 ]]; fi
done
if grep -Fq -- '--monitor-lab' "$t/help"; then exit 1; fi
"$bin" demo --help >"$t/demo-help"
if grep -Fq -- '--monitor-' "$t/demo-help"; then exit 1; fi
"$bin" demo --state "$t/state.json" >"$t/log" 2>&1 &
pid=$!
for _ in {1..100}; do [[ ! -S $SPLITTUN_SOCKET ]] || break; sleep .05; done
[[ -S $SPLITTUN_SOCKET ]]
"$bin" --lang en health | grep -F 'Monitoring is off' >/dev/null
"$bin" --lang ru health | grep -F 'Наблюдение отключено' >/dev/null
"$bin" --lang en health --json >"$t/en"
"$bin" --lang ru health --json >"$t/ru"
cmp "$t/en" "$t/ru"
jq -e '. == {"mode":"off","groups":[]}' "$t/en" >/dev/null
[[ $("$bin" health-events --group Full --before 3 --limit 1 --json) == '[]' ]]
"$bin" --lang ru health-events | grep -Fq 'Нет записей'
"$bin" --lang en health-events | grep -Fq 'No entries'
if "$bin" health-events --limit 21 >/dev/null 2>&1; then exit 1; fi
if "$bin" group-monitor Full on >/dev/null 2>&1; then exit 1; fi
echo 'PASS: independent health history, page limit and disabled monitor guard'
if "$bin" health --target example.invalid >/dev/null 2>&1; then exit 1; fi
[[ ! -e $t/state.json ]]
echo 'PASS: read-only health, demo off, RU/EN, no lab mode in ordinary build'
