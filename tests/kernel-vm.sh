#!/usr/bin/env bash
set -Eeuo pipefail
[[ ${SPLITTUN_QEMU_TEST-} == 1 && $$ != 1 && -d /vm-splittun ]] || exit 99
trap 'printf "FAIL line %s\n" "$LINENO"; ip -N -j -4 rule; ip -N -j -6 rule; ip -N -j -4 route show table all; ip -N -j -6 route show table all; nft list ruleset; exit 1' ERR

for mod in nf_tables nft_socket nft_fib_inet nft_masq nft_ct nft_chain_nat veth; do modprobe "$mod"; done
ip link set lo up

setup_peer() {
    local ns=$1 dev=$2 idx=$3 web=/vm-splittun/www-$1
    install -d "$web"
    printf '%s\n' "$ns" > "$web/index.html"
    ip netns add "$ns"
    ip link add "$dev" type veth peer name peer0 netns "$ns"
    ip link set "$dev" up
    ip address add "10.$idx.0.1/24" dev "$dev"
    ip -6 address add "2001:db8:$idx::1/64" dev "$dev" nodad
    ip -n "$ns" link set lo up
    ip -n "$ns" link set peer0 up
    ip -n "$ns" address add "10.$idx.0.2/24" dev peer0
    ip -n "$ns" -6 address add "2001:db8:$idx::2/64" dev peer0 nodad
    for suffix in 10 11 12 13; do
        ip -n "$ns" address add "198.51.100.$suffix/32" dev lo
    done
    ip -n "$ns" -6 address add 2001:db8:ffff::10/128 dev lo nodad
    ip netns exec "$ns" busybox httpd -p 8088 -h "$web"
}
setup_peer lan wan0 51
setup_peer vpn vpn0 52
ip route add default via 10.51.0.2 dev wan0
ip -6 route add default via 2001:db8:51::2 dev wan0
ip route add default via 10.52.0.2 dev vpn0 table 1001
ip -6 route add default via 2001:db8:52::2 dev vpn0 table 1001
ip rule add pref 9999 lookup main
nft add table inet foreign_test
mkdir /sys/fs/cgroup/app@demo.service
printf '198.51.100.12 route.test. route.test\n' >/etc/hosts
printf 'hosts: files dns\n' >/etc/nsswitch.conf

export SPLITTUN_SOCKET=/run/splittun.sock
start_daemon() {
    local -a env_args=()
    if [[ ${2:-} == --monitor-lab ]]; then env_args=(-E SPLITTUN_QEMU_TEST); fi
    systemd-socket-activate "${env_args[@]}" -l "$SPLITTUN_SOCKET" -- "${1:-/usr/local/bin/splittun}" daemon --state /vm-splittun/state.json "${@:2}" &
    daemon_pid=$!
    for _ in {1..60}; do [[ ! -S $SPLITTUN_SOCKET ]] || return 0; sleep .1; done
    return 1
}
start_daemon
if [[ -f /vm-splittun/targets ]]; then
    source /vm-splittun/targets
    exit 0
fi

