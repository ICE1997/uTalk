# Run the isolated loopback test directly, so Cargo is excluded from samples.
[CmdletBinding()]
param([ValidateRange(5, 28800)][int]$Seconds = 60)
$ErrorActionPreference = 'Stop'
$previous = $env:UTALK_STRESS_SECONDS
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    . "$PSScriptRoot\env.ps1"
    $build = cargo test --locked -p utalk-core --test transfers --no-run --message-format=json-render-diagnostics
    if ($LASTEXITCODE) { throw 'Unable to build the loopback test' }
    $exe = $build | ConvertFrom-Json | Where-Object { $_.target.name -eq 'transfers' -and $_.executable } |
        Select-Object -ExpandProperty executable -Last 1
    if (!$exe) { throw 'Missing test binary' }
    $env:UTALK_STRESS_SECONDS = "$Seconds"
    $test = Start-Process -FilePath $exe -WindowStyle Hidden -PassThru -ArgumentList @(
        '--exact', 'reconnect_and_verify_loopback_files', '--nocapture', '--test-threads=1'
    ) -RedirectStandardOutput ($output = [IO.Path]::GetTempFileName()) -RedirectStandardError ($errors = [IO.Path]::GetTempFileName())
    try {
        $start = [Diagnostics.Stopwatch]::StartNew()
        $peakRss = $peakPrivate = $peakHandles = $samples = 0
        while (!$test.WaitForExit(1000)) {
            $test.Refresh()
            if ($test.HasExited) { break }
            $rss = [math]::Round($test.WorkingSet64 / 1MB, 2)
            $privateMiB = [math]::Round($test.PrivateMemorySize64 / 1MB, 2)
            $handles = $test.HandleCount
            if ($test.HasExited) { break }
            $peakRss = [math]::Max([double]$peakRss, $rss)
            $peakPrivate = [math]::Max([double]$peakPrivate, $privateMiB)
            $peakHandles = [math]::Max($peakHandles, $handles)
            $samples++
            $last = "seconds=$([int]$start.Elapsed.TotalSeconds) rss_mib=$rss private_mib=$privateMiB handles=$handles"
            if ($samples -eq 1 -or $samples % 60 -eq 0) { Write-Output $last }
        }
        $test.WaitForExit()
        if ($samples) {
            Write-Output $last
            Write-Output "samples=$samples peak_rss_mib=$peakRss peak_private_mib=$peakPrivate peak_handles=$peakHandles"
        }
        Get-Content -LiteralPath $output, $errors
        if ($test.ExitCode -ne 0 -or !(Select-String -LiteralPath $output -Pattern '1 passed')) {
            throw 'Loopback test failed'
        }
    } finally {
        if (!$test.HasExited) { $test.Kill(); $test.WaitForExit() }
        $test.Dispose()
        Remove-Item -LiteralPath $output, $errors
    }
} finally {
    $env:UTALK_STRESS_SECONDS = $previous
    Pop-Location
}
