#!/usr/bin/env bash
# Build one wheel for every supported CPython beside the matching native CLI, on the same host.
# The CLI is most of the wheel, so the three extension builds share it instead of making three
# wheels: `abi3` (3.11+), 3.14 free-threaded, and `abi3t` (3.15+ free-threaded).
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
mkdir -p "$stage/scripts" "$stage/data/share/doc/pageon" "$stage/platlib/pageon"
cp "$bin" "$stage/scripts/pageon"
cp THIRD_PARTY.md crates/pageon-layout/fonts/LICENSE "$stage/data/share/doc/pageon/"
args=(--locked --manifest-path bindings/python/Cargo.toml)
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
parts=$(mktemp -d)
trap 'rm -rf "$stage" "$parts"' EXIT
mv "$stage" "$parts/data"
for version in 3.14t 3.15t; do
  maturin build "${args[@]}" --interpreter "$(uv python find "$version")" --out "$parts/$version"
  unzip -q -j "$parts/$version"/*.whl 'pageon/_native.*.so' -d "$parts/data/platlib/pageon"
done
mv "$parts/data" "$stage"
# Older system Pythons make PyO3 drop abi3 and build an unusable cp310 wheel.
maturin build "${args[@]}" --interpreter "$(uv python find 3.13)" --out "$out"
wheel tags --remove --python-tag cp311.cp314.cp315 --abi-tag abi3.cp314t.abi3t "$out"/*.whl
