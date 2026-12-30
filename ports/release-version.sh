#!/usr/bin/env bash
# No writes or network access. Only a matching tag push may enter publication.
set -euo pipefail
export LC_ALL=C
deb=${1:?Debian version}
cargo=${2:?Cargo version}
distribution=${3:?Debian distribution}
event=${4:?event}
ref=${5:?full ref}
num='(0|[1-9][0-9]*)'
pattern="^${num}\\.${num}\\.${num}(~rc[1-9][0-9]*)?-[1-9][0-9]*$"
[[ $deb =~ $pattern ]] || { echo 'Expected X.Y.Z-N or X.Y.Z~rcK-N' >&2; exit 1; }
upstream=${deb%-*}
[[ ${upstream/\~/-} == "$cargo" ]] || { echo 'Cargo/Debian version mismatch' >&2; exit 1; }
tag=v$cargo
case $event in
    workflow_dispatch) [[ $ref == refs/heads/main ]] ;;
    push)
        [[ $ref == "refs/tags/$tag" ]] || { echo 'Tag mismatch' >&2; exit 1; }
        [[ $distribution != *UNRELEASED* ]] || { echo 'UNRELEASED: publication blocked' >&2; exit 1; }
        ;;
    *) exit 1 ;;
esac
printf '%s\n' "$tag"
