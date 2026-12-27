# The release test measures actual SQL pages. Edge uses a separate 10,000-row
# synthetic source to isolate rendering, typing, and progress-event costs.
[CmdletBinding()]
param([ValidateRange(1, 25)][int]$Runs = 3)

$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    . "$PSScriptRoot\env.ps1"
    $build = cargo test --locked --release --target x86_64-pc-windows-msvc -p utalk-storage --lib --no-run --message-format=json-render-diagnostics
    if ($LASTEXITCODE) { throw 'Cannot build the storage benchmark' }
    $binary = $build | ConvertFrom-Json |
        Where-Object { $_.target.name -eq 'utalk_storage' -and $_.executable } |
        Select-Object -ExpandProperty executable -Last 1
    if (!$binary) { throw 'Missing utalk-storage test binary' }

    foreach ($round in 1..$Runs) {
        $lines = & $binary group_file_pages_benchmark --ignored --nocapture --test-threads=1
        $metrics = $lines -match 'group_files rows='
        if ($LASTEXITCODE -or !$metrics) { throw "Missing SQL result in run $round. $lines" }
        Write-Output "[$round] $metrics"
    }
    node --test tests/performance/group-files.mjs
    if ($LASTEXITCODE) { throw 'Transfer progress rendering test failed' }
} finally {
    Pop-Location
}
