# Local release-mode microbenchmarks. Correctness and byte counts are
# assertions in Rust. Wall-clock timings are diagnostics, not pass thresholds.
[CmdletBinding()]
param([ValidateRange(1, 25)][int]$Runs = 5)

$ErrorActionPreference = 'Stop'
function Get-UtalkMedianMilliseconds([double[]]$Samples) {
    $ordered = @($Samples | Sort-Object)
    $mid = [int][Math]::Floor($ordered.Count / 2)
    if ($ordered.Count % 2) { return $ordered[$mid] / 1000 }
    return ($ordered[$mid - 1] + $ordered[$mid]) / 2000
}

Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    . "$PSScriptRoot\env.ps1"
    $build = cargo test --locked --release --target x86_64-pc-windows-msvc -p utalk-core --lib --no-run --message-format=json-render-diagnostics
    if ($LASTEXITCODE) { throw 'Benchmark build failed' }
    $binary = $build | ForEach-Object { $_ | ConvertFrom-Json } |
        Where-Object { $_.target.name -eq 'utalk_core' -and $_.executable } |
        Select-Object -ExpandProperty executable -Last 1
    if (!$binary) { throw 'Missing utalk-core test binary' }

    $samples = foreach ($i in 1..$Runs) {
        $lines = & $binary _benchmark --ignored --test-threads=1 --nocapture
        if ($LASTEXITCODE) { throw "Benchmark failed in run $i. $lines" }
        foreach ($line in $lines) {
            if ($line -match '(peer_lookup|image_prepare) .*before_us=(\d+) after_us=(\d+)') {
                Write-Host "[$i] $($Matches[0])"
                [pscustomobject]@{ Name = $Matches[1]; Before = [double]$Matches[2]; After = [double]$Matches[3] }
            }
        }
    }
    foreach ($name in 'peer_lookup', 'image_prepare') {
        $rows = @($samples | Where-Object Name -eq $name)
        if ($rows.Count -ne $Runs) { throw "Missing results for $name" }
        [pscustomobject]@{
            Benchmark = $name
            Runs = $Runs
            MedianBeforeMs = Get-UtalkMedianMilliseconds $rows.Before
            MedianAfterMs = Get-UtalkMedianMilliseconds $rows.After
        }
    }
} finally {
    Pop-Location
}
