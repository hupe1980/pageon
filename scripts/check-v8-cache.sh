#!/usr/bin/env bash
# A restored Cargo fingerprint may outlive the downloaded library. Let the
# pinned v8 build script recover incomplete or stale cache entries.
set -eu
lib=target/debug/build/gn_out/obj/librusty_v8
[[ -d target/debug ]] || exit 0
if [[ ! -s "$lib.a" ]] || ! grep -Fxq "archive-sha256 ${RUSTY_V8_ARCHIVE_SHA256:?}" "$lib.sum"; then
  cargo clean --package v8
fi
