#!/usr/bin/env bash
# Build a profile-guided `dist` toolchain from one or more training IR files.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
cd "$ROOT"

if [ "$#" -eq 0 ]; then
    echo "usage: tests/pgo-build.sh training.ll [more.ll ...]" >&2
    exit 2
fi
CARGO=${CARGO:-cargo}
TARGET=${CARGO_TARGET_DIR:-$ROOT/target}
GEN=$TARGET/pgo-gen
USE=$TARGET/pgo-use
DATA=$TARGET/pgo-data

rm -rf "$GEN" "$USE" "$DATA"
mkdir -p "$DATA"

RUSTFLAGS="-Cprofile-generate=$DATA" CARGO_TARGET_DIR="$GEN" \
    "$CARGO" build -q --profile dist -p llvm-rust-tools \
    --bin llvm-as-rust --bin llvm-dis-rust --bin llvm-rust-bench

tag=0
for input in "$@"; do
    bitcode="$DATA/train-$tag.bc"
    LLVM_PROFILE_FILE="$DATA/as-$tag-%p.profraw" \
        "$GEN/dist/llvm-as-rust" "$input" -o "$bitcode"
    LLVM_PROFILE_FILE="$DATA/dis-$tag-%p.profraw" \
        "$GEN/dist/llvm-dis-rust" "$bitcode" -o /dev/null
    for mode in parse-only assemble disassemble; do
        LLVM_PROFILE_FILE="$DATA/bench-$tag-$mode-%p.profraw" \
            "$GEN/dist/llvm-rust-bench" -n 10 "--$mode" "$input" >/dev/null
    done
    tag=$((tag + 1))
done

PROFDATA=${LLVM_PROFDATA:-}
if [ -z "$PROFDATA" ]; then
    PROFDATA=$(find "$(rustc --print sysroot)" -name llvm-profdata -type f | head -n1)
fi
if [ -z "$PROFDATA" ]; then
    echo "llvm-profdata not found; run: rustup component add llvm-tools-preview" >&2
    exit 1
fi

"$PROFDATA" merge -o "$DATA/merged.profdata" "$DATA"/*.profraw
RUSTFLAGS="-Cprofile-use=$DATA/merged.profdata" CARGO_TARGET_DIR="$USE" \
    "$CARGO" build -q --profile dist -p llvm-rust-tools \
    --bin llvm-as-rust --bin llvm-dis-rust --bin llvm-rust-bench

echo "PGO tools: $USE/dist"
