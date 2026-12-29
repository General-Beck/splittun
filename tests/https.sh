#!/usr/bin/env bash
# Localhost only. Real device selection is exercised separately in an isolated VM.
set -euo pipefail
bin=$(realpath "$1")
t=$(mktemp -d)
export SPLITTUN_SOCKET=$t/demo.sock HOME=$t SPLITTUN_LANG=en
daemon= server=
stop() {
    if [[ -n $server ]]; then kill "$server" 2>/dev/null || :; wait "$server" || :; server=; fi
}
cleanup() {
    stop
    if [[ -n $daemon ]]; then kill "$daemon" 2>/dev/null || :; wait "$daemon" || :; fi
    rm -rf -- "$t"
}
trap cleanup EXIT
"$bin" demo --state "$t/state" >"$t/service.log" 2>&1 &
daemon=$!
for _ in {1..100}; do [[ ! -S $SPLITTUN_SOCKET ]] || break; sleep .1; done
"$bin" web --list-interfaces | grep '127.0.0.1' >/dev/null
reject() {
    local rc=0
    timeout 8 "$bin" web --port 0 "$@" </dev/null >"$t/reject" 2>&1 || rc=$?
    [[ $rc == 1 || $rc == 2 ]]
}
reject --interface lo,not-a-real-device --key-file "$t/new"
[[ ! -e $t/new ]]
reject --interface 0.0.0.0
reject --key-file "$t/new"
reject --interface lo --tls-cert "$t/no"
reject --interface lo
start() {
    "$bin" web --port 0 --key-file "$t/access" "$@" <&0 >"$t/server.log" 2>"$t/err" &
    server=$!
    for _ in {1..100}; do grep -q '^SplitTun HTTPS' "$t/server.log" && break; sleep .1; done
    url=$(sed -n 's/^SplitTun HTTPS \[lo\]: \(https:\/\/127\.0\.0\.1:[0-9]*\)\/$/\1/p' "$t/server.log")
    if [[ -z $url ]]; then head -10 "$t/err"; exit 1; fi
}
start --interface lo
[[ $(stat -c %a "$t/access") == 600 ]]
grep -Eq '^[0-9a-f]{64}$' "$t/access"
if grep -Ff "$t/access" "$t/server.log" >/dev/null; then exit 1; fi
host=${url#https://}
openssl s_client -connect "$host" </dev/null 2>/dev/null |openssl x509 -out "$t/server.pem"
fp=$(openssl x509 -in "$t/server.pem" -fingerprint -sha256 -noout |cut -d= -f2)
grep -Fq "TLS SHA-256: $fp" "$t/server.log"
printf 'Authorization: Bearer %s\n' "$(cat "$t/access")" >"$t/auth"
request() {
    curl --noproxy '*' --max-time 5 --cacert "$t/server.pem" -sS -o "$t/response" -w '%{http_code}' "$url/api" -H 'Content-Type: application/json' -d '{"op":"status"}' "$@"
}
[[ $(request -H "Origin: $url") == 403 ]]
[[ $(request -H "Origin: $url" -H 'Authorization: Bearer invalid') == 403 ]]
[[ $(request -H 'Origin: https://example.invalid' -H "@$t/auth") == 403 ]]
[[ $(request -H "Origin: $url" -H 'Host: example.invalid' -H "@$t/auth") == 403 ]]
[[ $(request -H "Origin: $url" -H "@$t/auth") == 200 ]]
jq -e '.data.mode=="demo"' "$t/response" >/dev/null
if curl --noproxy '*' -fs --max-time 4 "http://$host/" >/dev/null; then exit 1; fi
stop
chmod 644 "$t/access"
reject -i lo --key-file "$t/access"
chmod 600 "$t/access"
ln -s "$t/access" "$t/link"
reject -i lo --key-file "$t/link"
openssl req -x509 -nodes -newkey ec -pkeyopt ec_paramgen_curve:P-256 -days 1 -subj '/CN=localhost' -addext 'subjectAltName=IP:127.0.0.1' -keyout "$t/private.pem" -out "$t/server.pem" 2>/dev/null
start --choose --tls-cert "$t/server.pem" --tls-key "$t/private.pem" <<<"1"
[[ $(request -H "Origin: $url" -H "@$t/auth") == 200 ]]
echo 'PASS: HTTPS, interactive picker, key reuse, PEM, TLS-only, access checks and fail-closed selection'
