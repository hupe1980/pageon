#!/usr/bin/env bash
# Packs the pageon binary of one platform as a version of the npm package `pageon`.
#
#   scripts/release/npm-platform.sh TARGET BINARY OUT
#
# Writes OUT/pageon-<version>-<os>-<cpu>.tgz. `pageon` names these versions as optional
# dependencies (npm-main.sh), so npm installs the one that fits, without an install script, and
# one package name holds everything.
set -euo pipefail
target="${1:?usage: npm-platform.sh TARGET BINARY OUT}" binary="${2:?BINARY}" out="${3:?OUT}"
root="$(cd "$(dirname "$0")/../.." && pwd)"
case "$target" in
  aarch64-apple-darwin) os=darwin cpu=arm64 libc=null ;;
  x86_64-unknown-linux-gnu) os=linux cpu=x64 libc='["glibc"]' ;;
  aarch64-unknown-linux-gnu) os=linux cpu=arm64 libc='["glibc"]' ;;
  *) echo "npm-platform: no package for $target" >&2; exit 1 ;;
esac
version="$(jq -r .version "$root/bindings/typescript/package.json")"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
mkdir -p "$dir/bin" "$out"
install -m 755 "$binary" "$dir/bin/pageon"
cp "$root"/LICENSE-* "$root/THIRD_PARTY.md" "$dir/"
cp "$root/crates/pageon-layout/fonts/LICENSE" "$dir/LICENSE-fonts"
echo "The pageon browser for $os $cpu. \`npm install pageon\` brings it." > "$dir/README.md"
jq -n --arg os "$os" --arg cpu "$cpu" --arg version "$version" --argjson libc "$libc" '{
  name: "pageon", version: "\($version)-\($os)-\($cpu)",
  description: "The pageon browser for \($os) \($cpu)",
  homepage: "https://hupe1980.github.io/pageon/",
  repository: { type: "git", url: "git+https://github.com/hupe1980/pageon.git" },
  license: "MIT OR Apache-2.0", os: [$os], cpu: [$cpu], libc: $libc, preferUnplugged: true
} | if .libc == null then del(.libc) else . end' > "$dir/package.json"
npm pack "$dir" --pack-destination "$out" --silent
