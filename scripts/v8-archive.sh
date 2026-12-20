#!/usr/bin/env bash
# SHA-256 of the compressed rusty_v8 158.1.0 release archives.
set -eu
case "${1:-$(rustc -vV | sed -n 's/^host: //p')}" in
  aarch64-apple-darwin) digest=f122dc10a7007ed2f7473c3f99abef18d728f78b12bbc110ebf3254bd5d21985 ;;
  aarch64-unknown-linux-gnu) digest=cba08428385cbcd7f62e0ebd47646a65656372d6e762356f7212cb0d5dfafbe7 ;;
  x86_64-unknown-linux-gnu) digest=c5182b69b5530da17d086a99deb595509af439cc26cc3612713087ebd75b7894 ;;
  *) echo "No pinned V8 archive for this target" >&2; exit 1 ;;
esac
echo "RUSTY_V8_ARCHIVE_SHA256=$digest"
