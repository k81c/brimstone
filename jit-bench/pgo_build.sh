#!/usr/bin/env bash
# PGO release build: profile-generate, train on bench.js + realworld.js
# (interp and --jit), merge, profile-use rebuild.
#
# Usage: jit-bench/pgo_build.sh [output-binary]
#   LLVM_PROFDATA=/path/to/llvm-profdata  # must match rustc's LLVM major
#                                          # version (check `rustc -vV`)
# Profile data and intermediate target dirs go under target/pgo/ and are
# not committed. The final binary is copied to the output path
# (default: target/release/bs-pgo).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
OUT="${1:-$ROOT/target/release/bs-pgo}"
WORK="$ROOT/target/pgo"
DATA="$WORK/pgo-data"
mkdir -p "$DATA" "$(dirname "$OUT")"

if [ -z "${LLVM_PROFDATA:-}" ]; then
    for candidate in llvm-profdata llvm-profdata-23 llvm-profdata-22 llvm-profdata-21; do
        if command -v "$candidate" >/dev/null 2>&1; then
            LLVM_PROFDATA="$candidate"
            break
        fi
    done
fi
: "${LLVM_PROFDATA:?llvm-profdata not found; set LLVM_PROFDATA (must match rustc LLVM version)}"

echo "== profile-generate build =="
CARGO_TARGET_DIR="$WORK/gen-target" \
    RUSTFLAGS="-Cprofile-generate=$DATA" \
    cargo build --release -p brimstone --bin bs
GEN_BS="$WORK/gen-target/release/bs"

echo "== training (bench + realworld, interp + jit, 3 rounds) =="
rm -f "$DATA"/*.profraw
for _ in 1 2 3; do
    for args in "" "--jit"; do
        # shellcheck disable=SC2086
        LLVM_PROFILE_FILE="$DATA/train-%p.profraw" "$GEN_BS" $args jit-bench/bench.js >/dev/null
        # shellcheck disable=SC2086
        LLVM_PROFILE_FILE="$DATA/train-%p.profraw" "$GEN_BS" $args jit-bench/realworld.js >/dev/null
    done
done
# Startup path: empty script.
EMPTY="$(mktemp)"
trap 'rm -f "$EMPTY"' EXIT
for _ in $(seq 20); do
    LLVM_PROFILE_FILE="$DATA/train-%p.profraw" "$GEN_BS" "$EMPTY"
done

echo "== merging profile =="
"$LLVM_PROFDATA" merge -o "$WORK/merged.profdata" "$DATA"/*.profraw

echo "== profile-use build =="
CARGO_TARGET_DIR="$WORK/use-target" \
    RUSTFLAGS="-Cprofile-use=$WORK/merged.profdata -Cllvm-args=-pgo-warn-missing-function" \
    cargo build --release -p brimstone --bin bs
cp "$WORK/use-target/release/bs" "$OUT"
echo "PGO binary: $OUT"
