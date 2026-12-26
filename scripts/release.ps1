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
    cargo build --locked --release --target $target -p utalk-cli
    if ($LASTEXITCODE) { throw 'CLI build failed' }
    New-Item -ItemType Directory -Force -Path "$folder\docs" | Out-Null
    Copy-Item -LiteralPath "target\$target\release\utalk.exe" -Destination "$folder\uTalk.exe"
    Copy-Item -LiteralPath "target\$target\release\utalk-cli.exe", "README.md" -Destination $folder
    Copy-Item -LiteralPath "docs\compatibility.md" -Destination "$folder\docs"
    python.exe -I -B native-directory\prepare.py "$folder\native-directory"
    if ($LASTEXITCODE) { throw 'Native directory packaging failed' }
    Compress-Archive -LiteralPath "$folder\uTalk.exe","$folder\utalk-cli.exe","$folder\README.md","$folder\docs","$folder\native-directory" -DestinationPath "$folder.zip" -Force
    Get-FileHash -LiteralPath "$folder.zip" -Algorithm SHA256
} finally {
    Pop-Location
}
