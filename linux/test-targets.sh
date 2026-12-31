#!/bin/bash
# No live systemctl/splittun commands: all data and unit directories are fixtures.
set -euo pipefail
cd "$(dirname "$0")"
lab=$(mktemp -d)
export lab
trap 'rm -rf -- "$lab"' EXIT
mkdir -p "$lab"/system.slice/{demo,ssh}.service "$lab/user.slice/test.service"
touch "$lab/cgroup.controllers" "$lab/Client A"
chmod 700 "$lab/Client A"
systemctl(){
    case "$*" in
        *is-active*) [[ ${!#} != inactive.service ]];;
        *show*) case ${!#} in
             alias.service) echo /system.slice/ssh.service;;
             test.service) [[ $1 == --user ]] && echo /user.slice/test.service;;
             *) echo "/system.slice/${!#}";;
             esac;;
        *) return 71;;
    esac
}
splittun(){
    case $1 in
        status) jq -n --slurpfile r "$lab/rules" '{revision:12,interfaces:[{name:"test0",up:true},{name:"down",up:false}],draft:{rules:$r,groups:[],gateways:{test0:"192.0.2.1"}}}';;
        prepare) [[ $2 =~ ^local_[0-9a-f]{24}$ ]] && echo "/user.slice/splittun-$2.slice";;
        import)
            [[ "$*" == 'import /dev/stdin --revision 12' && -z ${stale:-} ]] || return 70
            jq -ce 'select(.gateways.test0=="192.0.2.1" and .rules[0].name=="keep")|.rules[]' > "$lab/next"
            mv "$lab/next" "$lab/rules"
            echo '{"revision":13}';;
        *) touch "$lab/forbidden"; return 72;;
    esac
}
export -f systemctl splittun
printf '%s\n' '{"name":"keep","kind":"network","value":"192.0.2.0/24"}' > "$lab/rules"
run(){ bash <(sed "s|/sys/fs/cgroup|$lab|g" splittun-targets) "$@"; }
reject(){ if run "$@" >/dev/null 2>&1;then echo "Unexpected acceptance $*"; exit 1;fi; }
run app test0 "$lab/Client A"
run service test0 demo.service
run service test0 test.service --user
reject service test0 demo.service
reject service test0 alias.service
reject service test0 ssh.service
reject service test0 inactive.service
reject service test0 missing.service
reject service test0 ../demo.service
reject app down /bin/true
reject app test0 relative
reject app test0 "$lab/Client A"
stale=yes reject app test0 /bin/true
[[ ! -e $lab/forbidden ]]
jq -es 'length==4 and .[1].kind=="app" and .[1].enabled and .[2].value=="/system.slice/demo.service" and .[3].value=="/user.slice/test.service" and .[3].interface=="test0"' "$lab/rules"
echo 'TARGET_DRAFT_TESTS_OK'
