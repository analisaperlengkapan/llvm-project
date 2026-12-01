#!/usr/bin/env bash
# Build a profile-guided `dist` toolchain from one or more training IR files.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)

if [ "$#" -eq 0 ]; then
    echo "usage: tests/pgo-build.sh training.ll [more.ll ...]" >&2
    exit 2
fi

INPUTS=()
for input in "$@"; do
    case "$input" in
        /*) ;;
        *) input="$PWD/$input" ;;
    esac
    if [ ! -f "$input" ]; then
        echo "training input not found: $input" >&2
        exit 2
    fi
    INPUTS+=("$input")
done
cd "$ROOT"

CARGO=${CARGO:-cargo}
TARGET=${CARGO_TARGET_DIR:-$ROOT/target}
HOST=$(rustc -vV | sed -n 's/^host: //p')
if [ -z "$HOST" ]; then
    echo "cannot determine the host target" >&2
    exit 1
fi
GEN=$TARGET/pgo-gen
USE=$TARGET/pgo-use
DATA=$TARGET/pgo-data
GEN_BIN=$GEN/$HOST/dist
USE_BIN=$USE/$HOST/dist

rm -rf "$GEN" "$USE" "$DATA"
mkdir -p "$DATA"

# Cargo splits RUSTFLAGS on whitespace, so a profile path with spaces cannot be
# passed that way. Encoded flags keep every option as one argument and take
# precedence over RUSTFLAGS. Drop inherited PGO options before adding ours.
encoded_flags() {
    local encoded=${CARGO_ENCODED_RUSTFLAGS:-}
    local flags=()
    local filtered=()
    local flag_count=0
    local filtered_count=0
    local flag
    local read_status=1
    if [ -n "$encoded" ]; then
        # Bash 3.2 has no mapfile. The loop keeps spaces inside each flag and
        # does not perform pathname expansion.
        while IFS= read -r -d $'\037' flag; do
            flags[$flag_count]="$flag"
            flag_count=$((flag_count + 1))
        done < <(printf '%s\037' "$encoded")
        read_status=$?
        if [ "$read_status" -gt 1 ] || [ "$flag_count" -eq 0 ]; then
            echo "cannot decode CARGO_ENCODED_RUSTFLAGS" >&2
            return 1
        fi
    fi
    local index=0
    while [ "$index" -lt "$flag_count" ]; do
        flag=${flags[$index]}
        case "$flag" in
            -Cprofile-generate*|-Cprofile-use*|--codegen=profile-generate*|--codegen=profile-use*)
                index=$((index + 1))
                continue
                ;;
            -C|--codegen)
                local next=""
                if [ $((index + 1)) -lt "$flag_count" ]; then
                    next=${flags[$((index + 1))]}
                fi
                case "$next" in
                    profile-generate*|profile-use*)
                        index=$((index + 2))
                        continue
                        ;;
                esac
                ;;
        esac
        filtered[$filtered_count]="$flag"
        filtered_count=$((filtered_count + 1))
        index=$((index + 1))
    done
    local output=""
    local first=1
    index=0
    while [ "$index" -lt "$filtered_count" ]; do
        if [ "$first" -eq 0 ]; then
            output="$output"$'\037'
        fi
        output="$output${filtered[$index]}"
        first=0
        index=$((index + 1))
    done
    if [ "$filtered_count" -gt 0 ]; then
        output="$output"$'\037'
    fi
    printf '%s' "$output$1"
}

encoded_flags_value=""
if ! encoded_flags_value=$(encoded_flags "-Cprofile-generate=$DATA"); then
    echo "failed to prepare profile-generate flags" >&2
    exit 1
fi
CARGO_ENCODED_RUSTFLAGS="$encoded_flags_value" \
    CARGO_TARGET_DIR="$GEN" \
    "$CARGO" build -q --profile dist --target "$HOST" -p llvm-rust-tools \
    --bin llvm-as-rust --bin llvm-dis-rust --bin llvm-rust-bench

tag=0
for input in "${INPUTS[@]}"; do
    bitcode="$DATA/train-$tag.bc"
    LLVM_PROFILE_FILE="$DATA/as-$tag-%p.profraw" \
        "$GEN_BIN/llvm-as-rust" "$input" -o "$bitcode"
    LLVM_PROFILE_FILE="$DATA/dis-$tag-%p.profraw" \
        "$GEN_BIN/llvm-dis-rust" "$bitcode" -o /dev/null
    for mode in parse-only assemble disassemble; do
        LLVM_PROFILE_FILE="$DATA/bench-$tag-$mode-%p.profraw" \
            "$GEN_BIN/llvm-rust-bench" -n 10 "--$mode" "$input" >/dev/null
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
encoded_flags_value=""
if ! encoded_flags_value=$(encoded_flags "-Cprofile-use=$DATA/merged.profdata"); then
    echo "failed to prepare profile-use flags" >&2
    exit 1
fi
CARGO_ENCODED_RUSTFLAGS="$encoded_flags_value" \
    CARGO_TARGET_DIR="$USE" \
    "$CARGO" build -q --profile dist --target "$HOST" -p llvm-rust-tools \
    --bin llvm-as-rust --bin llvm-dis-rust --bin llvm-rust-bench

echo "PGO tools: $USE_BIN"
