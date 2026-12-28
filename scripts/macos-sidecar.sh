#!/usr/bin/env bash
# Build utalk-mcp for the macOS bundle and stage it at target/macos-sidecar/utalk-mcp,
# which tauri.macos.conf.json copies to uTalk.app/Contents/MacOS/utalk-mcp (the desktop
# app looks for the bridge next to its own executable).
#
# Runs as the macOS beforeBuildCommand, so a plain `pnpm tauri build` bundles a fresh
# bridge. The Tauri CLI sets TAURI_ENV_TARGET_TRIPLE and TAURI_ENV_DEBUG; run by hand it
# builds a release binary for the host.
#
# Tauri does not sign files listed in bundle.macOS.files, so the bridge is signed here
# with APPLE_SIGNING_IDENTITY (hardened runtime, secure timestamp, as notarization
# requires), or ad-hoc when no identity is set. Tauri then seals it into the app.
#
# bundle.externalBin is not used on purpose: tauri-build reads the platform config in
# every `cargo build`/`cargo test` of src-tauri, fails when the sidecar file is missing,
# and copies it over target/<profile>/utalk-mcp, the binary cargo just built.
set -euo pipefail
cd "$(dirname "$0")/.."

host=$(rustc -vV | sed -n 's/^host: //p')
triple=${TAURI_ENV_TARGET_TRIPLE:-$host}
profile=release
flags=(--locked -p utalk-mcp)
if [[ ${TAURI_ENV_DEBUG:-false} == true ]]; then profile=debug; else flags+=(--release); fi

out=target/macos-sidecar/utalk-mcp
rm -f "$out"
mkdir -p "$(dirname "$out")"

build() { # $1 = target triple; prints the path of the built binary
  if [[ $1 == "$host" ]]; then
    cargo build "${flags[@]}" >&2
    echo "target/$profile/utalk-mcp"
  else
    cargo build "${flags[@]}" --target "$1" >&2
    echo "target/$1/$profile/utalk-mcp"
  fi
}

case $triple in
  universal-apple-darwin)
    arm=$(build aarch64-apple-darwin)
    intel=$(build x86_64-apple-darwin)
    lipo -create -output "$out" "$arm" "$intel"
    ;;
  *-apple-darwin)
    cp "$(build "$triple")" "$out"
    ;;
  *)
    echo "macos-sidecar.sh: unsupported target $triple" >&2
    exit 1
    ;;
esac

identity=${APPLE_SIGNING_IDENTITY:--}
if [[ $identity == - ]]; then
  codesign --force --sign - "$out"
else
  codesign --force --options runtime --timestamp --sign "$identity" "$out"
fi
echo "Staged $out ($triple, $profile, signed with ${identity/#-/ad-hoc})"
