#!/usr/bin/env bash
# Build a profile-guided `dist` toolchain from one training IR file.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
cd "$ROOT"

INPUT=${1:?usage: tests/pgo-build.sh training.ll}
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

LLVM_PROFILE_FILE="$DATA/as-%p.profraw" \
    "$GEN/dist/llvm-as-rust" "$INPUT" -o "$DATA/train.bc"
LLVM_PROFILE_FILE="$DATA/dis-%p.profraw" \
    "$GEN/dist/llvm-dis-rust" "$DATA/train.bc" -o /dev/null
for mode in parse-only assemble disassemble; do
    LLVM_PROFILE_FILE="$DATA/bench-$mode-%p.profraw" \
        "$GEN/dist/llvm-rust-bench" -n 10 "--$mode" "$INPUT" >/dev/null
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
