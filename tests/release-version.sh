#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
check() { bash ports/release-version.sh "$@"; }
reject() { if check "$@" >/dev/null 2>&1; then echo "Unexpected acceptance: $*" >&2; exit 1; fi; }
rc=0.13.0~rc1-1
v=0.13.0-rc1
main=refs/heads/main
tag=refs/tags/v$v
[[ $(check "$rc" "$v" UNRELEASED workflow_dispatch "$main") == v$v ]]
[[ $(check "$rc" "$v" 'noble resolute' push "$tag") == v$v ]]
[[ $(check 0.12.0-1 0.12.0 'noble resolute' push refs/tags/v0.12.0) == v0.12.0 ]]
reject "$rc" "$v" UNRELEASED push "$tag"
reject "$rc" "$v" noble push refs/tags/v0.13.0
reject "$rc" "$v" noble push refs/tags/v0.13.0-rc2
reject "$rc" 0.13.0 noble workflow_dispatch "$main"
reject "$rc" "$v" noble workflow_dispatch "$tag"
reject "$rc" "$v" noble push "$main"
reject "$rc" "$v" noble pull_request "$main"
for bad in 0.13.0~dev-2 0.13.0~rc0-1 0.13.0~rc01-1 0.13.0~rc1-0 0.13.0-rc1-1 0.13.0~rc1-1extra; do
    reject "$bad" "$v" noble workflow_dispatch "$main"
done
echo 'PASS: release versions, event, ref and UNRELEASED guard'
