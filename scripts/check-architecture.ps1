# Verify the Rust package graph without building or starting a client.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    . "$PSScriptRoot\env.ps1"
    $json = cargo metadata --locked --format-version 1 --no-deps
    if ($LASTEXITCODE) { throw 'Cannot read Cargo metadata' }
    $packages = ($json | ConvertFrom-Json).packages
    $allowed = @{
        'utalk-domain'   = @()
        'utalk-protocol' = @('utalk-domain')
        'utalk-core'     = @('utalk-domain', 'utalk-protocol')
        'utalk-storage'  = @('utalk-domain')
        'utalk-service'  = @('utalk-domain', 'utalk-core', 'utalk-storage')
        'utalk-cli'      = @('utalk-core', 'utalk-service')
        'utalk-mcp'      = @()
        'utalk'          = @('utalk-domain', 'utalk-core', 'utalk-storage', 'utalk-service')
    }
    foreach ($pkg in $packages) {
        $name = $pkg.name
        if (!$allowed.ContainsKey($name)) { throw "Missing dependency rules for $name" }
        foreach ($dependency in $pkg.dependencies) {
            if ($dependency.kind -eq 'dev') { continue }
            $target = $dependency.name
            if ($target -in $packages.name -and $target -notin $allowed[$name]) {
                throw "Invalid dependency $name -> $target"
            }
            if ($name -ne 'utalk' -and $target -match '^tauri($|-)') {
                throw "Desktop dependency in $name"
            }
            if ($name -ne 'utalk-storage' -and $target -match '^(sqlx|rusqlite|libsqlite3-sys)($|-)') {
                throw "Database dependency in $name"
            }
            if ($name -in 'utalk-domain', 'utalk-protocol' -and $target -match '^(tokio|rusty_enet|async-std)($|-)') {
                throw "Runtime dependency in $name"
            }
        }
    }

    # The codec and domain model should also stay free of runtime dependencies
    # introduced transitively by another library's default features.
    $models = cargo tree --locked -p utalk-domain -p utalk-protocol --edges normal --prefix none
    if ($LASTEXITCODE) { throw 'Cannot read the codec and domain dependency graph' }
    if ($models -match '^(tokio|rusty_enet|async-std|tauri|sqlx|libsqlite3-sys)( |-)') {
        throw 'Domain or protocol unexpectedly pulls in a runtime, desktop or database library'
    }

    # Storage tests use domain events. The live socket integration lives in service.
    $storage = cargo tree --locked -p utalk-storage --edges normal,dev --prefix none
    if ($LASTEXITCODE) { throw 'Cannot read the storage dependency graph' }
    $leaks = @($storage -match '^utalk-(?!storage |domain )')
    if ($leaks.Count) {
        throw "Storage must build and test without networking: $($leaks -join ', ')"
    }

    # Check the actual normal feature graph. Workspace builds can unify features
    # and conceal an accidental history dependency in standalone CLI builds.
    $deps = cargo tree --locked -p utalk-cli -p utalk-mcp --edges normal --prefix none
    if ($LASTEXITCODE) { throw 'Cannot read the command-line dependency graph' }
    if ($deps -match '^(utalk-storage|tauri|sqlx|libsqlite3-sys)( |-)') {
        throw 'Command-line binaries unexpectedly pull in storage or desktop dependencies'
    }
    Write-Output "Verified $($packages.Count) Rust packages and domain, protocol, storage and CLI dependencies."
} finally {
    Pop-Location
}
