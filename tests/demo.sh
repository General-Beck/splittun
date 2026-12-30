#!/usr/bin/env bash
set -euo pipefail
export SPLITTUN_LANG=ru
binary=$(realpath "${1:-target/release/splittun}")
version=$("$binary" --version | awk '{print $2}')
SPLITTUN_SOCKET=/nonexistent/splittun.sock "$binary" about --json |
    jq -e --arg v "$version" '.name=="SplitTun" and .version==$v and .os=="linux" and (.arch|length)>0 and (.deb_arch|length)>0 and (keys|length)==5' >/dev/null
printf '%s\n' 'PASS: standalone About JSON matches the client version with no service'
tmp=$(mktemp -d)
web_pid='' daemon_pid=''
cleanup() {
    if [[ -n $web_pid ]]; then kill "$web_pid" 2>/dev/null || true; fi
    if [[ -n $daemon_pid ]]; then kill "$daemon_pid" 2>/dev/null || true; fi
    rm -rf "$tmp"
}
trap cleanup EXIT
export SPLITTUN_SOCKET="$tmp/api.sock"
export XDG_DATA_HOME="$tmp/xdg"
export XDG_CONFIG_HOME="$tmp/cfg"
mkdir -p "$XDG_DATA_HOME/applications"
printf '%s\n' '[Desktop Entry]' 'Type=Application' 'Name=SplitTun test A' 'Exec=/usr/bin/true %U' >"$XDG_DATA_HOME/applications/splittun-test-a.desktop"
printf '%s\n' '[Desktop Entry]' 'Type=Application' 'Name=SplitTun test B' 'Exec=/usr/bin/true' >"$XDG_DATA_HOME/applications/splittun-test-b.desktop"
"$binary" demo --state "$tmp/state.json" >"$tmp/daemon.log" 2>&1 &
daemon_pid=$!
for _ in {1..30}; do [[ -S $SPLITTUN_SOCKET ]] && break; sleep .1; done

iface=$("$binary" status | jq -er '.interfaces[]|select(.up)|.name' | sed -n '1p')
jq -n --arg dev "$iface" '{rules:[{name:"Тест CIDR",kind:"network",value:"198.51.100.15/24",interface:$dev}]}' > "$tmp/rules"
"$binary" import "$tmp/rules" --revision 0 | jq -e '.active == null and .revision == 1' >/dev/null
if "$binary" import "$tmp/rules" --revision 0 >/dev/null 2>&1; then exit 1; fi
"$binary" preview | grep 'ip daddr 198.51.100.0/24' >/dev/null
"$binary" apply --revision 1 | jq -e '.active.rules[0].value == "198.51.100.0/24"' >/dev/null
"$binary" disable | jq -e '.active == null and (.draft.rules|length) == 1' >/dev/null
printf '%s\n' 'PASS: shared draft, stale-revision rejection, preview, apply and disable in demo'

