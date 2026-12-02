#!/usr/bin/env bash
# Differential check: Rust bitcode writer/reader against the C++ LLVM oracle.
set -u

ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
cd "$ROOT"

llvm_tool_major() {
    "$1/$2" --version 2>/dev/null | sed -n 's/.*LLVM version \([0-9][0-9]*\)\..*/\1/p' | head -n1
}

llvm_complete() {
    [ -n "$1" ] && [ -x "$1/llvm-as" ] && [ -x "$1/llvm-dis" ] &&
        [ -x "$1/llvm-bcanalyzer" ]
}

llvm19_complete() {
    llvm_complete "$1" &&
        [ "$(llvm_tool_major "$1" llvm-as)" = 19 ] &&
        [ "$(llvm_tool_major "$1" llvm-dis)" = 19 ]
}

find_llvm19() {
    for candidate in ${LLVM19_BIN:-} /usr/lib/llvm-19/bin /usr/local/llvm-19/bin /opt/llvm-19/bin; do
        if llvm19_complete "$candidate"; then
            echo "$candidate"
            return
        fi
    done
}

find_preferred() {
    for candidate in ${LLVM_BIN:-} /usr/lib/llvm-25/bin /usr/lib/llvm-24/bin /usr/lib/llvm-23/bin; do
        if llvm_complete "$candidate" && [ "$(llvm_tool_major "$candidate" llvm-as)" -ge 23 ] 2>/dev/null; then
            echo "$candidate"
            return
        fi
    done
}

LLVM19_BIN=${LLVM19_BIN:-$(find_llvm19)}
PREFERRED_BIN=${LLVM_BIN:-$(find_preferred)}
if [ -z "$PREFERRED_BIN" ]; then
    PREFERRED_BIN=$LLVM19_BIN
fi
if [ -z "$PREFERRED_BIN" ]; then
    echo "FAIL no LLVM oracle found (set LLVM_BIN or LLVM19_BIN)"
    exit 1
fi
PREFERRED_MAJOR=$(llvm_tool_major "$PREFERRED_BIN" llvm-as)
if [ "$PREFERRED_MAJOR" = 19 ] && [ -z "$LLVM19_BIN" ]; then
    LLVM19_BIN=$PREFERRED_BIN
fi

V2_BIN=${LLVM_V2_BIN:-}
V2_REQUIRED=0
if [ -n "$V2_BIN" ]; then
    V2_REQUIRED=1
elif [ -n "$PREFERRED_MAJOR" ] && [ "$PREFERRED_MAJOR" -ge 23 ]; then
    V2_BIN=$PREFERRED_BIN
else
    for candidate in /usr/lib/llvm-25/bin /usr/lib/llvm-24/bin /usr/lib/llvm-23/bin; do
        if llvm_complete "$candidate"; then
            V2_BIN=$candidate
            break
        fi
    done
fi

CARGO=${CARGO:-cargo}
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

"$CARGO" build -p llvm-rust-tools --bin llvm-as-rust --bin llvm-dis-rust >/dev/null

normalize() {
    grep -v '^source_filename\|^; ModuleID' "$1"
}

oracle_accepts_text() {
    local oracle=$1 input=$2 tag=$3
    "$oracle/llvm-as" "$input" -o "$TMP/$tag.bc" 2>/dev/null &&
        "$oracle/llvm-dis" "$TMP/$tag.bc" -o "$TMP/$tag.ll" 2>/dev/null &&
        "$oracle/llvm-as" "$TMP/$tag.ll" -o "$TMP/$tag-self.bc" 2>/dev/null
}

oracle_accepts_bitcode() {
    local oracle=$1 input=$2 tag=$3
    "$oracle/llvm-dis" "$input" -o "$TMP/$tag.ll" 2>/dev/null &&
        "$oracle/llvm-as" "$TMP/$tag.ll" -o "$TMP/$tag-self.bc" 2>/dev/null
}

PASS=0
FAIL=0
SKIP=0

note_fail() {
    echo "FAIL $*"
    FAIL=$((FAIL + 1))
}

