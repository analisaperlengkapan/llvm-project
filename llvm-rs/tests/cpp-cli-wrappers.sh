#!/usr/bin/env bash
# Build the libLLVM C API file wrappers used by the process-level benchmark.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
OUT=${1:-/tmp/llvm-cpp-cli}
LIBDIR=${LLVM_LIBDIR:-/usr/lib/x86_64-linux-gnu}

mkdir -p "$OUT/bin"
cc -O2 -o "$OUT/llvm-c-cli" "$ROOT/cpp-cli.c" \
    -L"$LIBDIR" -lLLVM-19 -Wl,-rpath,"$LIBDIR"

cat > "$OUT/bin/llvm-as" <<WRAPPER
#!/bin/sh
exec "$OUT/llvm-c-cli" as "\$1" "\$3"
WRAPPER
cat > "$OUT/bin/llvm-dis" <<WRAPPER
#!/bin/sh
exec "$OUT/llvm-c-cli" dis "\$1" "\$3"
WRAPPER
chmod +x "$OUT/bin/llvm-as" "$OUT/bin/llvm-dis"

echo "C++ oracle wrappers: $OUT/bin"
