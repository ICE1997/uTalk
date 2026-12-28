# Verify the Rust package graph. The rules live in check-architecture.mjs,
# which `pnpm check:frontend` (and so check-all.ps1 and check-all.sh) also runs.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    . "$PSScriptRoot\env.ps1"
    node "$PSScriptRoot\check-architecture.mjs"
    if ($LASTEXITCODE) { throw 'Architecture check failed' }
} finally {
    Pop-Location
}
