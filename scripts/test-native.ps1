# From PowerShell 7 on Windows. Optional WSL runs fixed-port loopback tests
# in a separate network namespace while Classic is running on Windows.
[CmdletBinding()]
param([string]$WslDistribution)

$ErrorActionPreference = 'Stop'
$previousLinker = $env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER
Push-Location (Join-Path $PSScriptRoot '..')
try {
    . "$PSScriptRoot\env.ps1"
    cargo test --locked -p utalk-protocol nwt -- --test-threads=1
    if ($LASTEXITCODE) { throw "Native protocol tests failed" }
    cargo test --locked -p utalk-core --lib nwt -- --test-threads=1
    if ($LASTEXITCODE) { throw 'Native codec or transfer test failed' }
    cargo test --locked -p utalk-storage --test history -- --test-threads=1
    if ($LASTEXITCODE) { throw 'Message history test failed' }
    if (!$WslDistribution) { return }

    $env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER = 'rust-lld'
    $artifacts = cargo test --locked --target x86_64-unknown-linux-musl -p utalk-core --lib --test nwt --no-run --message-format=json-render-diagnostics
    if ($LASTEXITCODE) { throw 'WSL test build failed. Check the x86_64-unknown-linux-musl Rust target.' }
    $tests = @($artifacts | ConvertFrom-Json | Where-Object {
        $_.executable -and $_.target.name -in 'utalk_core', 'nwt'
    })
    if ($tests.Count -ne 2) { throw 'Expected core and nwt test executables' }
    foreach ($test in $tests) {
        $path = (Resolve-Path -LiteralPath $test.executable -Relative).Replace('\','/')
        wsl.exe --distribution $WslDistribution --exec $path --ignored --skip _benchmark --test-threads=1
        if ($LASTEXITCODE) { throw "Loopback tests failed in $WslDistribution" }
    }
} finally {
    $env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER = $previousLinker
    Pop-Location
}
