#!/usr/bin/env bash
# Sourced only inside the disposable amd64 guest. No external NIC or host mounts.
[[ ${SPLITTUN_QEMU_TEST-} == 1 && -f /vm-splittun/isolated && $$ != 1 ]] || exit 99
set -Eeuo pipefail

for ns in lan vpn; do
    ip netns exec "$ns" nft 'add table inet observed; add chain inet observed seen { type filter hook input priority -5; policy accept; }'
    ip netns exec "$ns" nft 'add rule inet observed seen ip daddr 198.51.100.12/31 tcp dport 8088 tcp flags & syn == syn counter'
done
ip netns exec vpn nft 'add chain inet observed wrong { type filter hook input priority -4; policy accept; }'
ip netns exec vpn nft 'add chain inet observed fault { type filter hook input priority 0; policy accept; }'
packets() {
    ip netns exec "$1" nft list chain inet observed "$2" |
        busybox awk '/counter packets/ {for (i=1;i<NF;i++) if ($i=="packets") {print $(i+1); found=1}} END {if (!found) exit 1}'
}
defaults() { ip -4 route show table main default; ip -6 route show table main default; }
original=$(defaults)
# Positive control before measuring daemon traffic.
[[ $(fetch 198.51.100.13) == lan ]]
lan_start=$(packets lan seen)
(( lan_start > 0 ))
check_path() {
    if [[ $(packets lan seen) != "$lan_start" ]]; then
        echo 'FAIL: unexpected daemon probe SYN on LAN'
        exit 1
    fi
    [[ $(packets vpn wrong) == 0 ]]
}
expect_ingress() {
    ip netns exec vpn nft flush chain inet observed wrong
    ip netns exec vpn nft "add rule inet observed wrong iifname != \"$1\" ip daddr 198.51.100.12/31 tcp dport 8088 tcp flags & syn == syn counter"
}
restart_monitor() {
    kill "$daemon_pid"
    wait "$daemon_pid" || :
    rm -f "$SPLITTUN_SOCKET"
    start_daemon /usr/local/bin/splittun "$1"
}
activate_group() {
    printf '{"groups":[{"name":"Lab-%s","interface":"%s","direct":[{"interface":"wan0","network":"10.51.0.0/24"}]}],"rules":[{"name":"App","kind":"app","value":"/app@demo.service","interface":"%s","group":"Lab-%s"}]}\n' \
        "$dev" "$dev" "$dev" "$dev" >/tmp/daemon-health.json
    splittun import /tmp/daemon-health.json >/dev/null
    splittun apply >/dev/null
    busybox cp /vm-splittun/state.json /tmp/health-policy
}
assert_policy() {
    check_path
    [[ $(defaults) == "$original" ]]
    [[ $(splittun --lang en connections) == *"Lab-$dev → primary: $dev"* ]]
    [[ $(splittun events --json) == '[]' ]]
    [[ $(splittun route /app@demo.service 10.51.0.2) == *'"decision": "direct"'* ]]
    busybox cmp /vm-splittun/state.json /tmp/health-policy
}
wait_for() {
    local end=$((SECONDS + 40)) key=${3:-}
    while (( SECONDS < end )); do
        health=$(splittun health --json)
        check_path
        if [[ $health == *"\"group\": \"Lab-$dev\""* && $health == *'"fresh": true'* &&
              $health == *"\"observation\": \"$1\""* && $health == *"\"state\": \"$2\""* &&
              $health == *"$key"* ]]; then
            echo "OBSERVED $dev: $1 $2 $key"
            return
        fi
        sleep .15
    done
    echo "FAIL: expected $dev $1 $2 $key; got $health"
    exit 1
}

dev=vpn0
expect_ingress peer0
activate_group
health=$(splittun health --json)
[[ $health == *'"mode": "off"'* && $health == *'"groups": []'* ]]
restart_monitor --monitor-routes
wait_for route_present unknown
[[ $health == *'"mode": "routes"'* && $health == *'"last_full_success_utc": null'* ]]
[[ $(packets vpn seen) == 0 ]]
assert_policy
echo 'PASS: default off; passive group route present but reachability unknown, no probe SYNs'
splittun group-monitor "Lab-$dev" off
[[ $(splittun health --json) == *'"paused": true'* ]]
restart_monitor --monitor-routes
health=$(splittun health --json)
[[ $health == *'"paused": true'* && $health == *'"last_checked_utc": null'* ]]
[[ $(splittun health-events --json) == '[]' ]]
splittun group-monitor "Lab-$dev" on
wait_for route_present unknown
assert_policy
[[ $(packets vpn seen) == 0 ]]
echo 'PASS: per-group pause survived daemon restart, resumed without policy drift or probes'
splittun disable >/dev/null
restart_monitor --monitor-lab
[[ $(splittun health --json) == *'"mode": "lab"'* ]]

