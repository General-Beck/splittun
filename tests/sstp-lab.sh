#!/usr/bin/env bash
# Optional, isolated guest. One locally generated test identity, no real VPN accounts.
[[ ${SPLITTUN_QEMU_TEST-} == 1 && -f /vm-splittun/isolated && $$ != 1 ]] || exit 99
set -Eeuo pipefail
for mod in ppp_generic ppp_async ppp_mppe; do modprobe "$mod"; done
mkdir -p /dev/pts /etc/ppp /var/run/sstpc /run/softether /var/lib/softether /var/log/softether /var/lock
mount -t devpts devpts /dev/pts
printf 'root:x:0:0:root:/root:/bin/sh\nnobody:x:65534:65534:nobody:/tmp:/bin/sh\n' >/etc/passwd
printf 'root:x:0:\nnogroup:x:65534:\n' >/etc/group
printf '127.0.0.1 localhost\n10.52.0.2 lab.test\n' >>/etc/hosts
umask 077
cd /tmp
export OPENSSL_CONF=/dev/null LC_ALL=C.UTF-8 LANG=C.UTF-8 HOME=/root
export OPENSSL_MODULES=/usr/libexec/sstp-ossl
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=lab.test \
    -addext subjectAltName=DNS:lab.test,IP:10.52.0.2 -keyout server.key -out server.crt 2>/dev/null
admin() {
    ip netns exec vpn timeout 20 vpncmd 127.0.0.1:5555 /SERVER "$@" </dev/null >/tmp/admin.log 2>&1 ||
      { echo 'FAIL: SoftEther administration command failed'; return 1; }
}
start_server() {
    ip netns exec vpn vpnserver start >/tmp/vpn-start.log 2>&1
    for _ in {1..80}; do
        if ip netns exec vpn grep -qi ':15B3 ' /proc/net/tcp /proc/net/tcp6; then return 0; fi
        sleep .25
    done
    echo 'FAIL: SoftEther management listener unavailable'
    return 1
}
start_server
admin /CMD ServerCertSet /LOADCERT:/tmp/server.crt /LOADKEY:/tmp/server.key
if [[ -f /vm-splittun/softether-stable ]]; then
    admin /CMD SstpEnable yes
    admin /CMD SstpGet
    grep -Fi 'SSTP VPN Clone Server Enabled' /tmp/admin.log
else
    # Retain the distro server for controlled comparison with Stable.
    ip netns exec vpn vpnserver stop >/tmp/vpn-stop.log 2>&1
    config=$(busybox find /var /usr/libexec -name vpn_server.config | busybox head -1)
    [[ -n $config ]]
    sed -i '/declare SSTP/,/}/s/bool Enabled false/bool Enabled true/;s/bool DisableSSTPServer true/bool DisableSSTPServer false/;s/bool EnableSSTP false/bool EnableSSTP true/' "$config"
    start_server
fi
admin /CMD ServerInfoGet
grep -i '^Version ' /tmp/admin.log | busybox head -1 || :
# Independent TLS check with the generated lab CA and the expected server name.
timeout 8 openssl s_client -brief -connect lab.test:443 -servername lab.test \
    -verify_hostname lab.test -CAfile /tmp/server.crt -verify_return_error \
    </dev/null >/tmp/tls-check.log 2>&1
