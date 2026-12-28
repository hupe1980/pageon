#!/usr/bin/env bash
# Installs the packed npm packages in an empty project, without install scripts, and opens a page.
#
#   scripts/release/check-npm.sh DIR      # holds the tarballs of npm-main.sh and npm-platform.sh
set -euo pipefail
packed="$(cd "${1:?usage: check-npm.sh DIR}" && pwd)"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
cd "$dir"
unset PAGEON_BIN
npm init -y > /dev/null
platform="$(node -p '`pageon-${process.platform}-${process.arch}`')"
version="$(tar -xzOf "$packed"/pageon-[0-9]*.tgz package/package.json | jq -r .version)"
# The platforms are not on npm yet, so the one of this machine is installed by its file.
npm install --ignore-scripts --no-audit --no-fund --silent \
  "$packed/$platform-$version.tgz" "$packed/pageon-$version.tgz"
printf '<h1>Hello</h1><button>Go</button>' > page.html
cat > first.mjs <<'JS'
import { Browser } from "pageon";
await using browser = new Browser({ allowFiles: true });
const tab = await browser.open(new URL("page.html", import.meta.url).href);
if (!(await tab.observe()).includes('button e1 "Go"')) throw new Error("no button");
JS
node first.mjs
[ "$(npx pageon --version)" = "pageon $version" ]
echo "npm: $platform $version opens a page"
