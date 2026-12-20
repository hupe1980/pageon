#!/usr/bin/env bash
# A valid-looking but wrong checksum must fail even with a warm Cargo download cache.
set -eu
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
if RUSTY_V8_ARCHIVE_SHA256=$(printf '%064d' 0) cargo check --locked -p v8 --target-dir "$work/target" >"$work/build.log" 2>&1; then
  echo 'V8 accepted an invalid SHA-256' >&2
  exit 1
fi
if ! grep -F 'SHA-256 mismatch' "$work/build.log"; then
  cat "$work/build.log" >&2
  exit 1
fi
