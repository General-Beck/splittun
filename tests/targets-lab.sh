#!/bin/bash
[[ ${SPLITTUN_QEMU_TEST-} == 1 && -f /vm-splittun/isolated && $$ != 1 ]] || exit 99
set -Eeuo pipefail
mkdir -p /sys/fs/cgroup/system.slice/{lab,ssh}.service
busybox chown 65534:65534 "$SPLITTUN_SOCKET"
setpriv --reuid=65534 --regid=65534 --clear-groups splittun web --port 0 >/tmp/web.log 2>&1 &
webpid=$!
for _ in {1..100}; do grep -q '/#key=' /tmp/web.log && break; sleep .1; done
url=$(sed -n 's/^SplitTun Web UI: //p' /tmp/web.log)
base=${url%/#key=*}
[[ "$base" == http://127.0.0.1:* ]]
api(){
    curl -sS --noproxy '*' --max-time 5 -H "Origin: $base" -H "Authorization: Bearer ${url##*#key=}" \
      -H 'Content-Type: application/json' --data "$1" "$base/api/desktop"
}
api '{"op":"target_units","scope":"system"}' | jq -e '.type=="units" and (.data|length)==1 and .data[0].name=="lab.service"'
request='{"op":"target_add","scope":"system","input":"lab.service","expected":"/system.slice/lab.service","interface":"vpn0","revision":0}'
api "${request/lab.service/wrong.service}" | jq -e '.type=="error"'
api "$request" | jq -e '.data.revision==1 and .data.active==null'
api "$request" | jq -e '.type=="error"'
file='{"op":"target_add","scope":"file","input":"/usr/bin/curl","interface":"vpn0","revision":1}'
group=$(api "$file" | jq -er 'select(.data.revision==2 and .data.active==null)|.data.draft.rules[1].value')
[[ $group == /user.slice/user-65534.slice/user@65534.service/splittun.slice/splittun-local_*.slice ]]
mkdir -p "/sys/fs/cgroup$group"
kill "$webpid"
echo 'PASS: authenticated loopback Web, restricted unit list, stale and wrong targets, two draft entries'
fetch_in(){
    bash -c 'echo $$ >"/sys/fs/cgroup$1/cgroup.procs"; exec curl --noproxy "*" -fsS --max-time 4 http://198.51.100.13:8088/' _ "$1"
}
[[ $(fetch_in /system.slice/lab.service) == lan && $(fetch_in "$group") == lan ]]
splittun preview >/dev/null
splittun apply --revision 2 >/dev/null
for ns in lan vpn;do
    ip netns exec "$ns" nft 'add table inet verify; add chain inet verify seen { type filter hook input priority 0; policy accept; }; add rule inet verify seen udp dport 17823 counter'
done
for cg in /system.slice/lab.service "$group" /system.slice/ssh.service; do
    expected=vpn
    if [[ $cg == /system.slice/ssh.service ]];then expected=lan;fi
    [[ $(fetch_in "$cg") == "$expected" ]]
    bash -c 'echo $$ >"/sys/fs/cgroup$1/cgroup.procs"; echo fixture >/dev/udp/198.51.100.13/17823' _ "$cg"
done
ip netns exec vpn nft list chain inet verify seen | grep 'counter packets 2 '
ip netns exec lan nft list chain inet verify seen | grep 'counter packets 1 '
splittun disable >/dev/null
[[ $(fetch_in /system.slice/lab.service) == lan && $(fetch_in "$group") == lan ]]
echo 'PASS: TCP and UDP cgroup egress, unrelated unit on LAN, disable restores original route'