exercise_monitor() {
    local dev=$1 ingress=$2 table=$3 before check prior end history_before
    expect_ingress "$ingress"
    # Initial route for sockets already bound to the test device, guest only.
    ip rule add pref 9980 to 198.51.100.12/31 oif "$dev" lookup "$table"
    before=$(packets vpn seen)
    activate_group
    wait_for both_replied responding
    [[ $health != *'"last_full_success_utc": null'* ]]
    (( $(packets vpn seen) >= before + 4 ))
    assert_policy
    # A draft with a different exit may not replace the active observation.
    splittun group-save "Lab-$dev" wan0 >/dev/null
    busybox cp /vm-splittun/state.json /tmp/health-policy
    check=$(splittun health --json)
    [[ $check == *'"state": "responding"'* && $check == *"\"interface\": \"$dev\""* ]]
    ip netns exec vpn nft 'add rule inet observed fault ip daddr 198.51.100.12 tcp dport 8088 drop'
    wait_for one_silent responding
    [[ $health == *'"failure_streak": 0'* && $health == *'"success_streak": 0'* ]]
    history_before=$(splittun health-events --group "Lab-$dev" --json)
    [[ $history_before == *'"new": "responding"'* && $history_before != *'"new": "unconfirmed"'* ]]
    ip netns exec vpn nft 'add rule inet observed fault ip daddr 198.51.100.13 tcp dport 8088 drop'
    # Wait for the first SYN of a new round. Status must return before either
    # of the two sequential transport timeouts can complete the round.
    prior=$(packets vpn seen)
    end=$((SECONDS + 12))
    until (( $(packets vpn seen) > prior )); do
        check_path
        (( SECONDS < end ))
        sleep .05
    done
    check=$(timeout 3 splittun status)
    [[ $check == *'"installed": true'* && $(splittun health --json) == *'"observation": "one_silent"'* ]]
    echo "PASS: $dev status returned during a pending daemon check; draft did not redirect probes"
    wait_for both_silent responding '"failure_streak": 1'
    wait_for both_silent responding '"failure_streak": 2'
    # No journal entry for the two incomplete failure streaks.
    [[ $(splittun health-events --group "Lab-$dev" --json) == "$history_before" ]]
    wait_for both_silent unconfirmed '"failure_streak": 3'
    check=$(splittun health-events --group "Lab-$dev" --limit 1 --json)
    [[ $check == *'"previous": "responding"'* && $check == *'"new": "unconfirmed"'* ]]
    assert_policy
    ip netns exec vpn nft flush chain inet observed fault
    wait_for both_replied unconfirmed '"success_streak": 1'
    [[ $(splittun health-events --group "Lab-$dev" --limit 1 --json) == "$check" ]]
    wait_for both_replied responding
    check=$(splittun health-events --group "Lab-$dev" --limit 1 --json)
    [[ $check == *'"previous": "unconfirmed"'* && $check == *'"new": "responding"'* ]]
    if splittun group-monitor "Lab-$dev" on >/dev/null 2>&1; then exit 1; fi
    echo "PASS: $dev health journal shows loss and recovery separately from exit changes"
    assert_policy
    echo "PASS: $dev recovered, ingress=$ingress VPN SYNs=$(( $(packets vpn seen) - before )) LAN probe SYNs=0, no exit event or policy drift"
    splittun disable >/dev/null
    [[ $(splittun health --json) == *'"groups": []'* ]]
    prior=$(packets vpn seen)
    sleep 5
    check_path
    [[ $(packets vpn seen) == "$prior" && $(splittun health --json) == *'"groups": []'* ]]
    echo "PASS: $dev no probes or late results after disable"
    ip rule del pref 9980 to 198.51.100.12/31 oif "$dev" lookup "$table"
}

exercise_monitor vpn0 peer0 1001
. /vm-splittun/tunnel
modprobe "$tunnel"
ip -n vpn link add awgs type "$tunnel"
ip link add awg0 type "$tunnel"
umask 077
"$tool" genkey >/tmp/client.key
"$tool" genkey >/tmp/server.key
client=$("$tool" pubkey </tmp/client.key)
server=$("$tool" pubkey </tmp/server.key)
ip netns exec vpn "$tool" set awgs listen-port 51820 private-key /tmp/server.key peer "$client" allowed-ips 10.60.0.1/32
"$tool" set awg0 private-key /tmp/client.key peer "$server" endpoint 10.52.0.2:51820 allowed-ips 0.0.0.0/0
ip -n vpn address add 10.60.0.2/24 dev awgs
ip -n vpn link set awgs up
ip address add 10.60.0.1/32 dev awg0
ip link set awg0 up
ip route add default dev awg0 table 1002
exercise_monitor awg0 awgs 1002
[[ $(cat /sys/class/net/awg0/statistics/tx_packets) -gt 0 ]]
echo "PASS: $tunnel carried daemon checks over the real kernel tunnel"