grep -F 'Verification: OK' /tmp/tls-check.log >/dev/null
echo 'PASS: TLS certificate and hostname lab.test verified'
admin /HUB:DEFAULT /CMD SecureNatEnable
admin /HUB:DEFAULT /CMD UserCreate guesttest /GROUP:none /REALNAME:none /NOTE:none
testpass=$(openssl rand -hex 18)
admin /HUB:DEFAULT /CMD UserPasswordSet guesttest "/PASSWORD:$testpass"
printf 'guesttest * %s *\n' "$testpass" >/etc/ppp/chap-secrets
unset testpass
printf 'noauth\n' >/etc/ppp/options
# Let pppd own the PTY and pass the matching link ID to the SSTP plugin.
# Never forward raw PPP/SSTP debug logs (which may include sensitive fields).
has_ip() { ip -4 addr show ppp0 2>/dev/null | grep -q 'inet '; }
connect_ppp() {
    pppd pty 'sstpc --nolaunchpppd --tls-ext --log-level 4 --log-stderr --ca-cert /tmp/server.crt --ipparam lab lab.test 2>/tmp/sstpc.log' \
      name guesttest linkname lab ipparam lab plugin sstp-pppd-plugin.so \
      sstp-sock /var/run/sstpc/sstpc-lab noauth noipdefault nodefaultroute \
      refuse-pap refuse-eap refuse-chap refuse-mschap nobsdcomp nodeflate \
      nodetach logfile /tmp/ppp.log >/tmp/client.log 2>&1 &
    pid=$!
    for _ in {1..160}; do
        if has_ip; then break; fi
        kill -0 "$pid" 2>/dev/null || break
        sleep .25
    done
    if ! has_ip; then
        if grep -aq 'HTTP handshake with server failed' /tmp/sstpc.log; then
            echo 'FAIL: TLS preflight passed, SSTP HTTP handshake failed before PPP'
        elif grep -aq 'CONNECT ACK' /tmp/sstpc.log; then
            echo 'FAIL: SSTP CONNECT ACK received but PPP has no IPv4 address'
        else
            echo 'FAIL: SSTP or PPP startup failed before address assignment'
        fi
        return 1
    fi
    grep -aq 'CONNECT ACK' /tmp/sstpc.log
    ip route add default dev ppp0 table 1082
    echo 'PASS: SSTP CONNECT ACK, ppp0 IPv4 and isolated routing table'
}
disconnect_ppp() {
    kill -TERM "$pid"
    wait "$pid" || :
    for _ in {1..40}; do
        if ! has_ip; then return 0; fi
        sleep .25
    done
    echo 'FAIL: PPP address not released'
    return 1
}
await_link() {
    for _ in {1..28}; do
        if splittun connections | grep -F "PPP → $1" >/dev/null; then return 0; fi
        sleep .5
    done
    echo "FAIL: timed out waiting for $1"
    return 1
}
in_ppp() { bash -c 'echo $$ >/sys/fs/cgroup/app@demo.service/cgroup.procs; exec curl --noproxy "*" -fsS --max-time 10 http://198.51.100.13:8088/'; }
check_path() {
    splittun route /app@demo.service 198.51.100.13 | grep -F "\"kernel_interface\": \"$1\"" >/dev/null
    [[ $(in_ppp) == "$2" && $(fetch 198.51.100.13) == lan ]]
    [[ $(ip -4 route show table main default) == "$original" ]]
    echo "PASS: selected app via $1 ($2), control via LAN, system default unchanged"
}
original=$(ip -4 route show table main default)
connect_ppp
printf '%s\n' '{"groups":[{"name":"PPP","interface":"ppp0","fallback":{"backup":"wan0"}}],"rules":[{"name":"App","kind":"app","value":"/app@demo.service","group":"PPP","interface":"ppp0"}]}' >/tmp/ppp.json
splittun import /tmp/ppp.json >/dev/null
splittun apply >/dev/null
check_path ppp0 vpn
disconnect_ppp
await_link "backup: wan0"
check_path wan0 lan
connect_ppp
await_link "primary: ppp0"
check_path ppp0 vpn
if splittun events --help >/dev/null 2>&1; then
    changes=$(splittun events --group PPP --json)
    [[ $(grep -c '"sequence":' <<<"$changes") == 2 ]]
    [[ $changes == *'"reason": "primary_restored"'* ]]
    echo 'PASS: two exit events including primary_restored'
fi
splittun disable >/dev/null
disconnect_ppp
echo 'PASS: SSTP, PPP, SoftEther, automatic fallback and automatic return'
