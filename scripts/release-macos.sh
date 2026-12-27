#!/usr/bin/env bash
# macOS release: uTalk.app (with utalk-mcp inside), a DMG and a CLI archive.
# Run after `pnpm install --frozen-lockfile`.
#   scripts/release-macos.sh              host architecture
#   scripts/release-macos.sh --universal  Apple Silicon + Intel (needs both rustup targets)
# Set APPLE_SIGNING_IDENTITY (and notarization variables) to let Tauri sign;
# otherwise the app is ad-hoc signed and Gatekeeper asks on first open.
set -euo pipefail
cd "$(dirname "$0")/.."

universal=false
case "${1:-}" in
  --universal) universal=true ;;
  "") ;;
  *) echo "usage: $0 [--universal]" >&2; exit 2 ;;
esac

version=$(node -p 'require("./package.json").version')
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Expected a numeric release version" >&2; exit 1; }
conf=$(node -p 'const c=require("./src-tauri/tauri.conf.json"); c.version+"|"+c.app.windows[0].title')
cargo_versions=$(cargo metadata --locked --no-deps --format-version 1 |
  node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>console.log([...new Set(JSON.parse(s).packages.map(p=>p.version))].join(",")))')
if [[ $conf != "$version|uTalk $version" || $cargo_versions != "$version" ]]; then
  echo "Desktop, Rust workspace and frontend versions differ" >&2
  exit 1
fi
commit=$(git rev-parse --verify HEAD)
dirty=false
[[ -n $(git status --porcelain) ]] && dirty=true

if $universal; then
  arch=universal
  targets=(aarch64-apple-darwin x86_64-apple-darwin)
  for t in "${targets[@]}"; do
    cargo build --locked --release --target "$t" -p utalk-cli -p utalk-mcp
  done
  # tauri.macos.conf.json bundles target/release/utalk-mcp.
  mkdir -p target/release
  for bin in utalk-mcp utalk-cli; do
    lipo -create -output "target/release/$bin" \
      "target/aarch64-apple-darwin/release/$bin" "target/x86_64-apple-darwin/release/$bin"
  done
  pnpm tauri build --target universal-apple-darwin --bundles app,dmg
  bundle=target/universal-apple-darwin/release/bundle
else
  arch=$(uname -m)
  cargo build --locked --release -p utalk-cli -p utalk-mcp
  pnpm tauri build --bundles app,dmg
  bundle=target/release/bundle
fi

app="$bundle/macos/uTalk.app"
[[ -x "$app/Contents/MacOS/utalk-mcp" ]] || { echo "utalk-mcp missing from the app bundle" >&2; exit 1; }

out="releases/uTalk-$version-macos-$arch"
rm -rf "$out" "$out".*
mkdir -p "$out/docs"
cp target/release/utalk-cli README.md "$out/"
cp docs/compatibility.md docs/architecture.md "$out/docs/"

sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
entry() { printf '{"name":"%s","bytes":%s,"sha256":"%s"}' "$2" "$(stat -f %z "$1")" "$(sha "$1")"; }
source_json="\"version\":\"$version\",\"commit\":\"$commit\",\"dirty\":$dirty,\"target\":\"macos-$arch\""

files=()
for name in utalk-cli README.md docs/compatibility.md docs/architecture.md; do
  files+=("$(entry "$out/$name" "$name")")
done
mcp=$(entry "$app/Contents/MacOS/utalk-mcp" "uTalk.app/Contents/MacOS/utalk-mcp")
(IFS=,; echo "{$source_json,\"package\":\"cli\",\"files\":[${files[*]}],\"bridge\":$mcp}") > "$out/build-info.json"

# Archive an explicit list, as release.ps1 does, so stray files never ship.
(cd "$out" && zip -q -X "../$(basename "$out")-cli.zip" utalk-cli README.md docs/compatibility.md docs/architecture.md build-info.json)
dmg=$(ls "$bundle"/dmg/*.dmg | head -1)
cp "$dmg" "$out.dmg"

artifacts=()
for f in "$out.dmg" "$out-cli.zip"; do
  echo "$(sha "$f")  $(basename "$f")" | tee "$f.sha256"
  artifacts+=("$(entry "$f" "$(basename "$f")")")
done
(IFS=,; echo "{$source_json,\"artifacts\":[${artifacts[*]}]}") > "$out.release.json"
