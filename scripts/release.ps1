# Run in Windows PowerShell 5.1 or PowerShell 7 after pnpm install --frozen-lockfile.
# -Installer also builds NSIS with a bundled WebView2 runtime.
# -Installer -RequireWebView2 targets machines that already have the runtime.
# -AllowDirty builds from uncommitted changes (recorded as dirty in the manifests).
[CmdletBinding()]
param([switch]$Installer, [switch]$RequireWebView2, [switch]$AllowDirty)

$ErrorActionPreference = 'Stop'
if ($RequireWebView2 -and !$Installer) { throw '-RequireWebView2 requires -Installer' }

# Windows PowerShell 5.1 turns each stderr line of a native command into an
# error record when output is redirected, and with Stop the script ends at
# cargo's first "Compiling" line. Run tools with stderr as plain text and
# judge them by exit code, as the callers already do.
function Invoke-UtalkTool([scriptblock]$Run, [switch]$Capture) {
    $ErrorActionPreference = 'Continue'
    & $Run 2>&1 | ForEach-Object {
        if ($_ -is [System.Management.Automation.ErrorRecord]) { Write-Host $_.ToString() }
        elseif ($Capture) { $_ }
        else { Write-Host $_ }
    }
}

function Get-UtalkFileInfo([string]$Path, [string]$Name) {
    $file = Get-Item -LiteralPath $Path
    [ordered]@{
        name = $Name
        bytes = $file.Length
        sha256 = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    }
}

function Write-UtalkChecksum([string]$Path) {
    $info = Get-UtalkFileInfo $Path (Split-Path -Leaf $Path)
    "$($info.sha256)  $($info.name)" | Set-Content -Encoding ascii -LiteralPath "$Path.sha256"
    Write-Host "$($info.name)  $($info.sha256)"
    return $info
}

function Write-UtalkManifest([string]$Path, $Manifest) {
    # UTF-8 without BOM on Windows PowerShell 5.1 as well as PowerShell 7.
    $json = $Manifest | ConvertTo-Json -Depth 8
    $full = if ([IO.Path]::IsPathRooted($Path)) { $Path } else { Join-Path (Get-Location) $Path }
    [IO.File]::WriteAllText($full, $json, [Text.UTF8Encoding]::new($false))
}

function Compress-UtalkPortable([string]$Folder, [string[]]$Names) {
    # PowerShell 7 loads these itself; Windows PowerShell 5.1 does not.
    Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
    # Use an explicit allowlist even if an earlier build left unrelated files in docs/.
    $stream = [IO.File]::Create("$Folder.zip")
    try {
        $archive = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create)
        try {
            foreach ($name in $Names) {
                [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                    $archive, (Join-Path $Folder $name), $name
                ) | Out-Null
            }
        } finally { $archive.Dispose() }
    } finally { $stream.Dispose() }
}