# Only the native guest contains util-linux setpriv. No external NIC or shared filesystem.
if [[ -x /usr/bin/setpriv ]]; then
    install -d -m 700 -o 65534 -g 65534 /tmp/operator
    busybox chown 65534:65534 "$SPLITTUN_SOCKET"
    setpriv --reuid=65534 --regid=65534 --clear-groups splittun web --interface wan0 --ipv6 \
        --key-file /tmp/operator/key >/tmp/listener.log 2>&1 &
    webpid=$!
    for _ in {1..100}; do grep -q 'SplitTun HTTPS' /tmp/listener.log && break; sleep .1; done
    if ! grep -q 'SplitTun HTTPS' /tmp/listener.log; then cat /tmp/listener.log; exit 1; fi
    url=https://10.51.0.1:9177
    # The VM has no trust store. Use the ephemeral certificate only inside this guest.
    remote() { ip netns exec "$1" curl -ksS --noproxy '*' --max-time 4 "${@:2}"; }
    [[ $(remote lan -o /dev/null -w '%{http_code}' "$url/api" -d '{"op":"status"}' -H "Origin: $url") == 403 ]]
    printf 'Authorization: Bearer %s\n' "$(cat /tmp/operator/key)" >/tmp/operator/auth
    remote lan -f "$url/api" -H "Origin: $url" -H @/tmp/operator/auth -d '{"op":"status"}' | grep '"type":"status"' >/dev/null
    remote lan -f 'https://[2001:db8:51::1]:9177/' | grep 'SplitTun' >/dev/null
    if remote vpn -f https://10.52.0.1:9177/ >/dev/null 2>&1; then exit 1; fi
    ip -n vpn route add 10.51.0.1/32 via 10.52.0.1
    if remote vpn -f "$url/" >/dev/null 2>&1; then exit 1; fi
    ip -n vpn route del 10.51.0.1/32
    kill "$webpid"; wait "$webpid" || :
    busybox chown 0:0 "$SPLITTUN_SOCKET"
    echo 'PASS: remote HTTPS with a key via chosen IPv4 and IPv6 interface; other ingress excluded'
fi

fetch() { curl --noproxy '*' -fsS --max-time 3 "http://$1:8088/"; }
[[ $(fetch 198.51.100.10) == lan ]]
[[ $(fetch '[2001:db8:ffff::10]') == lan ]]
printf '%s\n' 'PASS: unmarked traffic uses LAN'
if [[ -f /vm-splittun/lab ]]; then
    source /vm-splittun/lab
    exit 0
fi
cat >/vm-splittun/rules.json <<'RULES'
{"rules":[
  {"name":"IPv4","enabled":true,"kind":"network","value":"198.51.100.10/32","interface":"vpn0"},
  {"name":"IPv6","enabled":true,"kind":"network","value":"2001:db8:ffff::10/128","interface":"vpn0"},
  {"name":"DNS","enabled":true,"kind":"domain","value":"route.test","interface":"vpn0"},
  {"name":"App","enabled":true,"kind":"app","value":"/app@demo.service","interface":"vpn0"}
]}
RULES
splittun import /vm-splittun/rules.json >/dev/null
splittun preview
splittun apply >/dev/null
[[ $(fetch 198.51.100.10) == vpn ]]
[[ $(fetch 198.51.100.11) == lan ]]
[[ $(fetch 198.51.100.12) == vpn ]]
[[ $(fetch '[2001:db8:ffff::10]') == vpn ]]
[[ $(bash -c 'echo $$ >/sys/fs/cgroup/app@demo.service/cgroup.procs; exec curl --noproxy "*" -fsS --max-time 3 http://198.51.100.13:8088/') == vpn ]]
[[ $(fetch 198.51.100.13) == lan ]]
printf '%s\n' 'PASS: IPv4 CIDR, IPv6 CIDR, DNS and cgroup select VPN; unrelated traffic stays on LAN'
. /vm-splittun/drift

# The whole computer prefers the tunnel, even for the on-link LAN (Amnezia case).
ip rule add pref 9990 lookup 1001
in_app() { bash -c 'echo $$ >/sys/fs/cgroup/app@demo.service/cgroup.procs; exec curl --noproxy "*" -fsS --max-time 3 "http://$0:8088/"' "$1"; }
if fetch 10.51.0.2 >/dev/null 2>&1; then echo 'FAIL: LAN was expected to be hidden by the tunnel'; exit 1; fi
if in_app 10.51.0.2 >/dev/null 2>&1; then echo 'FAIL: LAN was expected to be hidden from the application'; exit 1; fi
state=$(splittun status)
[[ $state == *10.51.0.0/24* && $state == *10.52.0.0/24* ]]
cat >/vm-splittun/auto.json <<'RULES'
{"groups":[{"name":"Full","interface":"vpn0","direct":[{"interface":"wan0"}]}],
 "rules":[{"name":"App","kind":"app","value":"/app@demo.service","interface":"vpn0","group":"Full"}]}
