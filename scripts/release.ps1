# Portable Windows x64 executables. Run after pnpm install --frozen-lockfile.
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    . "$PSScriptRoot\env.ps1"
    $version = (Get-Content package.json -Raw | ConvertFrom-Json).version
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected a numeric release version' }
    $target = 'x86_64-pc-windows-msvc'
    $folder = "releases\uTalk-$version-windows-x64"
    pnpm tauri build --target $target --no-bundle
    if ($LASTEXITCODE) { throw 'Desktop build failed' }
    cargo build --locked --release --target $target -p utalk-cli -p utalk-mcp
    if ($LASTEXITCODE) { throw 'CLI or MCP build failed' }
    New-Item -ItemType Directory -Force -Path "$folder\docs" | Out-Null
    Copy-Item -LiteralPath "target\$target\release\utalk.exe" -Destination "$folder\uTalk.exe"
    Copy-Item -LiteralPath "target\$target\release\utalk-cli.exe", "target\$target\release\utalk-mcp.exe", "README.md" -Destination $folder
    Copy-Item -LiteralPath "docs\compatibility.md", "docs\architecture.md" -Destination "$folder\docs"
    Compress-Archive -LiteralPath "$folder\uTalk.exe","$folder\utalk-cli.exe","$folder\utalk-mcp.exe","$folder\README.md","$folder\docs" -DestinationPath "$folder.zip" -Force
    $checksum = Get-FileHash -LiteralPath "$folder.zip" -Algorithm SHA256
    "$($checksum.Hash.ToLowerInvariant())  $(Split-Path -Leaf $checksum.Path)" |
        Set-Content -Encoding ascii -LiteralPath "$folder.zip.sha256"
    $checksum
} finally {
    Pop-Location
}
