#!/usr/bin/env bash
# Smoke tests for a daemon and interactive clients without any desktop component.
set -euo pipefail
bin=$(realpath "${1:?path to CLI binary or runner}")
t=$(mktemp -d)
pid=''
trap 'if [[ -n $pid ]]; then kill "$pid" 2>/dev/null || :; wait "$pid" || :; fi; rm -rf -- "$t"' EXIT
export SPLITTUN_SOCKET="$t/demo.sock" HOME="$t" XDG_DATA_HOME="$t/share" XDG_CONFIG_HOME="$t/config"
unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
"$bin" --lang en --help >"$t/help"
grep -q 'Show interfaces' "$t/help"
for op in web tui; do "$bin" "$op" --help >/dev/null; done
for op in tray autostart app-autostart; do
    if "$bin" "$op" --help >/dev/null 2>&1; then echo "Unexpected desktop command: $op"; exit 1; fi
done
"$bin" --lang ru about | grep 'Маршрутизация' >/dev/null
SPLITTUN_LANG=ru "$bin" --lang en about | grep 'DNS: system resolver' >/dev/null
"$bin" --lang en demo --state "$t/state.json" >"$t/demo.log" 2>&1 &
pid=$!
for _ in {1..100}; do [[ ! -S $SPLITTUN_SOCKET ]] || break; sleep .1; done
dev=$("$bin" status | jq -er 'first(.interfaces[]|select(.up)|.name)')
jq -n --arg d "$dev" '{rules:[{name:"Office / Дом",kind:"network",interface:$d,value:"192.0.2.88/24"}]}' >"$t/test.json"
"$bin" import "$t/test.json" --revision 0 >/dev/null
for lang in en ru en ru; do
    if "$bin" --lang "$lang" apply --revision 0 >"$t/result" 2>"$t/$lang"; then exit 1; fi
    if [[ $lang == ru ]]; then grep -q 'Черновик' "$t/ru"; else grep -qi 'draft' "$t/en"; fi
done
"$bin" --lang en preview | grep '192.0.2.0/24' >/dev/null
"$bin" --lang en apply --revision 1 | jq -e '.active.rules[0].name=="Office / Дом"' >/dev/null
"$bin" --lang ru disable | jq -e '.active==null and .cleanup_pending==false' >/dev/null
echo 'PASS: CLI, TUI and Web, no display or tray, RU/EN on one daemon, draft preserved'
"$bin" connection-name "$dev" Office >/dev/null
"$bin" connection-name spare0 Backup >/dev/null
"$bin" group-save Lab @Office --backup @Backup >/dev/null
"$bin" config | jq -e --arg dev "$dev" '.groups[0].interface==$dev and .groups[0].fallback.backup=="spare0"' >/dev/null
if "$bin" group-save Lab @Office --backup "$dev" >/dev/null 2>&1; then exit 1; fi
"$bin" group-save Lab @Office --on-loss system >/dev/null
"$bin" config | jq -e '.groups[0].fallback=="system"' >/dev/null
"$bin" group-save Lab @Office --on-loss block >/dev/null
"$bin" config | jq -e '.groups[0] | has("fallback") | not' >/dev/null
echo 'PASS: CLI aliases, backup validation, explicit system and default block'
for n in 0 21; do
    if "$bin" events --limit "$n" >/dev/null 2>&1; then exit 1; fi
done
"$bin" events --limit 20 --json | jq -e '.==[]' >/dev/null
"$bin" --lang en events | grep -F 'history resets on daemon restart' >/dev/null
"$bin" --lang ru events | grep -F 'журнал очищается при перезапуске' >/dev/null
echo 'PASS: localized empty history, JSON and bounds'