RULES
splittun import /vm-splittun/auto.json >/dev/null
splittun apply >/dev/null
[[ $(in_app 10.51.0.2) == lan ]]
[[ $(in_app '[2001:db8:51::2]') == lan ]]
[[ $(in_app 198.51.100.13) == vpn ]]
if fetch 10.51.0.2 >/dev/null 2>&1; then echo 'FAIL: profile affected the whole system'; exit 1; fi
ip address add 10.71.0.1/24 dev wan0
ip -n lan address add 10.71.0.2/24 dev peer0
splittun refresh >/dev/null
[[ $(in_app 10.71.0.2) == lan ]]
ip link set wan0 down
splittun refresh >/dev/null
nft list chain inet splittun_managed classify | grep '10.71.0.0/24' | grep -q 'drop'
[[ $(in_app 198.51.100.13) == vpn ]]
ip link set wan0 up
ip -6 address add 2001:db8:51::1/64 dev wan0 nodad 2>/dev/null || true
ip route replace default via 10.51.0.2 dev wan0
ip -6 route replace default via 2001:db8:51::2 dev wan0
ip address del 10.71.0.1/24 dev wan0
ip -n lan address del 10.71.0.2/24 dev peer0
splittun refresh >/dev/null
[[ $(in_app 10.51.0.2) == lan ]]
if nft list chain inet splittun_managed classify | grep -q '10.71.0.0/24'; then echo 'FAIL: stale prefix'; exit 1; fi
echo 'PASS: named profile, dual stack, new subnet, offline guard and reconnect'
cat >/vm-splittun/direct.json <<'RULES'
{"rules":[{"name":"App","enabled":true,"kind":"app","value":"/app@demo.service","interface":"vpn0",
  "direct":[{"network":"10.51.0.0/24","interface":"wan0"},{"network":"198.51.100.11/32","interface":"wan0"},{"network":"2001:db8:51::/64","interface":"wan0"}]}]}
