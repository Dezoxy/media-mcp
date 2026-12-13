#!/usr/bin/env bash
# Advisory only. Do not execute a project's build scripts on every edit.
set -euo pipefail
file="$(jq -r '.tool_input.file_path // .tool_response.filePath // empty' 2>/dev/null || true)"
[[ "$file" == *.rs && -f "$file" ]] || exit 0
command -v rustfmt >/dev/null || exit 0
if ! rustfmt --edition 2024 --config skip_children=true --check -- "$file" >/dev/null 2>&1; then
  jq -nc '{hookSpecificOutput:{hookEventName:"PostToolUse",additionalContext:"Rust formatting or parsing needs attention. Run cargo fmt --check."}}'
fi
