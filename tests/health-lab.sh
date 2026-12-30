#!/usr/bin/env bash
# Sourced only by the disposable amd64 guest. Never run on a host.
[[ ${SPLITTUN_QEMU_TEST-} == 1 && -f /vm-splittun/isolated && $$ != 1 ]] || exit 99
set -Eeuo pipefail

# Both peers serve these two addresses. A wrong path would still return HTTP 200.
# Count SYNs before fault injection, including requests that never get a response.
for ns in lan vpn; do
    ip netns exec "$ns" nft 'add table inet health; add chain inet health seen { type filter hook input priority -5; policy accept; }'
    ip netns exec "$ns" nft 'add rule inet health seen ip daddr 198.51.100.12/31 tcp dport 8088 tcp flags & syn == syn counter'
done
ip netns exec vpn nft 'add chain inet health wrong { type filter hook input priority -4; policy accept; }'
ip netns exec vpn nft 'add chain inet health fault { type filter hook input priority 0; policy accept; }'
packets() {
    ip netns exec "$1" nft list chain inet health "$2" |
        busybox awk '/counter packets/ {for (i=1;i<NF;i++) if ($i=="packets") {print $(i+1); found=1}} END {if (!found) exit 1}'
}
defaults() { ip -4 route show table main default; ip -6 route show table main default; }
original=$(defaults)
[[ $(fetch 198.51.100.13) == lan ]]
lan_start=$(packets lan seen)
(( lan_start > 0 ))

assert_path() {
    local now
    now=$(packets lan seen)
    if [[ $now != "$lan_start" ]]; then echo "FAIL: unexpected HTTP SYN on LAN ($lan_start -> $now)"; exit 1; fi
    [[ $(packets vpn wrong) == 0 && $(defaults) == "$original" ]]
}

# The child joins the application cgroup before opening the socket. No curlrc,
# DNS names, proxy, redirects or user-supplied URLs. if! requires a device.
app_http() {
    local ip=$1
    case $ip in 198.51.100.12|198.51.100.13|10.51.0.2) ;; *) exit 99 ;; esac
    shift
    bash -c 'set -e; echo $$ >/sys/fs/cgroup/app@demo.service/cgroup.procs
        exec curl -q -4 --noproxy "*" -fs --max-time "$1" "${@:2}" "http://$0:8088/"' "$ip" "$@"
}
trace() { splittun route /app@demo.service "$1"; }
check_policy() {
    local report
    report=$(splittun connections)
    [[ $report == *"Lab-$dev → primary: $dev"* ]]
    [[ $(trace 10.51.0.2) == *'"decision": "direct"'* ]]
    [[ $(app_http 10.51.0.2 3) == lan && $(fetch 198.51.100.11) == lan ]]
    [[ $(splittun events --json) == '[]' ]]
    busybox cmp /vm-splittun/state.json /tmp/saved-policy
    assert_path
}

# Observation has no policy writes. Only a pair of timeouts counts as a failed
# round; one reachable endpoint invalidates a common-outage diagnosis.
observe() {
    local ip report body rc successes=0
    for ip in 198.51.100.12 198.51.100.13; do
        report=$(trace "$ip")
        if [[ $report == *'"lookup": "unavailable"'* || $report == *'"decision": "blocked"'* ]]; then
            result=no_route; verdict=unknown
            failures=0; recoveries=0
            return
        fi
        [[ $report == *'"decision": "application"'* && $report == *"\"kernel_interface\": \"$dev\""* ]]
        rc=0
        body=$(app_http "$ip" 2 --interface "if!$dev") || rc=$?
        assert_path
        # Record receiver evidence for the harness, never for the verdict.
        inner+=("$(packets vpn seen)")
        if (( rc == 0 )); then
            [[ $body == vpn ]]
            successes=$((successes + 1))
        else
            [[ $rc == 28 ]] # only the simulated timeout, never a binding error
        fi
    done
    case $successes in
        0) result=both_silent; recoveries=0; failures=$((failures + 1))
           if (( failures >= 3 )); then verdict=unconfirmed; fi ;;
        1) result=one_silent; failures=0; recoveries=0 ;;
        2) result=both_replied; failures=0; recoveries=$((recoveries + 1))
           if (( recoveries >= 2 )); then verdict=responding; fi ;;
    esac
}
round() {
    local dropped
    local -a inner
    inner=("$(packets vpn seen)")
    if [[ ${3:-} == transport ]]; then dropped=$(packets vpn fault); fi
    observe
    printf 'HEALTH %s: %s, failures=%d successes=%d verdict=%s\n' "$dev" "$result" "$failures" "$recoveries" "$verdict"
    [[ $result == "$1" && $verdict == "$2" ]]
    assert_path
    if [[ ${3:-} == transport ]]; then
        (( $(packets vpn fault) > dropped && inner[0] == inner[1] && inner[1] == inner[2] ))
    elif [[ $result != no_route ]]; then
        (( inner[0] < inner[1] && inner[1] < inner[2] ))
    fi
}