RULES
splittun import /vm-splittun/direct.json >/dev/null
splittun apply >/dev/null
[[ $(in_app 10.51.0.2) == lan ]]
[[ $(in_app 198.51.100.11) == lan ]]
[[ $(in_app '[2001:db8:51::2]') == lan ]]
[[ $(in_app 198.51.100.13) == vpn ]]
[[ $(in_app '[2001:db8:ffff::10]') == vpn ]]
if fetch 10.51.0.2 >/dev/null 2>&1; then echo 'FAIL: direct network leaked to other programs'; exit 1; fi
[[ $(fetch 198.51.100.11) == vpn ]]
printf '%s\n' 'PASS: application uses the tunnel and reaches its direct networks; other programs are unchanged'
ip link set wan0 down
if in_app 198.51.100.11 >/dev/null 2>&1; then echo 'FAIL: direct network fell back to the tunnel'; exit 1; fi
[[ $(in_app 198.51.100.13) == vpn ]]
ip link set wan0 up
ip -6 address add 2001:db8:51::1/64 dev wan0 nodad 2>/dev/null || true
ip route replace default via 10.51.0.2 dev wan0
ip -6 route replace default via 2001:db8:51::2 dev wan0
printf '%s\n' 'PASS: a lost direct network is blocked, the tunnel keeps working'
cat >/vm-splittun/direct.json <<'RULES'
{"rules":[{"name":"LAN","enabled":true,"kind":"network","value":"10.51.0.0/24","interface":"wan0"}]}
RULES
splittun import /vm-splittun/direct.json >/dev/null
splittun apply >/dev/null
[[ $(fetch 10.51.0.2) == lan ]]
[[ $(fetch 198.51.100.11) == vpn ]]
printf '%s\n' 'PASS: one network rule opens the LAN for every program'
ip rule del pref 9990
trace_app() { splittun route /app@demo.service "$1"; }
check_banks() {
    local family lines
    for family in -4 -6; do
        lines=$(ip "$family" rule show | grep -E '^80[0-9][0-9]:.*fwmark')
        [[ $(printf '%s\n' "$lines" | grep -c fwmark) == "$1" ]]
        [[ $(printf '%s\n' "$lines" | grep -Ec '^(8000|8064):') == 1 ]]
    done
}
restart_with_saved_policy() {
    local state
    kill "$daemon_pid"
    wait "$daemon_pid" || :
    rm -f "$SPLITTUN_SOCKET"
    if [[ $2 == restore ]]; then
        busybox cp /vm-splittun/state-0.11.json /vm-splittun/state.json
    fi
    start_daemon "$1"
    state=$(splittun status)
    [[ $state == *'"revision": 113'* && $state == *'"installed": true'* ]]
    [[ $state == *'"active": {'*'"Saved"'*'"Office"'*'"backup": "wan0"'*'10.51.0.0/24'* ]]
    [[ $(splittun config) == *'"Pending"'*'"Draft LAN"'* ]]
    [[ $(in_app 198.51.100.13) == vpn && $(fetch 198.51.100.13) == lan ]]
    [[ $(in_app 10.51.0.2) == lan ]]
    trace_app 10.51.0.2 | grep -F '"decision": "direct"' >/dev/null
    check_banks 2
    echo "PASS: $("$1" --version) restored active not draft ($2), revision, aliases, direct, backup and single rule bank"
}
restart_with_saved_policy /usr/local/bin/splittun restore
restart_with_saved_policy /usr/local/bin/splittun restart
if [[ -x /vm-splittun/previous ]]; then
    restart_with_saved_policy /vm-splittun/previous restore
    restart_with_saved_policy /usr/local/bin/splittun restart
else
    echo 'SKIP: no previous DEB supplied for network rollback'
fi
# Primary and backup lead to different HTTP peers with the same address.
cat >/vm-splittun/fallback.json <<'RULES'
{"connections":{"vpn0":"Office","wan0":"Home"},"groups":[{"name":"Work","interface":"vpn0","fallback":{"backup":"wan0"},"direct":[{"interface":"wan0"}]}],
"rules":[{"name":"App","kind":"app","value":"/app@demo.service","interface":"vpn0","group":"Work"}]}
RULES
splittun import /vm-splittun/fallback.json >/dev/null
splittun apply >/dev/null
uptime_cs() {
    local now rest
    read -r now rest </proc/uptime
    echo "$((10#${now%.*} * 100 + 10#${now#*.}))"
}
await_exit() {
    local start
    start=$(uptime_cs)
    for _ in {1..28}; do
        if splittun connections | grep -F "Work → $1" >/dev/null; then
            echo "Work → $1 in $(( $(uptime_cs) - start )) centiseconds"
            return
        fi
        sleep .5
    done
    splittun connections; return 1
}
[[ $(in_app 198.51.100.13) == vpn && $(fetch 198.51.100.13) == lan ]]
trace_app 198.51.100.13 | grep -F '"kernel_interface": "vpn0"' >/dev/null
trace_app 10.51.0.2 | grep -F '"decision": "direct"' >/dev/null
# Count only new external connections, not late ACKs or direct LAN traffic.
for peer in lan vpn; do
    ip netns exec "$peer" nft 'add table inet observe; add chain inet observe http { type filter hook input priority 0; policy accept; }'
    ip netns exec "$peer" nft 'add rule inet observe http ip daddr 198.51.100.13 tcp dport 8088 tcp flags & syn == syn counter'
    ip netns exec "$peer" nft 'add rule inet observe http ip6 daddr 2001:db8:ffff::10 tcp dport 8088 tcp flags & syn == syn counter'
