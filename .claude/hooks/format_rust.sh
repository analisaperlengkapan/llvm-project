#!/usr/bin/env bash
# Claude Code PostToolUse hook: rustfmt an edited Rust file under llvm-rs/ with
# the pinned toolchain (llvm-rs/rust-toolchain.toml). Never blocks: formatting
# problems surface in `cargo xtask ci`.
set -u
root=${CLAUDE_PROJECT_DIR:-$(pwd)}
file=$(python3 -c 'import json,sys; d=json.load(sys.stdin); t=d.get("tool_input") or {}; print(t.get("file_path",""))' 2>/dev/null)
case "$file" in
    "$root"/llvm-rs/*.rs | llvm-rs/*.rs) ;;
    *) exit 0 ;;
esac
cd "$root/llvm-rs" 2>/dev/null || exit 0
rustfmt --edition 2024 "$file" >/dev/null 2>&1 || true
exit 0
