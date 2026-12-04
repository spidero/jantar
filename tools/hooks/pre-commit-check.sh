#!/usr/bin/env bash
# Claude Code PreToolUse hook for `git commit`: rustfmt, clippy (-D warnings) and tests must pass.
# Exit code 2 blocks the commit and shows the reason to Claude.
command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
# Only act on `git commit` (anywhere in a compound command); the settings `if` filter
# is not relied upon.
cmd=$(jq -r '.tool_input.command // empty' 2>/dev/null)
grep -qE '(^|[;&|(]|\s)git\s+(-C\s+\S+\s+)?commit(\s|$)' <<<"$cmd" || exit 0
cd "$(dirname "$0")/../.." || exit 0
[[ -f Cargo.toml ]] || exit 0
log=$(mktemp)
trap 'rm -f "$log"' EXIT
# Files edited outside the Edit tool (scripts, sed) skip the rustfmt hook; CI checks fmt.
if ! cargo fmt --all --check >"$log" 2>&1; then
    { echo "Commit blocked: code not formatted, run cargo fmt --all."; tail -40 "$log"; } >&2
    exit 2
fi
if ! cargo clippy --workspace --all-targets --quiet -- -D warnings >"$log" 2>&1; then
    { echo "Commit blocked: cargo clippy failed."; tail -40 "$log"; } >&2
    exit 2
fi
if ! cargo test --workspace --quiet >"$log" 2>&1; then
    { echo "Commit blocked: cargo test failed."; tail -40 "$log"; } >&2
    exit 2
fi
exit 0