done
received() {
    ip netns exec "$1" nft list chain inet observe http | busybox awk '/counter packets/ {n+=$(NF-2)} END {print n+0}'
}
must_block() {
    local lan vpn
    lan=$(received lan); vpn=$(received vpn)
    if in_app "$1" >/dev/null 2>&1; then echo "FAIL: unexpected connection to $1"; exit 1; fi
    [[ $(received lan) == "$lan" && $(received vpn) == "$vpn" ]]
}
v4=198.51.100.13
v6='[2001:db8:ffff::10]'
main_routes() { ip -4 route show table main; ip -6 route show table main; }
original=$(main_routes)
has_events=0
if splittun events --help >/dev/null 2>&1; then
    has_events=1
    [[ $(splittun events --json) == '[]' ]]
fi
for round in {1..10}; do
    ip route del default via 10.52.0.2 dev vpn0 table 1001
    ip -6 route del default via 2001:db8:52::2 dev vpn0 table 1001
    if (( round > 1 && round < 10 )); then splittun refresh >/dev/null; fi
    await_exit "backup: wan0"
    before=$(received lan)
    [[ $(in_app "$v4") == lan && $(in_app "$v6") == lan ]]
    (( $(received lan) >= before + 2 ))
    [[ $(fetch "$v4") == lan && $(in_app 10.51.0.2) == lan ]]
    check_banks 1
    ip route add default via 10.52.0.2 dev vpn0 table 1001
    ip -6 route add default via 2001:db8:52::2 dev vpn0 table 1001
    if (( round > 1 && round < 10 )); then splittun refresh >/dev/null; fi
    await_exit "primary: vpn0"
    before=$(received vpn)
    [[ $(in_app "$v4") == vpn && $(in_app "$v6") == vpn ]]
    (( $(received vpn) >= before + 2 ))
    [[ $(fetch "$v4") == lan && $(in_app 10.51.0.2) == lan ]]
    check_banks 2
    [[ $(main_routes) == "$original" ]]
    echo "PASS: failover and failback cycle $round, dual stack, counters, LAN, rules and main routes"
done
if (( has_events )); then
    history=$(splittun events --json --limit 20 --group Work)
    [[ $history == *'"sequence": 20,'*'"sequence": 1,'* ]]
    [[ $(grep -c '"reason": "route_missing"' <<<"$history") == 10 ]]
    [[ $(grep -c '"reason": "primary_restored"' <<<"$history") == 10 ]]
    [[ $(grep -Ec '"timestamp": "[0-9-]+T[0-9:.]+Z"' <<<"$history") == 20 ]]
    echo 'PASS: ten recorded route losses, ten restorations with UTC timestamps, no duplicate transitions'
fi
# Drop the SYN in the peer without removing any route.
ip netns exec vpn nft 'add chain inet observe silent { type filter hook input priority 1; policy accept; }'
ip netns exec vpn nft 'add rule inet observe silent ip daddr 198.51.100.13 tcp dport 8088 drop'
before=$(received vpn)
if in_app "$v4" >/dev/null 2>&1; then exit 1; fi
(( $(received vpn) > before ))
splittun refresh >/dev/null
trace_app "$v4" | grep -F '"kernel_interface": "vpn0"' >/dev/null
await_exit "primary: vpn0"
if (( has_events )); then [[ $(splittun events --json --limit 20 --group Work) == "$history" ]]; fi
ip netns exec vpn nft flush chain inet observe silent
[[ $(in_app "$v4") == vpn ]]
echo 'PASS: silent server, route retained, no automatic failover'
ip route del default via 10.52.0.2 dev vpn0 table 1001
ip -6 route del default via 2001:db8:52::2 dev vpn0 table 1001
for style in default halves; do
    routes4=(default); routes6=(default)
    if [[ $style == halves ]]; then routes4=(0.0.0.0/1 128.0.0.0/1); routes6=(::/1 8000::/1); fi
    for dst in "${routes4[@]}"; do ip route add "$dst" via 10.52.0.2 dev vpn0 table 1001; done
    splittun refresh >/dev/null
    await_exit "primary: vpn0"
    [[ $(in_app "$v4") == vpn ]]
    must_block "$v6"
    for dst in "${routes6[@]}"; do ip -6 route add "$dst" via 2001:db8:52::2 dev vpn0 table 1001; done
    for dst in "${routes4[@]}"; do ip route del "$dst" via 10.52.0.2 dev vpn0 table 1001; done
    splittun refresh >/dev/null
    await_exit "primary: vpn0"
    [[ $(in_app "$v6") == vpn ]]
    must_block "$v4"
    for dst in "${routes6[@]}"; do ip -6 route del "$dst" via 2001:db8:52::2 dev vpn0 table 1001; done
    echo "PASS: $style IPv4-only and IPv6-only, missing family blocked"