"$binary" web --port 0 >"$tmp/web.log" 2>&1 &
web_pid=$!
for _ in {1..30}; do grep -q '/#key=' "$tmp/web.log" && break; sleep .1; done
url=$(sed -n 's/^SplitTun Web UI: //p' "$tmp/web.log")
base=${url%/#key=*}
key=${url##*#key=}
api="$base/api"
curl -fsS "$base/" | grep 'lang="ru"' >/dev/null
curl -fsS "$base/" >"$tmp/index.html"
grep -Fq 'id="about"' "$tmp/index.html"
grep -Fq "v$version" "$tmp/index.html"
if grep -Fq '{{' "$tmp/index.html"; then exit 1; fi
printf '%s\n' 'PASS: About HTML contains real build metadata'
curl -fsS "$base/app.js" | grep 'function render' >/dev/null
post() { curl -sS -X POST -H 'Content-Type: application/json' --data '{"op":"status"}' "$@"; }
[[ $(post -o /dev/null -w '%{http_code}' -H "Origin: $base" "$api") == 403 ]]
[[ $(post -o /dev/null -w '%{http_code}' -H 'Origin: https://example.invalid' -H "Authorization: Bearer $key" "$api") == 403 ]]
[[ $(post -o /dev/null -w '%{http_code}' -H "Origin: $base" -H "Host: example.invalid" -H "Authorization: Bearer $key" "$api") == 403 ]]
post -H "Origin: $base" -H "Authorization: Bearer $key" "$api" | jq -e '.type=="status" and .data.mode=="demo"' >/dev/null
printf '%s\n' 'PASS: Web UI, authenticated IPC, and rejection of missing key, foreign Origin and foreign Host'

desktop_api="$base/api/desktop"
auth=(-H "Origin: $base" -H "Authorization: Bearer $key" -H 'Content-Type: application/json')
curl -fsS "${auth[@]}" -d '{"op":"health"}' "$api" |
    jq -e '.type=="health" and .data=={"mode":"off","groups":[]}' >/dev/null
echo 'PASS: authenticated Web health report, monitoring off in demo'
initial='{"failback_delay":0,"primary_stable":0}'
chosen='{"failback_delay":30,"primary_stable":15}'
edit=$(jq -nc --argjson old "$initial" --argjson new "$chosen" '{op:"set_failback",expected:$old,timers:$new}')
[[ $(curl -sS -o /dev/null -w '%{http_code}' -H "Origin: $base" -d "$edit" "$api") == 403 ]]
curl -fsS "${auth[@]}" -d '{"op":"failback_settings"}' "$api" |
    jq -e --argjson timers "$initial" '.data=={timers:$timers,locked:false}' >/dev/null
for bad in -1 0.5 null '"30"' 3601; do
    invalid=$(jq -c --argjson bad "$bad" '.timers.primary_stable=$bad' <<<"$edit")
    [[ $(curl -sS -o /dev/null -w '%{http_code}' "${auth[@]}" -d "$invalid" "$api") == 4* ]]
done
curl -fsS "${auth[@]}" -d "$edit" "$api" |
    jq -e --argjson timers "$chosen" '.type=="failback_settings" and .data=={timers:$timers,locked:false}' >/dev/null
[[ $(curl -sS -o /dev/null -w '%{http_code}' "${auth[@]}" -d "$edit" "$api") == 409 ]]
jq -e --argjson timers "$chosen" '.failback_timers==$timers and .revision==1 and .active==null' "$tmp/state.json" >/dev/null
curl -fsS "${auth[@]}" -d '{"op":"health"}' "$api" | jq -e '.data.mode=="off"' >/dev/null
echo 'PASS: Web failback settings, key, integer bounds, stale edits, independent state'
python3 "$(dirname "$0")/tui-failback.py" "$binary" "$tmp/api.sock"
curl -fsS "${auth[@]}" -d '{"op":"failback_settings"}' "$api" |
    jq -e '.data=={timers:{failback_delay:45,primary_stable:20},locked:false}' >/dev/null
jq -e '.revision==1 and .active==null and .failback_timers=={failback_delay:45,primary_stable:20}' "$tmp/state.json" >/dev/null
echo 'PASS: Web 30/15 -> TUI 45/20 -> Web readback and state, no draft changes'
curl -fsS "${auth[@]}" -d '{"op":"health_events","limit":20,"group":"Full"}' "$api" |
    jq -e '.type=="health_events" and .data==[]' >/dev/null
setting='{"op":"set_group_monitor","group":"Full","interface":"vpn0","paused":false}'
[[ $(curl -sS -o /dev/null -w '%{http_code}' -H "Origin: $base" -d "$setting" "$api") == 403 ]]
[[ $(curl -sS -o /dev/null -w '%{http_code}' "${auth[@]}" -d "$setting" "$api") == 409 ]]
echo 'PASS: Web health history, no unauthenticated changes or monitor enablement in demo'
for lang in en-GB ru-RU en-US; do
    reply=$(curl -sS "${auth[@]}" -H "Accept-Language: $lang" -d '{}' "$api")
    if [[ $lang == ru-* ]]; then grep -Fq 'Некорректный запрос' <<<"$reply"; else grep -Fq 'Invalid request' <<<"$reply"; fi
done
echo 'PASS: Web diagnostics follow the language of each request'
desktop() { curl -fsS "${auth[@]}" -d "$1" "$desktop_api"; }
desktop '{"op":"list"}' | jq -e '.data[] | select(.id=="splittun-test-a.desktop") | .unavailable == null' >/dev/null
batch=$(jq -nc --arg dev "$iface" '{op:"assign",ids:["splittun-test-a.desktop","splittun-test-b.desktop"],interface:$dev,revision:1}')
desktop "$batch" | jq -e '.data.active==null and .data.revision==2 and (.data.draft.rules|length)==3' >/dev/null
desktop '{"op":"list"}' | jq -e --arg dev "$iface" '[.data[] | select(.id|startswith("splittun-test-")) | select(.draft_interface==$dev and .active_interface==null)] | length==2' >/dev/null
[[ $(curl -sS -o /dev/null -w '%{http_code}' "${auth[@]}" -d "$batch" "$desktop_api") == 409 ]]
[[ $(curl -sS -o /dev/null -w '%{http_code}' "${auth[@]}" -d '{"op":"launch","id":"splittun-test-a.desktop"}' "$desktop_api") == 409 ]]
desktop '{"op":"assign","ids":["splittun-test-a.desktop"],"interface":null,"revision":2}' |
    jq -e '.data.active==null and .data.revision==3 and (.data.draft.rules|length)==2' >/dev/null
printf '%s\n' 'PASS: desktop discovery, batch assignment, no live apply, stale revision, blocked demo launch, and unassignment'

extra=$(jq -nc --arg dev "$iface" '{op:"assign",ids:["splittun-test-a.desktop"],interface:$dev,direct:[{network:"192.0.2.7/24",interface:$dev}],revision:3}')
desktop "$extra" | jq -e --arg dev "$iface" '[.data.draft.rules[]|select(.direct)][0].direct == [{network:"192.0.2.0/24",interface:$dev}]' >/dev/null
desktop '{"op":"list"}' | jq -e '.data[]|select(.id=="splittun-test-a.desktop")|(.draft_direct|length)==1 and .active_direct==[]' >/dev/null
bad=$(jq -c '.revision=4|.direct[0].network="0.0.0.0/0"' <<<"$extra")
[[ $(curl -sS -o /dev/null -w '%{http_code}' "${auth[@]}" -d "$bad" "$desktop_api") == 4* ]]
"$binary" status | jq -e '.networks|type=="array"' >/dev/null
desktop '{"op":"assign","ids":["splittun-test-a.desktop"],"interface":null,"revision":4}' >/dev/null
printf '%s\n' 'PASS: per-application direct networks are normalized, listed and validated'

"$binary" group-save 'Группа A' "$iface" --allow 192.0.2.0/24@direct0 >/dev/null
"$binary" group-add 'Группа A' splittun-test-a.desktop splittun-test-b.desktop >/dev/null
"$binary" group-save 'Группа A' "$iface" --allow direct0 >/dev/null
"$binary" config | jq -e '.groups[0].direct==[{"interface":"direct0"}] and (.groups[0]|has("local_dns")|not)' >/dev/null
"$binary" apply >/dev/null
desktop '{"op":"list"}' | jq -e '[.data[] | select(.active_group=="Группа A" and .active_direct==[{"interface":"direct0"}])] | length==2' >/dev/null
"$binary" profile splittun-test-a.desktop | grep 'direct0' >/dev/null
"$binary" networks | grep "$iface" >/dev/null
"$binary" group-save 'Группа A' "$iface" --allow direct1 >/dev/null
"$binary" status | jq -e '.active.groups[0].direct!=.draft.groups[0].direct' >/dev/null
"$binary" group-save 'Группа A' missing0 --allow direct1 --backup missing1 >/dev/null
"$binary" apply | jq -e '.exits["Группа A"].mode=="blocked" and .exit_reasons["Группа A"]=="backup_unavailable" and (.waiting|length)>=2' >/dev/null
"$binary" group-save 'Группа A' missing0 --allow direct1 --on-loss system >/dev/null
"$binary" apply >/dev/null
"$binary" group-save 'Группа A' "$iface" --allow direct1 --on-loss block >/dev/null
cp "$tmp/state.json" "$tmp/before-events"
"$binary" --lang en connections | grep 'waiting for launch' >/dev/null
"$binary" --lang ru connections | grep 'ожидает запуска' >/dev/null
"$binary" --lang en events --group 'Группа A' --limit 1 | grep 'blocked → system routes' >/dev/null
"$binary" --lang ru events --limit 1 | grep 'заблокировано → системные маршруты' >/dev/null
"$binary" events --limit 1 --json | jq -e '.[0] | .previous.mode=="blocked" and .new.mode=="system" and .reason=="link_down" and (.timestamp|endswith("Z"))' >/dev/null
curl -fsS "${auth[@]}" -d '{"op":"events","limit":20,"group":"Группа A"}' "$api" |
    jq -e '.type=="events" and .data[0].reason=="link_down" and (.data[0]|keys|length)==6' >/dev/null
if "$binary" --lang en route splittun-test-a.desktop 192.0.2.9 2>"$tmp/lookup"; then exit 1; fi
grep -q 'Waiting for the application' "$tmp/lookup"
cmp "$tmp/before-events" "$tmp/state.json"
echo 'PASS: real event RPC, CLI EN/RU, waiting and read-only diagnostics with a distinct draft'
"$binary" disable >/dev/null
"$binary" config | jq -e '[.rules[]|select(.group=="Группа A" and (.direct|length)==1)]|length==2' >/dev/null
"$binary" group-save 'Группа A' "$iface" >/dev/null
echo 'PASS: interface-only profiles, CLI diagnostics, group inheritance and pending edits'
"$binary" config | jq -e '[.rules[]|select(.group=="Группа A" and (has("direct")|not))]|length==2' >/dev/null
if "$binary" group-add --run 'Группа A' splittun-test-a.desktop 2>/dev/null; then exit 1; fi
if "$binary" group-add 'Нет такой' splittun-test-a.desktop 2>/dev/null; then exit 1; fi
"$binary" group-delete 'Группа A' >/dev/null
"$binary" config | jq -e '(has("groups")|not) and ([.rules[]|select(.group)]|length)==0' >/dev/null
desktop "$(jq -nc --argjson r "$("$binary" status | jq .revision)" '{op:"assign",ids:["splittun-test-a.desktop","splittun-test-b.desktop"],interface:null,revision:$r}')" >/dev/null
grep -Fq "data-edition=\"${2:-desktop}\"" "$tmp/index.html"
if [[ ${2:-desktop} == desktop ]]; then
[[ $(curl -sS -o /dev/null -w '%{http_code}' -X POST -H "Origin: $base" -d '"guess"' "$base/api/login") == 403 ]]
XDG_CONFIG_HOME="$tmp/cfg" "$binary" autostart on
grep -q 'tray --background --login' "$tmp/cfg/autostart/splittun-tray.desktop"
desktop '{"op":"startup"}' | jq -e '.data.tray and .data.apps==[]' >/dev/null
[[ $(curl -sS -o /dev/null -w '%{http_code}' "$desktop_api" "${auth[@]}" -d '{"op":"set_startup","id":"splittun-test-a.desktop","enabled":true}') == 409 ]]
XDG_CONFIG_HOME="$tmp/cfg" "$binary" autostart off
[[ ! -e $tmp/cfg/autostart/splittun-tray.desktop ]]
printf '%s\n' 'PASS: groups define their applications; autostart is optional; unknown login codes are rejected'
else
    [[ $(curl -sS -o /dev/null -w '%{http_code}' -X POST -H "Origin: $base" -d '"guess"' "$base/api/login") == 404 ]]
    for op in startup icons; do
        [[ $(curl -sS -o /dev/null -w '%{http_code}' "$desktop_api" "${auth[@]}" -d "{\"op\":\"$op\"}") == 400 ]]
    done
    echo 'PASS: CLI edition has Web without tray startup, tray login or icons'
fi

gw=$(jq -nc --arg dev "$iface" '{($dev):"203.0.113.7"}')
config=$("$binary" config)
jq --argjson gw "$gw" '. + {gateways:$gw}' <<<"$config" >"$tmp/rules"
if "$binary" import "$tmp/rules" 2>"$tmp/error"; then exit 1; fi
grep -q 'из подсети интерфейса' "$tmp/error"
lan=$("$binary" status | jq -r '[.interfaces[] | select(.up) | .name as $n | .ipv4[] | select(test("/(8|16|2[0-4])$")) | [$n, .]][0] // empty | @tsv')
if [[ -n $lan ]]; then
    dev=${lan%%$'\t'*} own=${lan#*$'\t'}
    own=${own%/*}
    peer=${own%.*}.$(( ${own##*.} == 77 ? 78 : 77 ))
    "$binary" gateways "$dev" >/dev/null
    "$binary" gateway "$dev" "$peer" >/dev/null
    "$binary" config | jq -e --arg d "$dev" --arg g "$peer" '.gateways[$d]==$g' >/dev/null
    "$binary" gateway "$dev" none >/dev/null
    "$binary" config | jq -e 'has("gateways")|not' >/dev/null
    printf '%s\n' 'PASS: gateway is validated against the interface subnet, saved to the draft and removed'
fi

if command -v script >/dev/null; then
    printf '??q' | TERM=xterm timeout 10 script -qec "stty rows 28 cols 100; $(printf '%q' "$binary") tui" /dev/null > "$tmp/tui.log"
    grep -q 'SPLITTUN / РАЗДЕЛЬНАЯ МАРШРУТИЗАЦИЯ' "$tmp/tui.log"
    grep -Fq 'О ПРОГРАММЕ' "$tmp/tui.log"
    grep -Fq "SplitTun $version" "$tmp/tui.log"
    printf '%s\n' 'PASS: TUI renders and exits in a pseudoterminal'
fi
