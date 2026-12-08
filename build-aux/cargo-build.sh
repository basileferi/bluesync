#!/bin/sh
# Builds the binary with Cargo and copies it where Meson expects it.
# Usage: cargo-build.sh CARGO BUILT_BINARY OUTPUT [CARGO_OPTIONS...]
set -eu

cargo="$1"
built="$2"
output="$3"
shift 3

"$cargo" build "$@"
cp "$built" "$output"
