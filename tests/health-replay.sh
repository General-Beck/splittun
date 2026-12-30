#!/usr/bin/env bash
# No VM, service or live network required.
set -euo pipefail
bin=$(realpath "${1:?path to SplitTun binary}")
t=$(mktemp -d)
trap 'rm -rf -- "$t"' EXIT
export SPLITTUN_SOCKET="$t/missing.sock"

sample() {
    printf '%s\r\n' 'HEALTH: synthetic veth path' 'noise' \
        'HEALTH vpn0: both_replied, failures=3 successes=0 verdict=unconfirmed' \
        'HEALTH awg0: both_silent' 'HEALTH vpn0: both_replied' \
        'HEALTH awg0: both_silent' 'HEALTH vpn0: no_route' \
        'HEALTH awg0: both_silent' 'HEALTH awg0: one_silent'
}

for lang in en ru; do
    sample | "$bin" --lang "$lang" health-replay --json >"$t/$lang.json"
    sample | "$bin" --lang "$lang" health-replay >"$t/$lang.txt"
done
cmp "$t/en.json" "$t/ru.json"
jq -e '
    .mode == "offline_replay" and
    (.interfaces | keys == ["awg0","vpn0"]) and
    (.interfaces.vpn0 |
        .rounds == 3 and .state == "unknown" and .last_observation == "no_route" and
        .last_full_success_round == 2 and .transitions == [
            {"round":2,"from":"unknown","to":"responding"},
            {"round":3,"from":"responding","to":"unknown"}]) and
    (.interfaces.awg0 |
        .rounds == 4 and .state == "unconfirmed" and .last_observation == "one_silent" and
        .last_full_success_round == null and .success_streak == 0 and .failure_streak == 0 and
        .transitions == [{"round":3,"from":"unknown","to":"unconfirmed"}])
' "$t/en.json" >/dev/null
grep -Fq 'Offline HEALTH replay' "$t/en.txt"
grep -Fq 'Round 3: unknown → unconfirmed' "$t/en.txt"
grep -Fq 'Анализ журнала HEALTH' "$t/ru.txt"
grep -Fq 'Раунд 3: неизвестно → доступность не подтверждена' "$t/ru.txt"

# Short bursts must not turn into extra state changes. This tests only the
# assessment thresholds, not switching policy or any live probe.
awk 'BEGIN {
    for (i=0;i<2;i++) print "HEALTH vpn0: both_replied"
    for (i=0;i<1000;i++) {
        print "HEALTH vpn0: both_silent"
        print "HEALTH vpn0: both_silent"
        print "HEALTH vpn0: one_silent"
    }
    for (i=0;i<3;i++) print "HEALTH vpn0: both_silent"
    for (i=0;i<1000;i++) {
        print "HEALTH vpn0: both_replied"
        print "HEALTH vpn0: one_silent"
    }
    for (i=0;i<2;i++) print "HEALTH vpn0: both_replied"
}' | "$bin" health-replay --json | jq -e '
    .interfaces.vpn0 | .rounds == 5007 and .transitions == [
        {"round":2,"from":"unknown","to":"responding"},
        {"round":3005,"from":"responding","to":"unconfirmed"},
        {"round":5007,"from":"unconfirmed","to":"responding"}]
' >/dev/null
echo 'PASS: offline 5007 rounds, 1000 short loss bursts and 1000 partial recoveries, only 3 expected assessments'

reject() {
    if "$bin" --lang "$1" health-replay --json >"$t/out" 2>"$t/err"; then
        echo "Unexpected replay success" >&2
        exit 1
    fi
    [[ ! -s $t/out ]]
    grep -Fq "$2" "$t/err"
    if grep -Fq 'PRIVATE' "$t/err"; then exit 1; fi
}
reject en 'No HEALTH records' </dev/null
printf '%s\n' 'HEALTH: heading' | reject ru 'нет записей HEALTH'
for bad in 'bad/PRIVATE: both_silent' 'PRIVATE0123456789: no_route' 'lo: both_replied' \
    'vpn0: PRIVATE' 'vpn0: both_replied PRIVATE' 'vpn0: no_route, PRIVATE' 'vpn0 no_route'; do
    printf 'HEALTH vpn0: no_route\nHEALTH %s\n' "$bad" | reject en 'Invalid HEALTH record on line 2'
done
printf 'HEALTH vpn0: PRIVATE\n' | reject ru 'Некорректная запись HEALTH'
head -c 1048577 /dev/zero | reject en 'Log exceeds 1 MiB'
printf 'HEALTH dev%s: no_route\n' {1..65} | reject en 'more than 64 interfaces'
[[ ! -e $SPLITTUN_SOCKET ]]
echo 'PASS: offline HEALTH replay, localized text, stable JSON and bounded input'
