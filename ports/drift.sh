# Sourced only in our disposable VM. No physical NIC, disk, or host mount.
[[ ${SPLITTUN_QEMU_TEST:-} == 1 && -f /vm-splittun/isolated && $$ != 1 ]] || exit 99
active_pref() {
    if [[ -n $(ip -4 rule show pref 8000) ]]; then echo 8000; else echo 8064; fi
}
foreign_is_intact() {
    ip -4 rule show pref 9999 | grep -q main
    ip -6 rule show pref 9998 | grep -q main
    nft list table inet foreign_test >/dev/null
}
no_pending() {
    local state
    state=$(splittun status)
    [[ $state == *'"active": null'* && $state == *'"cleanup_pending": false'* ]]
    [[ -z $(ip -4 route show table all proto 242) && -z $(ip -6 route show table all proto 242) ]]
    for slot in 8000 8064; do
        [[ -z $(ip -4 rule show pref "$slot") && -z $(ip -6 rule show pref "$slot") ]]
    done
    if nft list table inet splittun_managed >/dev/null 2>&1; then return 1; fi
    foreign_is_intact
}
ip -6 rule add pref 9998 lookup main
for family in -4 -6; do
    pref=$(active_pref)
    before=$(ip "$family" rule show pref "$pref")
    [[ $before == *fwmark* ]]
    ip "$family" rule del pref "$pref"
    splittun refresh >/dev/null
    repaired=$(active_pref)
    [[ $(ip "$family" rule show pref "$repaired") == *fwmark* ]]
    [[ $(fetch 198.51.100.10) == vpn && $(fetch '[2001:db8:ffff::10]') == vpn ]]
    [[ $(fetch 198.51.100.11) == lan ]]
    foreign_is_intact
    echo "PASS P1.1: selector $family restored by refresh, dual-stack HTTP and foreign policy verified"
done

# Inject a failure of only the nft delete operation. Status reads remain functional.
busybox mv /usr/sbin/nft /usr/sbin/nft.real
printf '%s\n' '#!/bin/sh' 'if [ "$1" = delete ]; then exit 71; fi' 'exec /usr/sbin/nft.real "$@"' >/usr/sbin/nft
chmod 755 /usr/sbin/nft
if splittun disable >/dev/null 2>&1; then echo 'FAIL: nft delete unexpectedly succeeded'; exit 1; fi
state=$(splittun status)
[[ $state == *'"cleanup_pending": true'* ]]
if splittun check-disabled >/dev/null 2>&1; then echo 'FAIL: live removal check'; exit 1; fi
if splittun check-disabled --state /vm-splittun/state.json >/dev/null 2>&1; then echo 'FAIL: offline removal check'; exit 1; fi
nft list table inet splittun_managed >/dev/null
if splittun apply >/dev/null 2>&1; then echo 'FAIL: applied while cleanup pending'; exit 1; fi
busybox mv -f /usr/sbin/nft.real /usr/sbin/nft
splittun refresh >/dev/null
no_pending
splittun check-disabled
splittun check-disabled --state /vm-splittun/state.json
echo 'PASS P1.3: nft delete failure visible, pending apply blocked, refresh completed cleanup'
splittun apply >/dev/null
[[ $(active_pref) == 8000 ]]
ip -4 rule del pref 8000
splittun refresh >/dev/null
[[ $(active_pref) == 8064 ]]
# Put a matching stale selector into bank 0. Fail only the deletion in bank 1.
ip -4 rule add priority 8000 fwmark 0x5a000000/0xffff0000 lookup 42100 protocol 242
busybox mv /usr/bin/ip /usr/bin/ip.real
printf '%s\n' '#!/bin/sh' 'case "$*" in *"rule del priority 8064 "*) exit 72 ;; esac' 'exec /usr/bin/ip.real "$@"' >/usr/bin/ip
chmod 755 /usr/bin/ip
if splittun disable >/dev/null 2>&1; then echo 'FAIL: second bank unexpectedly clean'; exit 1; fi
state=$(splittun status)
[[ $state == *'"cleanup_pending": true'* ]]
[[ -z $(ip -4 rule show pref 8000) && -n $(ip -4 rule show pref 8064) ]]
kill "$daemon_pid"
wait "$daemon_pid" || :
rm -f "$SPLITTUN_SOCKET"
busybox mv -f /usr/bin/ip.real /usr/bin/ip
start_daemon
no_pending
echo 'PASS P1.3: partial bank cleanup recovered across daemon restart, no reactivation'
splittun apply >/dev/null
[[ $(fetch 198.51.100.10) == vpn && $(fetch '[2001:db8:ffff::10]') == vpn ]]
ip -6 rule del pref 9998

# Both local addresses share a prefix with the real peer.
ip address add 10.52.0.3/24 dev vpn0
splittun gateway vpn0 10.52.0.2 >/dev/null
for local_ip in 10.52.0.1 10.52.0.3; do
    if splittun gateway vpn0 "$local_ip" >/dev/null 2>&1; then
        echo "FAIL P2.1: local address $local_ip accepted as gateway"
        exit 1
    fi
    [[ $(splittun config) == *'"vpn0": "10.52.0.2"'* ]]
done
splittun gateway vpn0 none >/dev/null
ip address del 10.52.0.3/24 dev vpn0
echo 'PASS P2.1: real gateway accepted, both local addresses rejected without changing the draft'
