#!/usr/bin/env bash
# Every local check before a commit or release (macOS/Linux; Windows: scripts/check-all.ps1).
# Needs `pnpm install --frozen-lockfile` and `npx playwright install chromium webkit`.
#   scripts/check-all.sh          or   pnpm check
# Stops at the first failing step.
set -euo pipefail
cd "$(dirname "$0")/.."

step() { printf '\n==> %s\n' "$*"; "$@"; }

step cargo fmt --all --check
step cargo clippy --workspace --all-targets --locked -- -D warnings
step cargo test --workspace --locked
step pnpm check:frontend
# src/types/generated must match the Rust IPC types (pnpm gen:types).
step pnpm check:types
step pnpm build
step pnpm test:ui
# The macOS app renders in WKWebView, so also run the UI tests in WebKit there.
if [[ $(uname -s) == Darwin ]]; then
  UTALK_BROWSER=webkit step pnpm test:ui
fi
printf '\nAll checks passed.\n'
