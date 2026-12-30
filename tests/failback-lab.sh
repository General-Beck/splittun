#!/usr/bin/env bash
# Sourced by kernel-vm.sh only inside the diskless QEMU guest.
[[ ${SPLITTUN_QEMU_TEST-} == 1 && -f /vm-splittun/isolated && $$ != 1 ]] || exit 99
set -Eeuo pipefail
kill "$daemon_pid"
wait "$daemon_pid" || :
rm -f "$SPLITTUN_SOCKET"
if [[ -x /usr/bin/setpriv ]]; then
    start_daemon /usr/local/bin/splittun --monitor-routes
else
    start_daemon /usr/local/bin/splittun --monitor-routes --failback-delay 20 --primary-stable 12
fi
v4=198.51.100.13
v6='[2001:db8:ffff::10]'
main_routes() { ip -4 route show table main; ip -6 route show table main; }
original=$(main_routes)
app() {
    bash -c 'echo $$ >/sys/fs/cgroup/app@demo.service/cgroup.procs; exec curl --noproxy "*" -fsS --max-time 3 "http://$0:8088/"' "$1"
}
expect_path() {
    [[ $(app "$v4") == "$1" && $(app "$v6") == "$1" ]]
    [[ $(app 10.51.0.2) == lan ]]
    [[ $(splittun route /app@demo.service "$v4") == *"\"kernel_interface\": \"$2\""* ]]
}
primary() {
    ip route "$1" default via 10.52.0.2 dev vpn0 table 1001
    ip -6 route "$1" default via 2001:db8:52::2 dev vpn0 table 1001
}
backup() {
    ip route "$1" default via 10.51.0.2 dev wan0
    ip -6 route "$1" default via 2001:db8:51::2 dev wan0
}
clock() {
    local now rest
    read -r now rest </proc/uptime
    echo "$((10#${now%.*} * 100 + 10#${now#*.}))"
}
wait_primary() {
    local deadline=$((SECONDS+45)) elapsed
    while (( SECONDS < deadline )); do
        if [[ $(splittun connections) == *'Work → primary: vpn0'* ]]; then
            elapsed=$(( $(clock) - $1 ))
            (( elapsed >= $2 ))
            expect_path vpn vpn0
            echo "PASS: automatic return after ${elapsed}cs (minimum ${2}cs)"
            return
        fi
        sleep .4
    done
    splittun connections
    return 1
}
printf '%s\n' '{"groups":[{"name":"Work","interface":"vpn0","fallback":{"backup":"wan0"},"direct":[{"interface":"wan0","network":"10.51.0.0/24"}]}],"rules":[{"kind":"app","name":"App","value":"/app@demo.service","interface":"vpn0","group":"Work"}]}' >/tmp/failback.json
splittun import /tmp/failback.json >/dev/null
splittun apply >/dev/null
expect_path vpn vpn0
primary del
lost=$(clock)
splittun refresh >/dev/null
expect_path lan wan0
if [[ -x /usr/bin/setpriv ]]; then
    # Change thresholds while on backup. Do not restart or apply a new policy.
    busybox chown 65534:65534 "$SPLITTUN_SOCKET"
    setpriv --reuid=65534 --regid=65534 --clear-groups splittun web --port 0 >/tmp/fb-web.log 2>&1 &
    webpid=$!
    for _ in {1..100}; do grep -q '/#key=' /tmp/fb-web.log && break; sleep .1; done
    base=$(sed -n 's|^SplitTun Web UI: \(http://127.0.0.1:[0-9]*\)/#key=.*|\1|p' /tmp/fb-web.log)
    [[ -n $base ]]
    sed -n 's/^.*#key=/Authorization: Bearer /p' /tmp/fb-web.log >/tmp/fb-auth
    request='{"op":"set_failback","expected":{"failback_delay":0,"primary_stable":0},"timers":{"failback_delay":20,"primary_stable":12}}'
    curl --noproxy '*' --max-time 5 -fsS "$base/api" -H "Origin: $base" -H @/tmp/fb-auth -H 'Content-Type: application/json' -d "$request" |
        grep '"failback_delay":20,"primary_stable":12' >/dev/null
    kill "$webpid"; wait "$webpid" || :
    busybox chown 0:0 "$SPLITTUN_SOCKET"
    rm -f /tmp/fb-auth /tmp/fb-web.log
    expect_path lan wan0
    echo 'PASS: authenticated Web changed timers on an installed backup without restart or apply'
fi
busybox cp /vm-splittun/state.json /tmp/policy
primary add
splittun refresh >/dev/null
[[ $(splittun status) == *'"failback_pending"'* ]]
[[ $(splittun preview) == *'Work: backup: wan0'* ]]
splittun apply >/dev/null
expect_path lan wan0
[[ $(splittun events --json) != *'"primary_restored"'* ]]
sleep 6
report=$(splittun health --json)
[[ $report == *'"delay_left"'* && $report == *'"observation": "route_present"'* ]]
echo 'PASS: preview, apply and passive monitoring respect held backup'
wait_primary "$lost" 2000

# A second loss invalidates the stability window, not the original backup dwell.
primary del
splittun refresh >/dev/null
primary add
splittun refresh >/dev/null
sleep 6
primary del
splittun refresh >/dev/null
[[ $(splittun status) != *'"failback_pending"'* ]]
sleep 15
again=$(clock)
primary add
splittun refresh >/dev/null
[[ $(splittun status) == *'"delay_left": 0'* ]]
expect_path lan wan0
wait_primary "$again" 1200
events=$(splittun events --json)
[[ $(grep -c '"sequence":' <<<"$events") == 4 ]]
[[ $(grep -c '"reason": "primary_restored"' <<<"$events") == 2 ]]
echo 'PASS: flap reset, only two committed loss/return pairs'

# Losing the current backup must override any unexpired hold.
primary del
splittun refresh >/dev/null
primary add
splittun refresh >/dev/null
[[ $(splittun status) == *'"failback_pending"'* ]]
# Without a pre-OUTPUT route the kernel never reaches the marking hook.
# These two host routes retain a positive unmarked control through LAN but
# cannot qualify wan0 as a backup. Neither is a direct-network exception.
ip route add "$v4/32" via 10.51.0.2 dev wan0
ip -6 route add 2001:db8:ffff::10/128 via 2001:db8:51::2 dev wan0
backup del
splittun refresh >/dev/null
[[ $(splittun connections) == *'Work → primary: vpn0'* ]]
[[ $(fetch "$v4") == lan && $(fetch "$v6") == lan ]]
expect_path vpn vpn0
echo 'PASS: loss of backup immediately released a usable primary'
primary del
splittun refresh >/dev/null
[[ $(splittun connections) == *'Work → blocked'* ]]
for dest in "$v4" "$v6"; do
    [[ $(fetch "$dest") == lan ]]
    if app "$dest" >/dev/null 2>&1; then exit 1; fi
done
backup add
ip route del "$v4/32" via 10.51.0.2 dev wan0
ip -6 route del 2001:db8:ffff::10/128 via 2001:db8:51::2 dev wan0
splittun refresh >/dev/null
expect_path lan wan0
primary add
splittun refresh >/dev/null
[[ $(splittun status) == *'"failback_pending"'* ]]
busybox cmp /vm-splittun/state.json /tmp/policy
splittun disable >/dev/null
splittun apply >/dev/null
expect_path vpn vpn0
[[ $(main_routes) == "$original" ]]
echo 'PASS: both lost blocked, direct LAN, disable clears hold, dual-stack and original host routes'
