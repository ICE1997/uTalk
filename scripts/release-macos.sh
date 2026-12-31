#!/usr/bin/env bash
# macOS release: uTalk.app (with utalk-mcp inside), a DMG and a CLI archive.
# Run after `pnpm install --frozen-lockfile`.
#   scripts/release-macos.sh                host architecture
#   scripts/release-macos.sh --universal    Apple Silicon + Intel (needs both rustup targets)
#   --allow-dirty                           build from uncommitted changes (recorded as dirty)
# Set APPLE_SIGNING_IDENTITY (and notarization variables) to let Tauri sign;
# otherwise the app is ad-hoc signed and Gatekeeper asks on first open.
set -euo pipefail
cd "$(dirname "$0")/.."

universal=false
allow_dirty=false
for arg in "$@"; do
  case $arg in
    --universal) universal=true ;;
    --allow-dirty) allow_dirty=true ;;
    *) echo "usage: $0 [--universal] [--allow-dirty]" >&2; exit 2 ;;
  esac
done

version=$(node -p 'require("./package.json").version')
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Expected a numeric release version" >&2; exit 1; }
# Every Tauri config (base and platform overlays) must carry this version: a `version`
# field, if present, must match, and a window title is "uTalk" or "uTalk <version>".
node - "$version" <<'EOF'
const fs = require("fs");
const version = process.argv[2];
const bad = [];
for (const name of fs.readdirSync("src-tauri").filter(f => /^tauri.*\.conf\.json$/.test(f))) {
  const c = JSON.parse(fs.readFileSync(`src-tauri/${name}`, "utf8"));
  if (c.version !== undefined && c.version !== version) bad.push(`${name}: version ${c.version}`);
  for (const w of c.app?.windows ?? [])
    if (w.title !== undefined && w.title !== "uTalk" && w.title !== `uTalk ${version}`)
      bad.push(`${name}: window title "${w.title}"`);
}
const base = JSON.parse(fs.readFileSync("src-tauri/tauri.conf.json", "utf8"));
if (base.version === undefined) bad.push("tauri.conf.json: version missing");
if (base.app.windows[0].title === "uTalk") bad.push(`tauri.conf.json: window title must be "uTalk ${version}"`);
if (bad.length) { console.error(`Tauri configs do not match ${version}:\n  ${bad.join("\n  ")}`); process.exit(1); }
EOF
cargo_versions=$(cargo metadata --locked --no-deps --format-version 1 |
  node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>console.log([...new Set(JSON.parse(s).packages.map(p=>p.version))].join(",")))')
if [[ $cargo_versions != "$version" ]]; then
  echo "Rust workspace ($cargo_versions) and frontend ($version) versions differ" >&2
  exit 1
fi
commit=$(git rev-parse --verify HEAD)
dirty=false
if [[ -n $(git status --porcelain) ]]; then
  dirty=true
  if ! $allow_dirty; then
    git status --short >&2
    echo "The worktree has uncommitted changes. Commit them or pass --allow-dirty." >&2
    exit 1
  fi
fi

# Tauri signs with APPLE_SIGNING_IDENTITY. "-" asks for an ad-hoc signature, so the
# bundle is sealed and passes `codesign --verify` even without a certificate.
# Without one, a local self-signed identity (see scripts/mac-app.sh) keeps the
# signature stable between builds; it is still not a notarizable release signature.
signed=true
if [[ -z ${APPLE_SIGNING_IDENTITY:-} ]]; then
  signed=false
  local_identity=${UTALK_LOCAL_IDENTITY:-uTalk Local Signing}
  if security find-identity -p codesigning 2>/dev/null | grep -qF "\"$local_identity\""; then
    export APPLE_SIGNING_IDENTITY=$local_identity
  else
    export APPLE_SIGNING_IDENTITY=-
  fi
fi

