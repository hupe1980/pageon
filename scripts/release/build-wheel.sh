#!/usr/bin/env bash
# Build the Python extension beside the matching native CLI on the same host.
# Maturin discovers wheel data by the full extension module name.
set -euo pipefail
if [[ $# != 3 || ! -x "$1" || ( "$2" != dist && "$2" != dev ) ]]; then
  echo "usage: build-wheel.sh EXECUTABLE dev|dist OUTPUT_DIRECTORY" >&2
  exit 2
fi
bin=$1
profile=$2
out=$3
stage=bindings/python/pageon._native.data
mkdir "$stage"
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/scripts" "$stage/data/share/doc/pageon"
cp "$bin" "$stage/scripts/pageon"
cp THIRD_PARTY.md crates/pageon-layout/fonts/LICENSE "$stage/data/share/doc/pageon/"
# Older system Pythons make PyO3 drop abi3 and build an unusable cp310 wheel.
args=(--locked --interpreter python3.13 --manifest-path bindings/python/Cargo.toml --out "$out")
if [[ "$profile" = dist ]]; then
  args+=(--profile dist)
  if [[ -n "${TARGET:-}" ]]; then
    args+=(--target "$TARGET")
  fi
  if [[ "$(uname -s)" = Linux ]]; then
    # The binary is built on Ubuntu 22.04. A tag inferred only from the Python
    # extension could advertise compatibility with an older glibc.
    glibc=$(objdump -T "$bin" | grep -oE 'GLIBC_[0-9.]+' | sort -V | tail -1)
    [[ "$(printf '%s\n' "$glibc" GLIBC_2.35 | sort -V | tail -1)" = GLIBC_2.35 ]]
    args+=(--compatibility manylinux_2_35)
  fi
fi
maturin build "${args[@]}"