done
await_exit "backup: wan0"
[[ $(in_app 198.51.100.13) == lan && $(in_app '[2001:db8:ffff::10]') == lan ]]
trace_app 198.51.100.13 | grep -F '"kernel_interface": "wan0"' >/dev/null
splittun group-save Work @Office --allow wan0 --backup missing0 >/dev/null
[[ $(in_app 198.51.100.13) == lan ]]
splittun apply >/dev/null
must_block "$v4"
must_block "$v6"
trace_app 198.51.100.13 | grep -F '"decision": "blocked"' >/dev/null
[[ $(in_app 10.51.0.2) == lan ]]
splittun group-save Work @Office --allow wan0 --on-loss system >/dev/null
must_block "$v4"
must_block "$v6"
[[ $(in_app 10.51.0.2) == lan && $(fetch "$v4") == lan ]]
echo 'PASS: lost exits block external traffic, system draft inactive and direct LAN reachable'
splittun apply >/dev/null
[[ $(in_app 198.51.100.13) == lan ]]
trace_app 198.51.100.13 | grep -F '"decision": "system"' >/dev/null
splittun group-save Work @Office --allow wan0 --on-loss block >/dev/null
splittun apply >/dev/null
[[ $(in_app 10.52.0.2) == vpn ]]
must_block "$v4"
must_block "$v6"
echo 'PASS: private tunnel route works without default under block'
splittun group-save Work @Office --allow wan0 --on-loss system >/dev/null
splittun apply >/dev/null
ip route add default via 10.52.0.2 dev vpn0 table 1001
ip -6 route add default via 2001:db8:52::2 dev vpn0 table 1001
await_exit "primary: vpn0"
[[ $(in_app 198.51.100.13) == vpn && $(in_app 10.51.0.2) == lan ]]
echo 'PASS: group failover, direct networks, both links lost, explicit system, automatic failback and marked lookup'
splittun import /vm-splittun/rules.json >/dev/null
splittun apply >/dev/null

# Switch the active rule bank and exercise cleanup of the abandoned bank.
# Applying an unchanged policy keeps its bank, so find out which one is active.
old=8000 new=8064
if [[ -z $(ip -4 rule show pref 8000) ]]; then old=8064 new=8000; fi
[[ -n $(ip -4 rule show pref $old) && -z $(ip -4 rule show pref $new) ]]
sed -i 's/"interface":"vpn0"/"interface":"wan0"/' /vm-splittun/rules.json
splittun import /vm-splittun/rules.json >/dev/null
splittun apply >/dev/null
[[ $(fetch 198.51.100.10) == lan ]]
[[ -n $(ip -4 rule show pref $new) && -n $(ip -6 rule show pref $new) ]]
[[ -z $(ip -4 rule show pref $old) && -z $(ip -6 rule show pref $old) ]]
[[ -z $(ip -4 route show table $((old + 34100)) proto 242 2>/dev/null || true) ]]
[[ -z $(ip -6 route show table $((old + 34100)) proto 242 2>/dev/null || true) ]]
printf '%s\n' 'PASS: second apply switches banks and cleans the old policy'

