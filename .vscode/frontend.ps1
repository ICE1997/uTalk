# Reuse a running uTalk dev server when starting another debug session.
$url = (Get-Content -Raw -LiteralPath 'src-tauri/tauri.conf.json' | ConvertFrom-Json).build.devUrl
try {
    $page = Invoke-WebRequest -Uri $url -UseBasicParsing -TimeoutSec 2 -MaximumRedirection 0 -ErrorAction Stop
    if ($page.Content -match '/@vite/client' -and $page.Content -match '<title>uTalk</title>') {
        Write-Host "Local: $url"
        return
    }
} catch {
    # Vite is not listening yet.
}
pnpm dev --clearScreen false
exit $LASTEXITCODE