run_case() {
    local input=$1 oracle=$2 flags=$3 label=$4
    local name
    name=$(basename "$input")
    name=${name%.*}
    local cpp_bc="$TMP/$name-cpp.bc"
    local rust_bc="$TMP/$name-rust.bc"
    local cpp_ll="$TMP/$name-cpp.ll"
    local rust_ll="$TMP/$name-rust.ll"
    local read_ll="$TMP/$name-read.ll"
    local read_bc="$TMP/$name-read.bc"
    local read_canon="$TMP/$name-read-canon.ll"
    local before=$FAIL
    local -a rust_flags=($flags)

    if [[ "$input" == *.bc ]]; then
        if ! "$oracle/llvm-dis" "$input" -o "$cpp_ll" 2>/dev/null; then
            echo "SKIP $label $name: oracle cannot read fixture"
            SKIP=$((SKIP + 1))
            return
        fi
        if ! "$oracle/llvm-as" "$cpp_ll" -o "$TMP/$name-self.bc" 2>/dev/null; then
            echo "SKIP $label $name: oracle cannot reassemble fixture"
            SKIP=$((SKIP + 1))
            return
        fi
        if ! ./target/debug/llvm-dis-rust "${rust_flags[@]}" "$input" -o "$rust_ll"; then
            note_fail "reader decode: $label $name"
            return
        fi
        if ! "$oracle/llvm-bcanalyzer" "$input" >/dev/null 2>&1; then
            note_fail "bcanalyzer fixture: $label $name"
        fi
        if ! "$oracle/llvm-as" "$rust_ll" -o "$read_bc" 2>/dev/null ||
            ! "$oracle/llvm-dis" "$read_bc" -o "$read_canon" 2>/dev/null; then
            note_fail "reader reassemble: $label $name"
        elif ! diff -u <(normalize "$cpp_ll") <(normalize "$read_canon") >"$TMP/$name-reader-canon.diff"; then
            echo "FAIL reader fixture canonical: $label $name"
            cat "$TMP/$name-reader-canon.diff"
            FAIL=$((FAIL + 1))
        fi
        if ! ./target/debug/llvm-as-rust "${rust_flags[@]}" "$rust_ll" -o "$rust_bc"; then
            note_fail "reader rewrite: $label $name"
        else
            if ! "$oracle/llvm-bcanalyzer" "$rust_bc" >/dev/null 2>&1; then
                note_fail "bcanalyzer fixture round trip: $label $name"
            fi
            if ! "$oracle/llvm-dis" "$rust_bc" -o "$read_canon" 2>/dev/null; then
                note_fail "writer fixture disassemble: $label $name"
            elif ! diff -u <(normalize "$cpp_ll") <(normalize "$read_canon") >"$TMP/$name-writer-fixture.diff"; then
                echo "FAIL writer fixture: $label $name"
                cat "$TMP/$name-writer-fixture.diff"
                FAIL=$((FAIL + 1))
            fi
        fi
    else
        if ! "$oracle/llvm-as" "$input" -o "$cpp_bc" 2>/dev/null; then
            echo "SKIP $label $name: oracle cannot assemble fixture"
            SKIP=$((SKIP + 1))
            return
        fi
        if ! ./target/debug/llvm-as-rust "${rust_flags[@]}" "$input" -o "$rust_bc"; then
            note_fail "writer encode: $label $name"
            return
        fi
        if ! "$oracle/llvm-dis" "$cpp_bc" -o "$cpp_ll" 2>/dev/null ||
            ! "$oracle/llvm-dis" "$rust_bc" -o "$rust_ll" 2>/dev/null; then
            note_fail "writer disassemble: $label $name"
        elif ! diff -u <(normalize "$cpp_ll") <(normalize "$rust_ll") >"$TMP/$name-writer.diff"; then
            echo "FAIL writer: $label $name"
            cat "$TMP/$name-writer.diff"
            FAIL=$((FAIL + 1))
        fi
        if ! "$oracle/llvm-bcanalyzer" "$rust_bc" >/dev/null 2>&1; then
            note_fail "bcanalyzer writer: $label $name"
        fi
        if ! ./target/debug/llvm-dis-rust "${rust_flags[@]}" "$cpp_bc" -o "$read_ll"; then
            note_fail "reader decode: $label $name"
        elif ! "$oracle/llvm-as" "$read_ll" -o "$read_bc" 2>/dev/null ||
            ! "$oracle/llvm-dis" "$read_bc" -o "$read_canon" 2>/dev/null; then
            note_fail "reader reassemble: $label $name"
        else
            if ! "$oracle/llvm-bcanalyzer" "$read_bc" >/dev/null 2>&1; then
                note_fail "bcanalyzer reader: $label $name"
            fi
            if ! diff -u <(normalize "$cpp_ll") <(normalize "$read_canon") >"$TMP/$name-reader.diff"; then
                echo "FAIL reader: $label $name"
                cat "$TMP/$name-reader.diff"
                FAIL=$((FAIL + 1))
            fi
        fi
    fi

    if [ "$FAIL" -eq "$before" ]; then
        echo "PASS $label $name"
        PASS=$((PASS + 1))
    fi
}

