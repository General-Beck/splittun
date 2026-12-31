#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p ../out
swiftc -swift-version 5 -warnings-as-errors -parse-as-library -target arm64-apple-macos15.0 TransparentProvider.swift OfflineChecks.swift -o ../out/provider-check
../out/provider-check
