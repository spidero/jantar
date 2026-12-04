#!/usr/bin/env bash
# Claude Code PostToolUse hook: format an edited Rust file with rustfmt (uses rustfmt.toml).
command -v rustfmt >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
f=$(jq -r '.tool_response.filePath // .tool_input.file_path // empty')
[[ $f == *.rs && -f $f ]] || exit 0
cd "$(dirname "$0")/../.." && rustfmt --edition 2024 "$f"
