# Use an x64 Developer PowerShell with matching Win11 WDK and SDK.
# Compile and link only. No signing, installation, service start or filter change.
param([string]$Version = '10.0.26100.0')
$ErrorActionPreference = 'Stop'
if ($Version -notmatch '^10\.0\.[0-9]+\.0$') { throw 'Bad SDK version' }
$kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10'
$inc = Join-Path $kits "Include\$Version"
$lib = Join-Path $kits "Lib\$Version\km\x64"
foreach ($file in @("$inc\km\fwpsk.h","$inc\shared\fwpstypes.h","$lib\fwpkclnt.lib")) {
    if (-not (Test-Path -LiteralPath $file)) { throw "Missing Windows Kit: $file" }
}
if ($env:VSCMD_ARG_TGT_ARCH -ne 'x64') { throw 'Use x64 Developer PowerShell' }
$out = Join-Path $PSScriptRoot '..\..\target\wfp-native'
New-Item -ItemType Directory -Force -Path $out | Out-Null
Push-Location $PSScriptRoot
try {
    $flags = @('/nologo','/TC','/c','/W4','/WX','/GS','/Zl','/kernel','/O2','/X',
        '/D_AMD64_','/D_WIN64','/D_KERNEL_MODE','/D_WIN32_WINNT=0x0A00','/DNTDDI_VERSION=0x0A00000C',
        '/DNDIS630=1','/DNDIS_SUPPORT_NDIS6=1','/external:W0',
        "/external:I$inc\km","/external:I$inc\shared","/external:I$inc\km\crt","/external:I$inc\ucrt")
    & cl.exe @flags "/Fo$out\SplitTunBind.obj" 'driver\splittun.c'
    if ($LASTEXITCODE) { throw 'WDK compile failed' }
    & link.exe /nologo /driver /machine:x64 /subsystem:native,10.00 /entry:GsDriverEntry /nodefaultlib /dynamicbase /nxcompat /integritycheck /release /opt:ref /opt:icf "/out:$out\SplitTunBind.sys" "$out\SplitTunBind.obj" "/libpath:$lib" ntoskrnl.lib fwpkclnt.lib bufferoverflowfastfailk.lib
    if ($LASTEXITCODE) { throw 'WDK link failed' }
    & dumpbin.exe /headers /imports "$out\SplitTunBind.sys"
    if ($LASTEXITCODE) { throw 'PE inspection failed' }
    Get-FileHash "$out\SplitTunBind.sys" -Algorithm SHA256
    cargo test --locked --features wfp-lab --target x86_64-pc-windows-msvc
    if ($LASTEXITCODE) { throw 'Rust tests failed' }
    cargo build --locked --features wfp-lab --release --target x86_64-pc-windows-msvc --target-dir "$out\rust"
    if ($LASTEXITCODE) { throw 'Controller build failed' }
} finally { Pop-Location }
