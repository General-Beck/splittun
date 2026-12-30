# Read-only smoke test for an extracted SplitTun Windows preview.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
if (-not [Environment]::Is64BitOperatingSystem) { throw 'Windows x64 is required.' }
Push-Location -LiteralPath $PSScriptRoot
try {
    $files = Get-Content -LiteralPath '.\SHA256SUMS'
    $checked = @()
    foreach ($line in $files) {
        if ($line -notmatch '^([0-9a-fA-F]{64})  ([a-zA-Z0-9._-]+)$') { throw 'Malformed SHA256SUMS' }
        $expected = $Matches[1]
        $name = $Matches[2]
        if ((Get-FileHash -LiteralPath $name -Algorithm SHA256).Hash -ne $expected) {
            throw "File mismatch: $name"
        }
        $checked += $name
    }
    if ('splittun-win.exe' -notin $checked -or 'example.json' -notin $checked) { throw 'Incomplete manifest' }
    Write-Host "SHA256 OK: $($checked.Count) files"
    $exe = Join-Path $PSScriptRoot 'splittun-win.exe'
    & $exe --version
    if ($LASTEXITCODE -ne 0) { throw 'Version check failed' }
    $items = & $exe --lang en --help
    if ($LASTEXITCODE -ne 0 -or -not ($items -match '^\s+web\s+')) {
        throw 'Web editor command missing'
    }
    & $exe --lang en check example.json
    if ($LASTEXITCODE -ne 0) { throw 'Example check failed' }
    $json = & $exe list --json
    if ($LASTEXITCODE -ne 0) { throw 'Adapter read failed' }
    $raw = $json -join "`n"
    if ($raw.Trim() -notmatch '^\[') { throw 'Invalid adapter list' }
    $adapters = @($raw | ConvertFrom-Json)
    foreach ($a in $adapters) {
        if ($null -ne $a -and (-not $a.index -or -not $a.guid)) { throw 'Invalid adapter data' }
    }
    Write-Host 'Read-only checks passed. No sessions or network traffic tests were started.'
} finally { Pop-Location }