# The preferred oracle is LLVM 23 or newer. LLVM 19 is only a fallback for
# fixtures that the preferred oracle rejects.
BASE_FLAGS=""
if [ "$PREFERRED_MAJOR" = 19 ]; then
    BASE_FLAGS="--llvm19"
fi
for input in tests/corpus/*.ll tests/corpus/*.bc; do
    [ -e "$input" ] || continue
    accepted=1
    if [[ "$input" == *.ll ]]; then
        oracle_accepts_text "$PREFERRED_BIN" "$input" base-check || accepted=0
    else
        oracle_accepts_bitcode "$PREFERRED_BIN" "$input" base-check || accepted=0
    fi
    if [ "$accepted" -eq 0 ]; then
        if llvm19_complete "$LLVM19_BIN"; then
            run_case "$input" "$LLVM19_BIN" "--llvm19" "(LLVM 19)"
        else
            echo "SKIP $input: no oracle accepts fixture"
            SKIP=$((SKIP + 1))
        fi
    else
        run_case "$input" "$PREFERRED_BIN" "$BASE_FLAGS" ""
    fi
done

# LLVM 23 rejects the unsized `spirv.Literal` alloca; default Rust rejects it
# too. The fixture remains here to exercise the explicit `--llvm19` path.
for input in tests/corpus/llvm19/*.ll; do
    [ -e "$input" ] || continue
    if [ "$PREFERRED_MAJOR" != 19 ] && oracle_accepts_text "$PREFERRED_BIN" "$input" legacy-check; then
        run_case "$input" "$PREFERRED_BIN" "" ""
    elif llvm19_complete "$LLVM19_BIN"; then
        run_case "$input" "$LLVM19_BIN" "--llvm19" "(LLVM 19)"
    else
        echo "SKIP $input: no oracle accepts fixture"
        SKIP=$((SKIP + 1))
    fi
done

v2_ready=0
if llvm_complete "$V2_BIN"; then
    v2_ready=1
fi
if [ "$V2_REQUIRED" -eq 1 ] && [ "$v2_ready" -ne 1 ]; then
    echo "FAIL v2 oracle: LLVM_V2_BIN must contain llvm-as, llvm-dis, and llvm-bcanalyzer: $V2_BIN"
    FAIL=$((FAIL + 1))
fi

if [ "$v2_ready" -eq 1 ]; then
    for input in tests/corpus/v2/*.ll; do
        [ -e "$input" ] || continue
        run_case "$input" "$V2_BIN" "" "(v2)"
    done
elif [ "$V2_REQUIRED" -eq 0 ]; then
    echo "SKIP v2 oracle (set LLVM_V2_BIN to an LLVM 23+ bin directory)"
fi

echo "SUMMARY preferred=$PREFERRED_BIN ($PREFERRED_MAJOR) llvm19=${LLVM19_BIN:-none} v2=${V2_BIN:-none}"
echo "SUMMARY PASS=$PASS FAIL=$FAIL SKIP=$SKIP"
[ "$FAIL" -eq 0 ]