concurrent_status() {
    local before pid status rc=0
    before=$(packets vpn seen)
    # Capture the expected timeout inside the worker, before the guest's
    # inherited ERR trap could treat it as an unexpected script failure.
    (
        app_http 198.51.100.12 6 --interface "if!$dev" >/tmp/http-result || rc=$?
        printf '%s\n' "$rc" >/tmp/http-status
    ) &
    pid=$!
    for _ in {1..30}; do
        if (( $(packets vpn seen) > before )); then break; fi
        sleep .05
    done
    (( $(packets vpn seen) > before ))
    status=$(timeout 3 splittun status)
    [[ $status == *'"installed": true'* ]]
    kill -0 "$pid"
    wait "$pid"
    rc=$(cat /tmp/http-status)
    assert_path
    [[ $rc == 28 && ! -s /tmp/http-result ]] || { echo "FAIL: expected timeout, curl returned $rc"; exit 1; }
    echo "PASS: $dev status returned during a pending HTTP request"
}

exercise() {
    local dev=$1 ingress=$2 table=$3 result failures=0 recoveries=0 verdict=unknown before
    # A socket bound to a device needs an initial route before OUTPUT can mark
    # it. This guest-only selector affects only these bound sockets, not the
    # ordinary app/control or main defaults. Check the unbound path separately.
    ip rule add pref 9980 to 198.51.100.12/31 oif "$dev" lookup "$table"
    ip netns exec vpn nft flush chain inet health wrong
    ip netns exec vpn nft "add rule inet health wrong iifname != \"$ingress\" ip daddr 198.51.100.12/31 tcp dport 8088 tcp flags & syn == syn counter"
    printf '{"groups":[{"name":"Lab-%s","interface":"%s","direct":[{"interface":"wan0","network":"10.51.0.0/24"}]}],"rules":[{"name":"App","kind":"app","value":"/app@demo.service","interface":"%s","group":"Lab-%s"}]}\n' \
        "$dev" "$dev" "$dev" "$dev" >/tmp/health.json
    splittun import /tmp/health.json >/dev/null
    splittun apply >/dev/null
    busybox cp /vm-splittun/state.json /tmp/saved-policy
    before=$(packets vpn seen)
    [[ $(app_http 198.51.100.13 3) == vpn ]]
    check_policy
    round both_replied unknown
    round both_replied responding

    ip netns exec vpn nft 'add rule inet health fault ip daddr 198.51.100.12 tcp dport 8088 drop'
    concurrent_status
    round one_silent responding
    ip netns exec vpn nft 'add rule inet health fault ip daddr 198.51.100.13 tcp dport 8088 drop'
    round both_silent responding
    round both_silent responding
    round both_silent unconfirmed
    check_policy
    echo "PASS: $dev both endpoints silent with routes intact; cause unknown, no exit event"
    ip netns exec vpn nft flush chain inet health fault
    round both_replied unconfirmed
    round both_replied responding
    check_policy
    echo "PASS: $dev 3-failure/2-success thresholds, ingress=$ingress, VPN SYNs=$(( $(packets vpn seen) - before )), LAN probe SYNs=0"

    if [[ $dev == vpn0 ]]; then
        # Only the harness changes the route, independently of probe results.
        ip route del default via 10.52.0.2 dev vpn0 table 1001
        splittun refresh >/dev/null
        before=$(packets vpn seen)
        round no_route unknown
        if app_http 198.51.100.13 2 >/dev/null; then echo 'FAIL: missing IPv4 route did not block'; exit 1; fi
        [[ $(packets vpn seen) == "$before" ]]
        assert_path
        ip route add default via 10.52.0.2 dev vpn0 table 1001
        splittun refresh >/dev/null
        round both_replied unknown
        round both_replied responding
        check_policy
        echo 'PASS: missing local IPv4 route distinguished from a timeout; selected traffic blocked until restoration'
    elif [[ $dev == awg0 ]]; then
        # Drop only the outer transport before it reaches the peer socket.
        # HTTP itself remains enabled. Neither the tunnel nor its route changes.
        echo "HEALTH: silent $tunnel transport, HTTP faults cleared"
        before=$(packets vpn seen)
        ip netns exec vpn nft 'add rule inet health fault iifname "peer0" ip daddr 10.52.0.2 udp dport 51820 counter drop'
        round both_silent responding transport
        round both_silent responding transport
        round both_silent unconfirmed transport
        check_policy
        [[ $(packets vpn seen) == "$before" ]]
        echo "PASS: $tunnel route intact, outer UDP drops=$(packets vpn fault), decrypted SYNs=0, LAN probe SYNs=0, no exit event"
        ip netns exec vpn nft flush chain inet health fault
        round both_replied unconfirmed
        round both_replied responding
        check_policy
        echo "PASS: $tunnel recovered after two successful rounds without policy changes"
    fi
    ip rule del pref 9980 to 198.51.100.12/31 oif "$dev" lookup "$table"
}

echo 'HEALTH: synthetic veth path'
exercise vpn0 peer0 1001

# Reuse the same two local HTTP addresses over a real kernel tunnel. The
# peer's socket and HTTP server both stay in the isolated vpn namespace.
. /vm-splittun/tunnel
echo "HEALTH: kernel $tunnel path"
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
exercise awg0 awgs 1002
[[ $(cat /sys/class/net/awg0/statistics/tx_packets) -gt 0 ]]
echo "PASS: $tunnel carried the guest checks, direct LAN reachable, defaults unchanged"