# A chosen gateway supplies the only default route of a tunnel that has none (ZeroTier case).
sed -i 's/"interface":"wan0"/"interface":"vpn0"/' /vm-splittun/rules.json
ip route del default via 10.52.0.2 dev vpn0 table 1001
splittun import /vm-splittun/rules.json >/dev/null
splittun apply >/dev/null
if fetch 198.51.100.10 >/dev/null 2>&1; then echo 'FAIL: no gateway, but traffic passed'; exit 1; fi
main_before=$(ip route show table main; ip route show table 1001)
if splittun gateway vpn0 198.51.100.99 2>/dev/null; then echo 'FAIL: off-link gateway accepted'; exit 1; fi
found=$(splittun gateways vpn0); printf '%s\n' "$found"
[[ $found == *'10.52.0.2 '* ]]
splittun gateway vpn0 10.52.0.2 >/dev/null
if fetch 198.51.100.10 >/dev/null 2>&1; then echo 'FAIL: draft changed live traffic'; exit 1; fi
splittun apply >/dev/null
[[ $(fetch 198.51.100.10) == vpn ]]
[[ $(fetch 198.51.100.12) == vpn ]]
[[ $(fetch 198.51.100.11) == lan ]]
[[ $main_before == "$(ip route show table main; ip route show table 1001)" ]]
splittun gateway vpn0 10.52.0.99 >/dev/null
splittun apply >/dev/null
if fetch 198.51.100.10 >/dev/null 2>&1; then echo 'FAIL: dead gateway fell back'; exit 1; fi
[[ $(fetch 198.51.100.11) == lan ]]
splittun gateway vpn0 10.52.0.2 >/dev/null
splittun apply >/dev/null
[[ $(fetch 198.51.100.10) == vpn ]]
printf '%s\n' 'PASS: chosen gateway carries selected traffic only, system routes unchanged, dead gateway blocks'

# Observe the pre-reconciliation state without racing the daemon's timer.
kill -STOP "$daemon_pid"
for _ in {1..50}; do
    if grep -Eq '^State:.*T ' "/proc/$daemon_pid/status"; then break; fi
    sleep .05
done
grep -Eq '^State:.*T ' "/proc/$daemon_pid/status"
ip link set vpn0 down
ip link set vpn0 up
if result=$(fetch 198.51.100.10 2>/dev/null); then
    echo "FAIL: selected destination answered via $result while reconciliation was paused"
    exit 1
fi
echo 'PASS: traffic blocked before reconciliation'
kill -CONT "$daemon_pid"
splittun refresh >/dev/null
[[ $(fetch 198.51.100.10) == vpn ]]
echo 'PASS: explicit refresh used VPN'

# Repeat with normal periodic reconciliation. No refresh and no LAN answer allowed.
ip link set vpn0 down
ip link set vpn0 up
for i in {1..50}; do
    if result=$(fetch 198.51.100.10 2>/dev/null); then
        if [[ $result != vpn ]]; then echo "FAIL: unexpected reconnect path: $result"; exit 1; fi
        echo "AUTO-RESTORE: $result on check $i"
        break
    fi
    sleep 1
done
[[ $result == vpn && $(fetch 198.51.100.11) == lan ]]
echo 'PASS: automatic reconciliation used VPN, control stayed on LAN'

splittun import /vm-splittun/rules.json >/dev/null
splittun apply >/dev/null
ip link del vpn0
if fetch 198.51.100.10 >/dev/null 2>&1 || fetch '[2001:db8:ffff::10]' >/dev/null 2>&1; then
    printf '%s\n' 'FAIL: matched traffic fell back to LAN before reconciliation' >&2
    exit 1
