#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
dir=target/wfp14
mkdir -p "$dir"
gcc -std=c11 -O2 -Wall -Wextra -Werror windows/wfp/tests/contract.c -o "$dir/check"
"$dir/check"
gcc -std=c11 -O1 -g -Wall -Wextra -Werror -fsanitize=address,undefined \
    -fno-omit-frame-pointer windows/wfp/tests/contract.c -o "$dir/check-sanitized"
UBSAN_OPTIONS=halt_on_error=1 "$dir/check-sanitized"
pe=$(llvm-readobj --file-headers --coff-imports --coff-load-config "$dir/SplitTunBind.sys")
for flag in IMAGE_FILE_MACHINE_AMD64 IMAGE_SUBSYSTEM_NATIVE IMAGE_DLL_CHARACTERISTICS_DYNAMIC_BASE \
    IMAGE_DLL_CHARACTERISTICS_NX_COMPAT IMAGE_DLL_CHARACTERISTICS_FORCE_INTEGRITY; do
    grep -Fq "$flag" <<<"$pe"
done
grep -Eq 'SecurityCookie: 0x[1-9A-Fa-f]' <<<"$pe"
[[ $(awk '$1=="Name:"{print tolower($2)}' <<<"$pe" | sort | paste -sd, -) == fwpkclnt.sys,ntoskrnl.exe ]]
symbols=$(awk '$1=="Symbol:"{print $2}' <<<"$pe" | LC_ALL=C sort)
expected=$(printf '%s\n' IoCreateDevice IoDeleteDevice KeDelayExecutionThread \
  FwpsAcquireClassifyHandle0 FwpsAcquireWritableLayerDataPointer0 FwpsApplyModifiedLayerData0 \
  FwpsCalloutRegister1 FwpsCalloutUnregisterById0 FwpsReleaseClassifyHandle0 | LC_ALL=C sort)
[[ $symbols == "$expected" ]]
echo 'PASS: x64 native PE; GS cookie, NX, ASLR, integrity flag, 2 import libraries and 9 symbols'
sha256sum "$dir/SplitTunBind.sys"
