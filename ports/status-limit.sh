#!/usr/bin/env bash
# No system service, no installed policies, no host config files.
set -euo pipefail
bin=$(realpath "${1:?binary}")
t=$(mktemp -d)
export SPLITTUN_SOCKET=$t/api.sock HOME=$t
pid=
stop() {
    if [[ -n $pid ]]; then kill "$pid" 2>/dev/null || :; wait "$pid" || :; pid=; fi
    rm -f "$SPLITTUN_SOCKET"
}
start() {
    "$bin" demo --state "$t/state.json" >"$t/demo.log" 2>&1 &
    pid=$!
    for _ in {1..100}; do [[ ! -S $SPLITTUN_SOCKET ]] || return 0; sleep .1; done
    tail -5 "$t/demo.log"; return 1
}
trap 'stop; rm -rf -- "$t"' EXIT
start
dev=$("$bin" status | jq -er 'first(.interfaces[]|select(.up)|.name)')
jq -nc --arg dev "$dev" '
   ("𠀀"*40) as $group |
   {groups:[{name:$group,interface:$dev,direct:[range(12) | {
     interface:"testdirect00001", network:("2001:db8:1111:2222:3333:4444:5555:1"+(100+.|tostring)+"/128")}]}],
    rules:[range(64)|{name:("𠀀"*58+(.|tostring)),kind:"app",interface:$dev,group:$group,
      value:("/"+("a"*248)+"/"+("b"*249)+"/"+(.|tostring)+".slice")} ]}' >"$t/fixture"
"$bin" import "$t/fixture" --revision 0 >/dev/null
"$bin" apply --revision 1 >"$t/applied"
jq -ec '{draft,active,revision}' "$t/applied" >"$t/expected"
(( $(wc -c <"$t/expected") > 262144 ))
jq -e '.revision==1 and .active==.draft and (.active.rules|length)==64 and all(.active.rules[]; (.direct|length)==12)' "$t/expected" >/dev/null
"$bin" status | jq -ec '{draft,active,revision}' | cmp - "$t/expected"
stop; start
"$bin" status | jq -ec '{draft,active,revision}' | cmp - "$t/expected"
if "$bin" check-disabled --state "$t/state.json" >/dev/null 2>&1; then exit 1; fi
"$bin" disable >/dev/null
"$bin" check-disabled --state "$t/state.json"
echo 'PASS P1.2: >256 KiB reply, 64 rules x 12 networks, both copies intact after restart'