fi
splittun refresh >/dev/null
if fetch 198.51.100.10 >/dev/null 2>&1 || fetch '[2001:db8:ffff::10]' >/dev/null 2>&1; then
    printf '%s\n' 'FAIL: matched traffic fell back to LAN' >&2
    exit 1
fi
[[ $(fetch 198.51.100.11) == lan ]]
splittun disable >/dev/null
[[ $(fetch 198.51.100.10) == lan ]]
[[ $(fetch '[2001:db8:ffff::10]') == lan ]]
for pref in 8000 8064; do [[ -z $(ip -4 rule show pref $pref) && -z $(ip -6 rule show pref $pref) ]]; done
[[ -z $(ip -4 route show table all proto 242) && -z $(ip -6 route show table all proto 242) ]]
ip rule show pref 9999 | grep -q main
nft list table inet foreign_test >/dev/null
if nft list table inet splittun_managed >/dev/null 2>&1; then exit 1; fi
printf '%s\n' 'PASS: VPN loss blocks selected traffic; disable removes only owned rules, tables and routes'

# Real kernel tunnel over the LAN. The encrypted packets keep the application's socket.
. /vm-splittun/tunnel
modprobe "$tunnel"
ip netns add tun
ip -n lan link add awgs type "$tunnel"
ip link add awg0 type "$tunnel"
umask 077
"$tool" genkey >/vm-splittun/client.key
"$tool" genkey >/vm-splittun/server.key
client=$("$tool" pubkey </vm-splittun/client.key)
server=$("$tool" pubkey </vm-splittun/server.key)
ip netns exec lan "$tool" set awgs listen-port 51820 private-key /vm-splittun/server.key peer "$client" allowed-ips 10.60.0.1/32
"$tool" set awg0 private-key /vm-splittun/client.key peer "$server" endpoint 10.51.0.2:51820 allowed-ips 0.0.0.0/0
# The server's UDP socket stays in the LAN namespace.
ip -n lan link set awgs netns tun
ip -n tun link set lo up
ip -n tun link set awgs up
ip -n tun address add 10.60.0.2/24 dev awgs
ip -n tun address add 198.51.100.13/32 dev lo
install -d /vm-splittun/www-tun
printf 'tun\n' >/vm-splittun/www-tun/index.html
ip netns exec tun busybox httpd -p 8088 -h /vm-splittun/www-tun
ip address add 10.60.0.1/32 dev awg0
ip link set awg0 up
ip route add default dev awg0 table 1002
ip rule add pref 9980 to 10.51.0.2 lookup main
ip rule add pref 9990 lookup 1002
cat >/vm-splittun/direct.json <<'RULES'
{"rules":[{"name":"App","enabled":true,"kind":"app","value":"/app@demo.service","interface":"awg0",
  "direct":[{"network":"198.51.100.11/32","interface":"wan0"}]}]}
RULES
splittun import /vm-splittun/direct.json >/dev/null
splittun apply >/dev/null
sent() { cat /sys/class/net/awg0/statistics/tx_packets; }
before=$(sent)
[[ $(in_app 198.51.100.13) == tun ]]
[[ $(in_app 198.51.100.11) == lan ]]
sleep 1
count=$(( $(sent) - before ))
printf 'tunnel packets: %s\n' "$count"
(( count > 0 && count < 60 ))
[[ $(fetch 198.51.100.13) == tun ]]
# A new port of the running tunnel is picked up by refresh.
"$tool" set awg0 listen-port 40404
splittun refresh >/dev/null
rules=$(nft list chain inet splittun_managed classify)
[[ $rules == *'udp sport 40404 return'* ]]
before=$(sent)
[[ $(in_app 198.51.100.13) == tun ]]
(( $(sent) - before < 60 ))
splittun disable >/dev/null
printf 'PASS: application works through a real %s tunnel without looping packets\n' "$tunnel"