# The bundler leaves earlier DMGs in place. Remove them so an old version never ships.
# utalk-mcp is built, signed and staged by scripts/macos-sidecar.sh (beforeBuildCommand).
# With the updater key (TAURI_SIGNING_PRIVATE_KEY), also make the signed
# uTalk.app.tar.gz that in-app updates download.
updater=()
[[ -n ${TAURI_SIGNING_PRIVATE_KEY:-} ]] && updater=(--config '{"bundle":{"createUpdaterArtifacts":true}}')
if $universal; then
  arch=universal
  for t in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --locked --release --target "$t" -p utalk-cli
  done
  cli=target/universal-apple-darwin/release/utalk-cli
  mkdir -p "$(dirname "$cli")"
  lipo -create -output "$cli" \
    target/aarch64-apple-darwin/release/utalk-cli target/x86_64-apple-darwin/release/utalk-cli
  bundle=target/universal-apple-darwin/release/bundle
  rm -rf "$bundle/dmg" "$bundle/macos/uTalk.app" "$bundle/macos/uTalk.app.tar.gz"*
  pnpm tauri build --target universal-apple-darwin --bundles app,dmg ${updater[@]+"${updater[@]}"}
else
  arch=$(uname -m)
  cargo build --locked --release -p utalk-cli
  cli=target/release/utalk-cli
  bundle=target/release/bundle
  rm -rf "$bundle/dmg" "$bundle/macos/uTalk.app" "$bundle/macos/uTalk.app.tar.gz"*
  pnpm tauri build --bundles app,dmg ${updater[@]+"${updater[@]}"}
fi

app="$bundle/macos/uTalk.app"
mcp_path="$app/Contents/MacOS/utalk-mcp"
[[ -x $mcp_path ]] || { echo "utalk-mcp missing from the app bundle" >&2; exit 1; }
cmp -s target/macos-sidecar/utalk-mcp "$mcp_path" ||
  { echo "The bundled utalk-mcp is not the one this build staged" >&2; exit 1; }
codesign --verify --deep --strict --verbose=2 "$app"
# Gatekeeper accepts a Developer ID app only once it is notarized, so a signed
# release also needs the notarization variables Tauri reads (APPLE_ID etc.).
if $signed; then
  spctl -a -t exec -vv "$app"
fi

shopt -s nullglob
dmgs=("$bundle/dmg/uTalk_${version}_"*.dmg)
shopt -u nullglob
if [[ ${#dmgs[@]} -ne 1 ]]; then
  echo "Expected exactly one uTalk_${version}_*.dmg in $bundle/dmg, found ${#dmgs[@]}" >&2
  exit 1
fi

out="releases/uTalk-$version-macos-$arch"
rm -rf "$out" "$out".* "$out"-*
mkdir -p "$out/docs"
cp "$cli" "$out/utalk-cli"
cp README.md CHANGELOG.md "$out/"
cp docs/guide.md docs/development.md docs/compatibility.md docs/architecture.md "$out/docs/"

sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
entry() { printf '{"name":"%s","bytes":%s,"sha256":"%s"}' "$2" "$(stat -f %z "$1")" "$(sha "$1")"; }
source_json="\"version\":\"$version\",\"commit\":\"$commit\",\"dirty\":$dirty,\"target\":\"macos-$arch\""

files=()
for name in utalk-cli README.md CHANGELOG.md docs/guide.md docs/development.md docs/compatibility.md docs/architecture.md; do
  files+=("$(entry "$out/$name" "$name")")
done
mcp=$(entry "$mcp_path" "uTalk.app/Contents/MacOS/utalk-mcp")
(IFS=,; echo "{$source_json,\"package\":\"cli\",\"files\":[${files[*]}],\"bridge\":$mcp}") > "$out/build-info.json"

# Archive an explicit list, as release.ps1 does, so stray files never ship.
(cd "$out" && zip -q -X "../$(basename "$out")-cli.zip" utalk-cli README.md CHANGELOG.md docs/guide.md docs/development.md docs/compatibility.md docs/architecture.md build-info.json)
cp "${dmgs[0]}" "$out.dmg"
if [[ ${#updater[@]} -gt 0 ]]; then
  cp "$app.tar.gz" "$out.app.tar.gz"
  cp "$app.tar.gz.sig" "$out.app.tar.gz.sig"
fi

artifacts=()
for f in "$out.dmg" "$out-cli.zip"; do
  echo "$(sha "$f")  $(basename "$f")" | tee "$f.sha256"
  artifacts+=("$(entry "$f" "$(basename "$f")")")
done
(IFS=,; echo "{$source_json,\"artifacts\":[${artifacts[*]}]}") > "$out.release.json"
