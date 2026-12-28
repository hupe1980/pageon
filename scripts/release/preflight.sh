#!/usr/bin/env bash
# Checks a release tag before anything is built (release.yml, job preflight).
#
#   scripts/release/preflight.sh v0.0.1
#
# The tag is `v<semver>`, equals the workspace version, points at a commit on origin/main, and
# passed CI there, and the version has CHANGELOG notes. Prints `version=` and `prerelease=` for $GITHUB_OUTPUT.
set -euo pipefail
tag="${1:?usage: preflight.sh <tag>}"
here="$(cd "$(dirname "$0")" && pwd)"
main="${PREFLIGHT_MAIN:-origin/main}"

semver='^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?$'
if ! [[ "$tag" =~ $semver ]]; then
  echo "preflight: $tag is not v<semver>" >&2
  exit 1
fi
version="${tag#v}"

workspace="$(cargo metadata --format-version 1 --no-deps --locked \
  | jq -r '.packages[] | select(.name == "pageon") | .version')"
if [ "$workspace" != "$version" ]; then
  echo "preflight: tag $tag but the workspace version is $workspace" >&2
  exit 1
fi
if ! grep -Eq '^[[:space:]]*version[.]workspace[[:space:]]*=[[:space:]]*true[[:space:]]*(#.*)?$' bindings/python/Cargo.toml; then
  echo "preflight: bindings/python must take the workspace version" >&2
  exit 1
fi
if [ "$(jq -r .version bindings/typescript/package.json)" != "$version" ]; then
  echo "preflight: bindings/typescript/package.json must have version $version" >&2
  exit 1
fi

if ! tagged="$(git rev-parse --verify --quiet "refs/tags/$tag^{commit}")"; then
  echo "preflight: missing local tag $tag" >&2
  exit 1
fi
if [ "$tagged" != "$(git rev-parse HEAD)" ]; then
  echo "preflight: $tag does not point to HEAD" >&2
  exit 1
fi
if ! git diff --quiet HEAD --; then
  echo "preflight: tracked files differ from $tag" >&2
  exit 1
fi
if ! git merge-base --is-ancestor "$tagged" "$main"; then
  echo "preflight: $tag is not on $main; release only from main" >&2
  exit 1
fi

# A tag does not run the tests: the commit must have passed CI on main.
passed="$(gh run list --workflow ci.yml --branch main --commit "$tagged" --status success --limit 1 --json databaseId --jq length)"
if [ "$passed" != 1 ]; then
  echo "preflight: CI has not passed on main for $tagged" >&2
  exit 1
fi

# The bundled trust roots follow Mozilla's distrust decisions only as current as these crates.
stale="$(cargo update --dry-run -p webpki-roots -p webpki-root-certs 2>&1 | grep -E 'Updating webpki-root' || true)"
if [ -n "$stale" ]; then
  echo "preflight: newer trust roots are published; run cargo update -p webpki-roots -p webpki-root-certs" >&2
  echo "$stale" >&2
  exit 1
fi

if ! "$here/changelog-section.sh" "$version" >/dev/null; then
  echo "preflight: CHANGELOG.md has no notes for $version" >&2
  exit 1
fi

prerelease=false
[[ "$version" == *-* ]] && prerelease=true
echo "version=$version"
echo "prerelease=$prerelease"
