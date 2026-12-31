#!/usr/bin/env bash
# Non-deployable compile/link check using unmodified Microsoft NuGet headers.
set -euo pipefail
cd "$(dirname "$0")/../.."
root=$PWD/target/wdk14
inc=$root/c/Include/10.0.26100.0
lib=$root/c/Lib/10.0.26100.0/km/x64
out=$PWD/target/wfp14
mkdir -p "$out"
# The SDK includes three files with Windows-only case aliases.
for pair in driverspecs.h:DriverSpecs.h WTypesbase.h:wtypesbase.h wlantypes.h:WlanTypes.h; do
  path=$(find "$inc" -type f -name "${pair%:*}" -print -quit)
  [[ -f ${path%/*}/${pair#*:} ]] || ln -s "${pair%:*}" "${path%/*}/${pair#*:}"
done
cc=${CLANG_CL:-clang-cl}
ld=${LLD_LINK:-lld-link}
common=(--target=x86_64-pc-windows-msvc /nologo /c /TC /O2 /GS /Zl /W4 /WX \
  /D_AMD64_ /D_KERNEL_MODE /D_WIN64 /D_WIN32_WINNT=0x0A00 /DNTDDI_VERSION=0x0A00000C \
  /DNDIS630=1 /DNDIS_SUPPORT_NDIS6=1 /DWIN32_LEAN_AND_MEAN \
  /clang:-ffreestanding /clang:-mno-red-zone /clang:-fms-compatibility-version=19.40 \
  /clang:-Wno-ignored-attributes /clang:-Wno-pragma-pack /clang:-Wno-nonportable-include-path \
  -imsvc "$inc/km" -imsvc "$inc/shared" -imsvc "$inc/km/crt" -imsvc "$inc/ucrt")
"$cc" "${common[@]}" /kernel \
  /Fo"$out/SplitTunBind.obj" windows/wfp/driver/splittun.c
"$ld" /nologo /brepro /driver /machine:x64 /subsystem:native,10.00 /entry:GsDriverEntry \
  /nodefaultlib /dynamicbase /nxcompat /integritycheck /release /opt:ref /opt:icf \
  /out:"$out/SplitTunBind.sys" "$out/SplitTunBind.obj" /libpath:"$lib" \
  ntoskrnl.lib fwpkclnt.lib bufferoverflowfastfailk.lib
llvm-readobj --file-headers --coff-imports "$out/SplitTunBind.sys"
if [[ -n ${MINGW_LIB:-} ]]; then
  "$cc" "${common[@]}" /Fo"$out/contract.obj" windows/wfp/tests/contract.c
  "$ld" /brepro /entry:main /subsystem:console /nodefaultlib /machine:x64 \
    /out:"$out/contract.exe" "$out/contract.obj" "$lib/bufferoverflowfastfailk.lib" \
    "$MINGW_LIB/libmsvcrt.a" "$MINGW_LIB/libkernel32.a"
fi
