#!/usr/bin/env bash
# Download official public SDK / WDK archives; no setup programs are run.
set -euo pipefail
cd "$(dirname "$0")/../.."
mkdir -p target/wdk14
cd target/wdk14
v=10.0.26100.6584
get(){
    local pkg=$1 hash=$2
    if [[ ! -f $pkg.nupkg ]];then
        curl --proto '=https' --proto-redir '=https' -fsSL --retry 2 \
          "https://api.nuget.org/v3-flatcontainer/$pkg/$v/$pkg.$v.nupkg" -o "$pkg.nupkg"
    fi
    printf '%s  %s.nupkg\n' "$hash" "$pkg" | sha256sum -c -
}
get microsoft.windows.wdk.x64 c393d03dfb640b5c92f546b32f6770ef68cd3aaf691956e7d66d8e2c28a1b55e
get microsoft.windows.sdk.cpp 5d31b38205bdd9ac761b4cb39fbbc6b7209b01c11194324afc674d7d119483a0
unzip -oq microsoft.windows.wdk.x64.nupkg 'c/Include/*' 'c/Lib/*/km/x64/*'
unzip -oq microsoft.windows.sdk.cpp.nupkg 'c/Include/*/shared/*' 'c/Include/*/ucrt/*'
