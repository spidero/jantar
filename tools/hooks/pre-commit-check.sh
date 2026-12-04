#!/usr/bin/env bash
# Claude Code PreToolUse hook for `git commit`: clippy (-D warnings) and tests must pass.
# Exit code 2 blocks the commit and shows the reason to Claude.
command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
cd "$(dirname "$0")/../.." || exit 0
[[ -f Cargo.toml ]] || exit 0
log=$(mktemp)
trap 'rm -f "$log"' EXIT
if ! cargo clippy --workspace --all-targets --quiet -- -D warnings >"$log" 2>&1; then
    { echo "Commit blocked: cargo clippy failed."; tail -40 "$log"; } >&2
    exit 2
fi
if ! cargo test --workspace --quiet >"$log" 2>&1; then
    { echo "Commit blocked: cargo test failed."; tail -40 "$log"; } >&2
    exit 2
fi
exit 0
