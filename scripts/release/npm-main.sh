#!/usr/bin/env bash
# Packs the npm package `pageon` with the builds of its platforms (npm-platform.sh) as optional
# dependencies.
#
#   scripts/release/npm-main.sh OUT
#
# The repository does not list them: `npm ci` would fail for a version that is not out yet.
set -euo pipefail
out="${1:?usage: npm-main.sh OUT}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
cd "$(dirname "$0")/../../bindings/typescript"
npm run build --silent
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
cp -R bin dist README.md LICENSE-* "$dir/"
jq '.version as $v | del(.scripts, .devDependencies)
  | .optionalDependencies = (["darwin-arm64", "linux-x64", "linux-arm64"] | map({ ("pageon-" + .): "npm:pageon@\($v)-\(.)" }) | add)' \
  package.json > "$dir/package.json"
npm pack "$dir" --pack-destination "$out" --silent
