# Every local check before a commit or release (Windows; macOS/Linux: scripts/check-all.sh).
# Runs in Windows PowerShell 5.1 or PowerShell 7 after pnpm install --frozen-lockfile
# and npx playwright install chromium. The UI tests use Edge, which matches WebView2.
# Stops at the first failing step.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'

# Same as release.ps1: Windows PowerShell 5.1 turns native stderr lines into
# terminating errors, so print them as text and judge each tool by exit code.
function Invoke-UtalkTool([scriptblock]$Run) {
    $ErrorActionPreference = 'Continue'
    & $Run 2>&1 | ForEach-Object {
        if ($_ -is [System.Management.Automation.ErrorRecord]) { Write-Host $_.ToString() }
        else { Write-Host $_ }
    }
}

function Invoke-UtalkStep([string]$Name, [scriptblock]$Run) {
    Write-Host ''
    Write-Host "==> $Name"
    Invoke-UtalkTool $Run
    if ($LASTEXITCODE) { throw "$Name failed (exit code $LASTEXITCODE)" }
}

Push-Location (Join-Path $PSScriptRoot '..')
try {
    . "$PSScriptRoot\env.ps1"
    Invoke-UtalkStep 'cargo fmt' { cargo fmt --all --check }
    Invoke-UtalkStep 'cargo clippy' { cargo clippy --workspace --all-targets --locked -- -D warnings }
    Invoke-UtalkStep 'cargo test' { cargo test --workspace --locked }
    Invoke-UtalkStep 'pnpm check:frontend' { pnpm check:frontend }
    # src/types/generated must match the Rust IPC types (pnpm gen:types).
    Invoke-UtalkStep 'pnpm check:types' { pnpm check:types }
    Invoke-UtalkStep 'pnpm build' { pnpm build }
    Invoke-UtalkStep 'pnpm test:ui' { pnpm test:ui }
    Write-Host ''
    Write-Host 'All checks passed.'
} finally {
    Pop-Location
}
