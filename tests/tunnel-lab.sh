#!/usr/bin/env bash
# Source only from the disposable network guest. No external peers or disks.
[[ ${SPLITTUN_QEMU_TEST-} == 1 && -f /vm-splittun/isolated && $$ != 1 ]] || exit 99
set -Eeuo pipefail
modprobe tun
modprobe ppp_generic
modprobe xfrm_interface
link-fixture &
fixture=$!
for _ in {1..50}; do [[ -e /sys/class/net/ppp0 ]] && break; sleep .1; done
ip link add ipsec0 type xfrm dev wan0 if_id 42
for spec in oc0:74 xray0:75 ppp0:76 ipsec0:77; do
    dev=${spec%:*} n=${spec#*:}
    ip link set "$dev" up
    ip address add "10.$n.0.1/32" dev "$dev"
    ip route add 192.0.2.0/24 dev "$dev" table "10$n"
    printf '{"rules":[{"kind":"network","name":"Private","interface":"%s","value":"192.0.2.0/24"}]}\n' "$dev" >/tmp/lab.json
    splittun import /tmp/lab.json >/dev/null
    splittun preview | grep -F "192.0.2.0/24 dev $dev" >/dev/null
    splittun apply >/dev/null
    ip -4 route show table all proto 242 | grep -F "192.0.2.0/24 dev $dev" >/dev/null
    splittun disable >/dev/null
    echo "PASS: Linux device and route only: $dev"
done
kill "$fixture"; wait "$fixture" || :
ip link del ipsec0

# Use the real OpenVPN client and peer in different namespaces. All keys
# and certificates are generated inside the VM and vanish at shutdown.
setup_peer ov ovw0 53
umask 077
cd /tmp
export OPENSSL_CONF=/dev/null
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 1 \
    -subj /CN=TestCA -addext basicConstraints=critical,CA:TRUE \
    -keyout ca.key -out ca.crt 2>/dev/null
for role in server client; do
    openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj "/CN=$role" \
        -keyout "$role.key" -out "$role.csr" 2>/dev/null
    openssl x509 -req -in "$role.csr" -CA ca.crt -CAkey ca.key -CAcreateserial -days 1 -out "$role.crt"
done
args=(--dev tun0 --disable-dco --proto udp4 --port 1194 --ca ca.crt --route-noexec --verb 3)
ip netns exec ov openvpn "${args[@]}" --local 10.53.0.2 --remote 10.53.0.1 --ifconfig 10.66.0.2 10.66.0.1 \
    --tls-server --dh none --cert server.crt --key server.key --verify-x509-name client name >server.log 2>&1 &
peer=$!
openvpn "${args[@]}" --local 10.53.0.1 --remote 10.53.0.2 --ifconfig 10.66.0.1 10.66.0.2 \
    --tls-client --cert client.crt --key client.key --verify-x509-name server name >client.log 2>&1 &
client_pid=$!
for _ in {1..120}; do
    if grep -q 'Initialization Sequence Completed' client.log && grep -q 'Initialization Sequence Completed' server.log; then break; fi
    if ! kill -0 "$peer" "$client_pid" 2>/dev/null; then break; fi
    sleep .2
done
if ! grep -q 'Initialization Sequence Completed' client.log; then cat client.log server.log; exit 1; fi
ip route add 0.0.0.0/1 dev tun0 table 1066
ip route add 128.0.0.0/1 dev tun0 table 1066
printf '%s\n' '{"groups":[{"name":"Test","interface":"tun0","fallback":{"backup":"vpn0"}}],"rules":[{"name":"App","kind":"app","value":"/app@demo.service","group":"Test","interface":"tun0"}]}' >/tmp/lab.json
splittun import /tmp/lab.json >/dev/null
splittun apply >/dev/null
lab_fetch() { bash -c 'echo $$ >/sys/fs/cgroup/app@demo.service/cgroup.procs; exec curl --noproxy "*" -fsS --max-time 5 http://198.51.100.13:8088/'; }
[[ $(lab_fetch) == ov && $(fetch 198.51.100.13) == lan ]]
splittun route /app@demo.service 198.51.100.13 | grep -F '"kernel_interface": "tun0"' >/dev/null
kill "$client_pid"; wait "$client_pid" || :
splittun refresh >/dev/null
[[ $(lab_fetch) == vpn ]]
kill "$peer"; wait "$peer" || :
splittun disable >/dev/null
echo 'PASS: real OpenVPN client and server, two /1 routes, selected cgroup, unrelated LAN and backup on disconnect'

if [[ -x /usr/local/bin/xray ]]; then
    cat >/tmp/xray.json <<'XRAY'
{"inbounds":[{"protocol":"tun","settings":{"name":"xray0","gateway":["10.83.0.1/24"],"mtu":1500}}],
"outbounds":[{"protocol":"freedom","settings":{"redirect":"10.53.0.2:8088"}}]}
XRAY
    xray run -c /tmp/xray.json >/tmp/xray.log 2>&1 &
    xpid=$!
    for _ in {1..100}; do
        ip -4 addr show xray0 2>/dev/null | grep '10.83.0.1' >/dev/null && break
        sleep .2
    done
    if ! ip -4 addr show xray0; then cat /tmp/xray.log; exit 1; fi
    ip route add default dev xray0 table 1083
    splittun group-save Test xray0 --backup vpn0 >/dev/null
    splittun apply >/dev/null
    if [[ $(lab_fetch) != ov ]]; then cat /tmp/xray.log; exit 1; fi
    [[ $(fetch 198.51.100.13) == lan ]]
    kill "$xpid"; wait "$xpid" || :
    splittun refresh >/dev/null
    [[ $(lab_fetch) == vpn ]]
    splittun disable >/dev/null
    echo 'PASS: Xray TUN inbound, local freedom outbound, app isolation and disconnect'
fi

if [[ -x /usr/sbin/ocserv ]]; then
    printf 'root:x:0:0:root:/root:/bin/sh\nocserv:x:65534:65534:ocserv:/tmp:/bin/sh\n' >/etc/passwd
    printf 'root:x:0:\nocserv:x:65534:\n' >/etc/group
    printf '10.53.0.2 server\n' >>/etc/hosts
    mkdir -p /var/run /var/lib/ocserv /run
    cat >/tmp/oc.conf <<'CONF'
auth = "certificate"
tcp-port = 4443
run-as-user = ocserv
run-as-group = ocserv
socket-file = /run/ocserv-socket
server-cert = /tmp/server.crt
server-key = /tmp/server.key
ca-cert = /tmp/ca.crt
cert-user-oid = 2.5.4.3
device = vpns
ipv4-network = 10.91.0.0
ipv4-netmask = 255.255.255.0
route = 198.51.100.0/24
use-occtl = false
isolate-workers = false
max-clients = 4
CONF
    cat >/tmp/oc-up <<'SCRIPT'
#!/bin/sh
if [ "$reason" = connect ]; then
    /usr/bin/ip link set "$TUNDEV" up
    /usr/bin/ip addr add "$INTERNAL_IP4_ADDRESS/32" dev "$TUNDEV"
    /usr/bin/ip route add 198.51.100.0/24 dev "$TUNDEV" table 1091
fi
SCRIPT
    chmod +x /tmp/oc-up
    ip netns exec ov ocserv -f -c /tmp/oc.conf >ocserv.log 2>&1 &
    opid=$!
    for _ in {1..60}; do
        ip netns exec ov grep -qi ':115B ' /proc/net/tcp /proc/net/tcp6 && break
        sleep .1
    done
    openconnect --non-inter --no-proxy --no-dtls -i oc0 --script /tmp/oc-up --cafile /tmp/ca.crt \
        -c /tmp/client.crt -k /tmp/client.key https://server:4443 >oc-client.log 2>&1 &
    cpid=$!
    for _ in {1..100}; do
        ip -4 route show table 1091 2>/dev/null | grep -q oc0 && break
        kill -0 "$cpid" 2>/dev/null || break
        sleep .2
    done
    if ! ip -4 route show table 1091 2>/dev/null | grep -q oc0; then
        grep -Ei 'error|failed|invalid|cannot|unavailable|not found|refused|warning|not supported' ocserv.log oc-client.log || :
        exit 1
    fi
    splittun group-save Test oc0 --on-loss block >/dev/null
    splittun apply >/dev/null
    [[ $(lab_fetch) == ov && $(fetch 198.51.100.13) == lan ]]
    kill "$cpid" "$opid"; wait "$cpid" || :; wait "$opid" || :
    splittun disable >/dev/null
    echo 'PASS: real OpenConnect and ocserv with certificates and a private route'
fi

# Route-based IPsec using fresh, guest-only SAs. This exercises the kernel data
# plane, not IKE negotiation or a particular strongSwan configuration.
modprobe esp4
modprobe xfrm_user
modprobe nft_xfrm
ip link add xfrm0 type xfrm dev ovw0 if_id 42
ip -n ov link add xfrm0 type xfrm dev peer0 if_id 42
ip link set xfrm0 up
ip -n ov link set xfrm0 up
ip addr add 10.88.0.1/32 dev xfrm0
ip -n ov addr add 10.88.0.2/32 dev xfrm0
ip route add 198.51.100.13/32 dev xfrm0 src 10.88.0.1 table 1088
ip -n ov route add 10.88.0.1/32 dev xfrm0
ip -n ov route add 10.51.0.1/32 dev xfrm0
for dir in 1 2; do
    src=10.53.0.$dir dst=10.53.0.$((3-dir))
    material=0x$(openssl rand -hex 20)
    for ns in host ov; do
        cmd=(ip)
        if [[ $ns == ov ]]; then cmd+=(-n ov); fi
        direction=in
        if [[ $ns == host && $dir == 1 || $ns == ov && $dir == 2 ]]; then direction=out; fi
        "${cmd[@]}" xfrm state add src "$src" dst "$dst" proto esp spi "$((100+dir))" reqid "$dir" mode tunnel aead 'rfc4106(gcm(aes))' "$material" 128 if_id 42 output-mark 0 mask 0xffff0000
        "${cmd[@]}" xfrm policy add dir "$direction" src 0.0.0.0/0 dst 0.0.0.0/0 if_id 42 tmpl src "$src" dst "$dst" proto esp reqid "$dir" mode tunnel
    done
    unset material
done
splittun group-save Test xfrm0 --on-loss block >/dev/null
splittun apply >/dev/null
trace=$(splittun route /app@demo.service 198.51.100.13)
[[ $trace == *'"kernel_interface": "xfrm0"'* ]]
nft list chain inet splittun_managed guard | grep -F 'ipsec out reqid 1' >/dev/null
[[ $(lab_fetch) == ov && $(fetch 198.51.100.13) == lan ]]
splittun disable >/dev/null
echo 'PASS: Linux IPsec ESP through XFRM interfaces with isolated SAs, selected app and unrelated LAN'