Push-Location (Join-Path $PSScriptRoot '..')
try {
    . "$PSScriptRoot\env.ps1"
    $version = (Get-Content package.json -Raw | ConvertFrom-Json).version
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected a numeric release version' }
    # Check the base config and every platform overlay: an overlay's window list
    # replaces the base one, so a stale title there would ship unnoticed.
    $config = Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json
    if ($config.version -ne $version -or $config.app.windows[0].title -ne "uTalk $version") {
        throw "src-tauri/tauri.conf.json does not match version $version"
    }
    foreach ($file in Get-ChildItem -LiteralPath src-tauri -Filter 'tauri*.conf.json') {
        $overlay = Get-Content -LiteralPath $file.FullName -Raw | ConvertFrom-Json
        if ($null -ne $overlay.version -and $overlay.version -ne $version) {
            throw "$($file.Name) has version $($overlay.version), expected $version"
        }
        if ($null -ne $overlay.app) {
            foreach ($window in @($overlay.app.windows)) {
                if ($null -eq $window -or $null -eq $window.title) { continue }
                if ($window.title -ne 'uTalk' -and $window.title -ne "uTalk $version") {
                    throw "$($file.Name) has window title '$($window.title)', expected 'uTalk $version'"
                }
            }
        }
    }
    $metadata = Invoke-UtalkTool -Capture { cargo metadata --locked --no-deps --format-version 1 }
    if ($LASTEXITCODE) { throw 'Cannot read Cargo metadata' }
    $packages = ($metadata | ConvertFrom-Json).packages
    if ($packages | Where-Object version -ne $version) {
        throw 'Rust workspace and frontend versions differ'
    }
    $commit = Invoke-UtalkTool -Capture { git rev-parse --verify HEAD }
    if ($LASTEXITCODE) { throw 'Cannot read the source revision' }
    $changes = Invoke-UtalkTool -Capture { git status --porcelain }
    if ($LASTEXITCODE) { throw 'Cannot read the worktree status' }
    if ($changes -and !$AllowDirty) {
        $changes | ForEach-Object { Write-Host $_ }
        throw 'The worktree has uncommitted changes. Commit them or pass -AllowDirty.'
    }
    $target = 'x86_64-pc-windows-msvc'
    $source = [ordered]@{ version = $version; commit = $commit; dirty = [bool]$changes; target = $target }
    $build = "target/$target/release"
    $folder = Join-Path (Get-Location) "releases/uTalk-$version-windows-x64"
    Invoke-UtalkTool { pnpm tauri build --target $target --no-bundle }
    if ($LASTEXITCODE) { throw 'Desktop build failed' }
    Invoke-UtalkTool { cargo build --locked --release --target $target -p utalk-cli -p utalk-mcp }
    if ($LASTEXITCODE) { throw 'CLI or MCP build failed' }

    New-Item -ItemType Directory -Force -Path "$folder/docs" | Out-Null
    $names = @('uTalk.exe','utalk-cli.exe','utalk-mcp.exe','README.md','CHANGELOG.md','docs/guide.md','docs/development.md','docs/compatibility.md','docs/architecture.md')
    $files = foreach ($name in $names) {
        $path = if ($name.EndsWith('.exe')) { "$build/$name" } else { $name }
        Copy-Item -LiteralPath $path -Destination "$folder/$name"
        Get-UtalkFileInfo "$folder/$name" $name
    }
    Write-UtalkManifest "$folder/build-info.json" ($source + @{ package = 'portable'; files = $files })
    Compress-UtalkPortable $folder ($names + 'build-info.json')
    $artifacts = @(Write-UtalkChecksum "$folder.zip")
    if ($Installer) {
        # The bundler patches the desktop executable in place. Package the portable copy first.
        $mode = if ($RequireWebView2) { 'skip' } else { 'offlineInstaller' }
        $bridge = Get-UtalkFileInfo "$build/utalk-mcp.exe" 'utalk-mcp.exe'
        $installerInfo = $source + @{ package = 'nsis'; webviewInstallMode = $mode; bridge = $bridge }
        Write-UtalkManifest "$build/installer-info.json" $installerInfo
        $overlay = @{
            bundle = @{
                resources = @{
                    "../$build/utalk-mcp.exe" = 'utalk-mcp.exe'
                    "../$build/installer-info.json" = 'build-info.json'
                }
                windows = @{ webviewInstallMode = @{ type = $mode } }
            }
        }
        # With the updater key (TAURI_SIGNING_PRIVATE_KEY), sign the setup for
        # in-app updates; without it the installer is built as before.
        $updater = [bool]$env:TAURI_SIGNING_PRIVATE_KEY
        if ($updater) { $overlay.bundle.createUpdaterArtifacts = $true }
        $overlayPath = Join-Path (Get-Location) "$build/installer-overlay.json"
        Write-UtalkManifest $overlayPath $overlay
        Invoke-UtalkTool { pnpm tauri bundle --target $target --ci --bundles nsis --config $overlayPath }
        if ($LASTEXITCODE) { throw 'NSIS packaging failed' }
        $script = Get-Content -LiteralPath "$build/nsis/x64/installer.nsi" -Raw
        foreach ($resource in 'utalk-mcp.exe','build-info.json') {
            if (!$script.Contains("/oname=$resource")) { throw "Missing installer resource: $resource" }
        }
        $suffix = if ($RequireWebView2) { 'setup-requires-webview2' } else { 'setup' }
        $setup = "$folder-$suffix.exe"
        Copy-Item -LiteralPath "$build/bundle/nsis/uTalk_$($version)_x64-setup.exe" -Destination $setup
        $artifacts += Write-UtalkChecksum $setup
        if ($updater) {
            Copy-Item -LiteralPath "$build/bundle/nsis/uTalk_$($version)_x64-setup.exe.sig" -Destination "$setup.sig"
        }
    }
    Write-UtalkManifest "$folder.release.json" ($source + @{ artifacts = $artifacts })
} finally {
    Pop-Location
}
