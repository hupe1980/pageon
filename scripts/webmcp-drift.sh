#!/usr/bin/env bash
# Shows how the WebMCP draft moved since the commit webmcp.idl is pinned to: the commits to
# index.bs since the pin, then a diff of the pinned IDL against the IDL at the draft's head.
# Read-only. Exit 0: no drift. Exit 1: the draft's IDL changed (update webmcp.idl and SOURCE).
# Needs gh (authenticated) and cargo.
set -euo pipefail
cd "$(dirname "$0")/.."
repo=webmachinelearning/webmcp
pin=$(grep -o 'index.bs at commit [0-9a-f]*' crates/pageon-js/idl/SOURCE | awk '{print $4}')
[[ -n "$pin" ]] || { echo "no pinned commit in crates/pageon-js/idl/SOURCE" >&2; exit 2; }
head=$(gh api "repos/$repo/commits/main" --jq .sha)
echo "pinned $pin, draft head ${head:0:7}"
gh api "repos/$repo/compare/$pin...$head" \
  --jq '.commits[] | select(.files == null or ([.files[]?.filename] | index("index.bs"))) | "\(.sha[0:7]) \(.commit.message | split("\n")[0])"' || true
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
gh api "repos/$repo/contents/index.bs?ref=$head" -H 'Accept: application/vnd.github.raw' >"$dir/index.bs"
cargo run --quiet -p xtask -- webmcp-idl "$dir/index.bs" >"$dir/webmcp.idl"
if diff -u crates/pageon-js/idl/webmcp.idl "$dir/webmcp.idl"; then
  echo "no drift: the draft's IDL is the pinned IDL"
else
  exit 1
fi
