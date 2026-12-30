# Local x64 build. Requires Rust, rustfmt, Clippy and Visual Studio C++ tools.
$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath $PSScriptRoot
try {
    $target = 'x86_64-pc-windows-msvc'
    cargo fmt --check
    if ($LASTEXITCODE) { throw 'rustfmt' }
    cargo clippy --locked --all-targets --target $target -- -D warnings
    if ($LASTEXITCODE) { throw 'Clippy' }
    cargo test --locked --target $target
    if ($LASTEXITCODE) { throw 'tests' }
    cargo build --locked --release --target $target
    if ($LASTEXITCODE) { throw 'build' }
    Write-Host "Ready: target\$target\release\splittun-win.exe"
} finally { Pop-Location }
