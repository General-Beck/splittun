#!/usr/bin/env bash
# Black-box tests for a disposable demo process. No live socket or D-Bus.
set -euo pipefail
bin=$(realpath "${1:?binary or QEMU wrapper}")
t=$(mktemp -d)
export SPLITTUN_SOCKET=$t/demo.sock XDG_CONFIG_HOME=$t/cfg XDG_DATA_HOME=$t/data HOME=$t
pid=
stop() {
    if [[ -n $pid ]]; then kill "$pid" 2>/dev/null || :; wait "$pid" || :; pid=; fi
    rm -f "$SPLITTUN_SOCKET"
}
trap 'stop; rm -rf -- "$t"' EXIT
start() {
    "$bin" demo --state "$t/state.json" >"$t/demo.log" 2>&1 &
    pid=$!
    for _ in {1..100}; do [[ ! -S $SPLITTUN_SOCKET ]] || return 0; sleep .05; done
    tail -5 "$t/demo.log"; exit 1
}
start
dev=$("$bin" status | jq -er 'first(.interfaces[] | select(.up) | .name)')
jq -n --arg dev "$dev" '{groups:[{name:"Full",interface:$dev,local_dns:["example.invalid"],
  direct:[{interface:"testzt0"},{interface:"testzt0"},{interface:$dev}]}],
  rules:[{name:"one",kind:"app",value:"/one.slice",interface:"old0",group:"Full"}]}' >"$t/good"
"$bin" import "$t/good" --revision 0 >/dev/null
"$bin" config | jq -e --arg dev "$dev" '(.groups[0]|has("local_dns")|not) and .rules[0].interface==$dev and .rules[0].direct==[{interface:"testzt0"}]' >/dev/null
echo 'PASS: legacy group DNS removed, interface inherited, duplicate and self direct links removed'
"$bin" apply --revision 1 >/dev/null
for change in '.groups[0].direct=[range(13)|{interface:("net"+tostring)}]' '.rules[0].group="missing"' '.rules[0].kind="network"' '.groups[0].direct=[{interface:"a",network:"2001:db8::4/64"},{interface:"b",network:"2001:db8::5/64"}]' '.groups[0].direct=[{interface:"a",network:"::/0"}]'; do
    jq "$change" "$t/good" >"$t/bad"
    if "$bin" import "$t/bad" --revision 1 >/dev/null 2>&1; then echo "Unexpected success: $change"; exit 1; fi
    "$bin" status | jq -e '.revision==1 and .draft==.active' >/dev/null
done
echo 'PASS: five invalid edits preserve both copies and revision'
jq '.groups[0].direct=[{interface:"testlan0"}]' "$t/good" >"$t/next"
"$bin" import "$t/next" --revision 1 >/dev/null
stop; start
"$bin" status | jq -e '.revision==2 and .active.rules[0].direct==[{interface:"testzt0"}] and .draft.rules[0].direct==[{interface:"testlan0"}]' >/dev/null
echo 'PASS: pending draft and active group survive daemon restart independently'
if "$bin" apply --revision 1 >/dev/null 2>&1; then exit 1; fi
"$bin" disable >/dev/null
stop; start
"$bin" status | jq -e '.active==null and .revision==2 and .draft.groups[0].direct==[{interface:"testlan0"}]' >/dev/null
echo 'PASS: stale apply rejected, disable persisted without losing pending draft'
