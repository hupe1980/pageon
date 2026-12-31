import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { chmod, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { after, test } from "node:test";
import { promisify } from "node:util";
import ts from "typescript";
import { findBinary } from "../src/binary.ts";

const PACKAGE = join(import.meta.dirname, "..");
const ROOT = join(PACKAGE, "../..");
const PAGES = ["README.md", "bindings/typescript/README.md", "site/content/_index.md", "site/content/docs/typescript.md", "site/content/docs/handlers.md"];

/** The part of the AI SDK that the guide uses. */
const AI = `declare module "ai" {
  export function jsonSchema(schema: object): object;
  export function dynamicTool(tool: {
    description?: string;
    inputSchema: object;
    execute: (input: unknown, options: { abortSignal?: AbortSignal | undefined }) => unknown;
  }): object;
}`;

/** What a block takes for granted when it imports nothing. */
const PRELUDE = `import { Browser } from "pageon";
declare const browser: Browser, model: string, messages: any[];
declare const client: { messages: { create(request: object): Promise<{ content: object[] }> } };
`;

const directory = await mkdtemp(join(tmpdir(), "pageon-ts-"));
after(() => rm(directory, { recursive: true }));
const blocks: { name: string; code: string }[] = [];
for (const page of PAGES) {
  const text = await readFile(join(ROOT, page), "utf8");
  for (const [i, [, code = ""]] of [...text.matchAll(/^```ts\n(.*?)^```/gms)].entries()) {
    blocks.push({ name: `${page} block ${i + 1}`, code });
  }
}

test("the types of every example are right", async () => {
  assert(blocks.length >= 5);
  const files = blocks.map(({ code }, i) => ({
    path: join(directory, `${i}.ts`),
    code: code.includes("import ") ? code : PRELUDE + code,
  }));
  for (const { path, code } of files) await writeFile(path, `${code}\nexport {};\n`);
  await writeFile(join(directory, "ai.d.ts"), AI);
  const { config } = ts.readConfigFile(join(PACKAGE, "tsconfig.json"), ts.sys.readFile);
  const { options } = ts.parseJsonConfigFileContent(config, ts.sys, PACKAGE);
  const program = ts.createProgram(
    [...files.map((f) => f.path), join(directory, "ai.d.ts")],
    {
      ...options,
      module: ts.ModuleKind.ESNext,
      moduleResolution: ts.ModuleResolutionKind.Bundler,
      noUnusedLocals: false,
      paths: { pageon: [join(PACKAGE, "src/index.ts")] },
      typeRoots: [join(PACKAGE, "node_modules/@types")],
    },
  );
  const errors = ts.getPreEmitDiagnostics(program).map((d) => {
    const at = blocks[Number(relative(directory, d.file?.fileName ?? "").replace(".ts", ""))];
    return `${at?.name}: ${ts.flattenDiagnosticMessageText(d.messageText, "\n")}`;
  });
  assert.deepEqual(errors, []);
});

test("the examples run as printed", async () => {
  const page = (url: string, body: string) => ({
    method: "GET",
    url,
    status: 200,
    headers: [["content-type", "text/html"]],
    body,
  });
  const lamp = (name: string, price: string) =>
    `<article><h2>${name}</h2><b class=price>${price}</b><button onclick="this.textContent='Added'">Add</button></article>`;
  const web = {
    version: 1,
    user_agent: "",
    exchanges: [
      page("https://example.com/", "<title>Example Domain</title><a href=https://iana.example/domains>Learn more</a>"),
      page("https://iana.example/domains", "<h1>Example Domains</h1>"),
      page("https://shop.example/lamps", lamp("Desk lamp", "EUR 39") + lamp("Floor lamp", "")),
    ],
    clock: Array(256).fill(1_800_000_000_000),
    random: Array(64).fill(1),
  };
  await writeFile(join(directory, "web.json"), JSON.stringify(web));
  // The browser of the examples is offline: this stands in for the binary.
  const offline = join(directory, "pageon");
  await writeFile(offline, `#!/bin/sh\nexec '${findBinary()}' "$@" --replay='${directory}/web.json'\n`);
  await chmod(offline, 0o755);
  // `import "pageon"` finds the sources: Node strips types outside of node_modules only.
  await writeFile(
    join(directory, "hook.mjs"),
    `import { registerHooks } from "node:module";
registerHooks({ resolve: (name, context, next) =>
  name === "pageon" ? { url: new URL("file://${PACKAGE}/src/index.ts").href, shortCircuit: true } : next(name, context) });`,
  );
  const run = async (i: number) => {
    const path = join(directory, `run${i}.ts`);
    await writeFile(path, blocks[i]!.code);
    const env = { ...process.env, PAGEON_BIN: offline };
    const args = ["--import", join(directory, "hook.mjs"), path];
    return (await promisify(execFile)(process.execPath, args, { env, timeout: 30_000 })).stdout;
  };
  const says = (text: string) => blocks.findIndex((b) => b.code.includes(text));
  const start = await run(blocks.findIndex((b) => b.name.includes("typescript.md")));
  assert(start.includes('link e1 "Learn more"') && start.includes("Example Domains"), start);
  const lamps = await run(says("shop.example/lamps"));
  assert(lamps.includes("Desk lamp 39.00") && lamps.includes("ok click") && lamps.includes("Floor lamp undefined"), lamps);
});
