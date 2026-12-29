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
ip netns exec vpn vpnserver start
admin() {
    ip netns exec vpn timeout 20 vpncmd 127.0.0.1:5555 /SERVER "$@" </dev/null >/tmp/admin.log 2>&1 ||
      { grep -Ei 'error code|invalid|not found|failed' /tmp/admin.log || :; return 1; }
}
for _ in {1..80}; do
    if ip netns exec vpn grep -qi ':15B3 ' /proc/net/tcp /proc/net/tcp6; then break; fi
    sleep .25
done
admin /CMD ServerCertSet /LOADCERT:/tmp/server.crt /LOADKEY:/tmp/server.key
ip netns exec vpn vpnserver stop
config=$(busybox find /var /usr/libexec -name vpn_server.config | busybox head -1)
[[ -n $config ]]
sed -i '/declare SSTP/,/}/s/bool Enabled false/bool Enabled true/;s/bool DisableSSTPServer true/bool DisableSSTPServer false/;s/bool EnableSSTP false/bool EnableSSTP true/' "$config"
grep -i -A3 'declare SSTP' "$config" || :
ip netns exec vpn vpnserver start
for _ in {1..80}; do
    if ip netns exec vpn grep -qi ':15B3 ' /proc/net/tcp /proc/net/tcp6; then break; fi
    sleep .25
done
admin /HUB:DEFAULT /CMD SecureNatEnable
admin /HUB:DEFAULT /CMD UserCreate guesttest /GROUP:none /REALNAME:none /NOTE:none
testpass=$(openssl rand -hex 18)
admin /HUB:DEFAULT /CMD UserPasswordSet guesttest "/PASSWORD:$testpass"
printf 'guesttest * %s *\n' "$testpass" >/etc/ppp/chap-secrets
unset testpass
printf 'noauth\n' >/etc/ppp/options
sstpc --tls-ext --log-level 4 --log-stderr --ca-cert /tmp/server.crt --ipparam lab lab.test \
  name guesttest linkname lab ipparam lab plugin sstp-pppd-plugin.so \
  sstp-sock /var/run/sstpc/sstpc-lab noauth noipdefault nodefaultroute \
  refuse-pap refuse-eap refuse-chap refuse-mschap nobsdcomp nodeflate \
  nodetach logfile /tmp/ppp.log >/tmp/client.log 2>&1 &
pid=$!
for _ in {1..160}; do
    if ip -4 addr show ppp0 2>/dev/null | grep -q 'inet '; then break; fi
    kill -0 "$pid" 2>/dev/null || break
    sleep .25
done
if ! ip -4 addr show ppp0 2>/dev/null | grep -q 'inet '; then
    grep -Eia 'connect|handshake|failed|invalid|unsupported|error|not found|certificate' /tmp/client.log /tmp/ppp.log | busybox tail -16 || :
    busybox find /var/log/softether /usr/libexec/softether -name '*.log' -exec grep -Eai 'sstp|lab.test|handshake|10.52.0.1' {} \; | busybox tail -14 || :
    exit 1
fi
ip route add default dev ppp0 table 1082
printf '%s\n' '{"groups":[{"name":"PPP","interface":"ppp0","fallback":{"backup":"wan0"}}],"rules":[{"name":"App","kind":"app","value":"/app@demo.service","group":"PPP","interface":"ppp0"}]}' >/tmp/ppp.json
splittun import /tmp/ppp.json >/dev/null
splittun apply >/dev/null
splittun route /app@demo.service 198.51.100.13 | grep -F '"kernel_interface": "ppp0"' >/dev/null
in_ppp() { bash -c 'echo $$ >/sys/fs/cgroup/app@demo.service/cgroup.procs; exec curl --noproxy "*" -fsS --max-time 10 http://198.51.100.13:8088/'; }
[[ $(in_ppp) == vpn && $(fetch 198.51.100.13) == lan ]]
kill "$pid"; wait "$pid" || :
splittun refresh >/dev/null
[[ $(in_ppp) == lan ]]
splittun disable >/dev/null
echo 'PASS: SSTP, PPP, SoftEther, selected app, control app and fallback'
