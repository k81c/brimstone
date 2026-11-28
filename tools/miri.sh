#!/usr/bin/env bash
# Run the Rust test suite under Miri.
#
# Miri is only available on nightly Rust, so it cannot use the toolchain pinned in
# rust-toolchain.toml (1.100.0). The nightly below is the single source of truth and is
# overridable with MIRI_NIGHTLY for local experiments.
#
# Usage:
#   ./tools/miri.sh -- rust::parser        # fast subset (CI)
#   ./tools/miri.sh -- rust::              # full engine tests (currently blocked)
#
# MIRIFLAGS from the environment takes precedence over the default in .cargo/config.toml.
set -euo pipefail

MIRI_NIGHTLY="${MIRI_NIGHTLY:-nightly-2026-11-18}"

if ! rustup run "$MIRI_NIGHTLY" cargo miri --version >/dev/null 2>&1; then
  rustup toolchain install "$MIRI_NIGHTLY" --profile minimal --component miri
fi

exec cargo "+$MIRI_NIGHTLY" miri test -p brimstone_tests --test tests "$@"
