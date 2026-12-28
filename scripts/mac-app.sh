#!/usr/bin/env bash
# Build uTalk.app for local use (target/release/bundle/macos/uTalk.app).
#
# Keychain items (the data protection key, history.key) only stay readable without a
# password prompt while the app's signature stays the same. An ad-hoc signature changes
# with every build, so this signs with a stable local identity when one exists:
#   UTALK_LOCAL_IDENTITY (default "uTalk Local Signing"), a self-signed code-signing
#   certificate in the login keychain. Without it the build stays ad-hoc signed.
# APPLE_SIGNING_IDENTITY, if set, takes precedence (e.g. a Developer ID).
set -euo pipefail
cd "$(dirname "$0")/.."
local_identity=${UTALK_LOCAL_IDENTITY:-uTalk Local Signing}
if [[ -z ${APPLE_SIGNING_IDENTITY:-} ]] &&
  security find-identity -p codesigning 2>/dev/null | grep -qF "\"$local_identity\""; then
  export APPLE_SIGNING_IDENTITY=$local_identity
fi
echo "Signing identity: ${APPLE_SIGNING_IDENTITY:--  (ad-hoc)}"
pnpm tauri build --bundles app "$@"
codesign --verify --deep --strict target/release/bundle/macos/uTalk.app
