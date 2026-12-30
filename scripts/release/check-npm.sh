#!/usr/bin/env bash
# Installs the packed npm packages in an empty project, as users do: by name from a registry (a
# local one that holds only them), without install scripts. Then opens a page.
#
#   scripts/release/check-npm.sh DIR      # holds the tarballs of npm-main.sh and npm-platform.sh
set -euo pipefail
packed="$(cd "${1:?usage: check-npm.sh DIR}" && pwd)"
dir="$(mktemp -d)"
trap '{ kill "${registry:-}" && wait "$registry"; } 2>/dev/null || true; rm -rf "$dir"' EXIT
cd "$dir"
unset PAGEON_BIN
cat > registry.mjs <<'JS'
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
const packed = process.argv[2];
const versions = {};
const server = createServer((request, response) => {
  const path = decodeURIComponent(request.url.slice(1));
  if (path === "pageon") {
    const latest = Object.keys(versions).find((version) => !version.includes("-"));
    response.setHeader("content-type", "application/json");
    response.end(JSON.stringify({ name: "pageon", "dist-tags": { latest }, versions }));
  } else if (/^pageon-[\w.-]+\.tgz$/.test(path)) response.end(readFileSync(`${packed}/${path}`));
  else response.writeHead(404).end("{}");
});
server.listen(0, "127.0.0.1", () => {
  const origin = `http://127.0.0.1:${server.address().port}`;
  for (const file of readdirSync(packed).filter((name) => name.endsWith(".tgz"))) {
    const manifest = JSON.parse(execFileSync("tar", ["-xzOf", `${packed}/${file}`, "package/package.json"]));
    const integrity = `sha512-${createHash("sha512").update(readFileSync(`${packed}/${file}`)).digest("base64")}`;
    versions[manifest.version] = { ...manifest, dist: { tarball: `${origin}/${file}`, integrity } };
  }
  writeFileSync("origin", origin);
});
JS
node registry.mjs "$packed" &
registry=$!
for _ in $(seq 100); do [ -s origin ] && break; sleep 0.1; done
mkdir app
cd app
npm init -y > /dev/null
npm install pageon --registry "$(cat ../origin)" --cache "$dir/cache" --ignore-scripts --no-audit --no-fund --silent
version="$(jq -r .version node_modules/pageon/package.json)"
# Only the browser of this machine comes with it.
[ "$(ls node_modules)" = "$(printf 'pageon\n%s' "$(node -p '`pageon-${process.platform}-${process.arch}`')")" ]
printf '<h1>Hello</h1><button>Go</button>' > page.html
cat > first.mjs <<'JS'
import { Browser } from "pageon";
await using browser = new Browser({ allowFiles: true });
const tab = await browser.open(new URL("page.html", import.meta.url).href);
if (!(await tab.observe()).includes('button e1 "Go"')) throw new Error("no button");
JS
node first.mjs
[ "$(npx pageon --version)" = "pageon $version" ]
echo "npm: pageon $version opens a page"
