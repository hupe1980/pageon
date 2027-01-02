import { homedir } from "node:os";
import { inspect } from "node:util";
import type { Handlers } from "./handlers.ts";
import type { Json } from "./pipe.ts";
import type { Duration } from "./types.ts";

/**
 * A secret the agent types as `secret://name` and never sees, only into pages of `origin`.
 * Without `value` it is read from `PAGEON_SECRET_<NAME>`; with `totp` the value is the seed of
 * one-time codes. A value given here reaches the browser through its environment, never its
 * arguments.
 */
export interface SecretOptions {
  name: string;
  origin: string;
  value?: string;
  totp?: boolean;
}

/** A file the agent may upload as `name`, only to pages of `origins`. It never sees a path. */
export interface StagedFile {
  name: string;
  path: string;
  origins: string | string[];
}

/** Holds a secret so that printing or serialising it does not show the value. */
export class Secret {
  readonly name: string;
  readonly origin: string;
  readonly totp: boolean;
  readonly #value: string | undefined;

  constructor({ name, origin, value, totp = false }: SecretOptions) {
    this.name = name;
    this.origin = origin;
    this.totp = totp;
    this.#value = value;
  }

  /** The value, for the environment of the browser. */
  static reveal(secret: Secret): string | undefined {
    return secret.#value;
  }

  [inspect.custom](): string {
    return `Secret { name: ${inspect(this.name)}, origin: ${inspect(this.origin)} }`;
  }
}

/** What a browser is started with. Everything is optional. */
export interface BrowserOptions {
  /** An app on this machine: `"localhost:3000"`. Grants its origin and opens loopback. */
  local?: string;
  /** Origins the session may read and write. Unset: every site, reads only. `[]`: none. */
  origins?: string[];
  /** Origins the session may read only. */
  readOrigins?: string[];
  /** Origins whose writes are sent without asking anyone: your own test server. */
  allowWrites?: string[];
  /** Addresses in private networks: all, or only this machine's. */
  privateNetwork?: boolean | "loopback";
  /** Let `open()` read local files. */
  allowFiles?: boolean;
  secrets?: (Secret | SecretOptions)[];
  files?: StagedFile[];
  /** Hold every write until a person approves it in the viewer (`browser.viewerUrl`). */
  approve?: boolean;
  /**
   * Your own code for what happens: `{ handoff: ({ link }) => chat.send(link) }`. A handler that
   * wants some of its events only comes with a filter: `{ request: { types: ["image"], handler } }`.
   */
  on?: Handlers;
  /**
   * Where people reach the live view of a handoff. pageon listens on `port` of this computer; `url`
   * is the address of your proxy to it, and pages of `embed` may show the view in a frame.
   */
  live?: { port: number; url?: string; embed?: string | string[] };
  /** Serve the viewer: watch the steps in a browser. */
  ui?: boolean;
  /** A program that decides about each write. */
  guard?: string;
  /** Programs that turn a file type into Markdown: `{"audio/*": "./transcribe.sh"}`. */
  convert?: Record<string, string>;
  crossSiteWrites?: "allow" | "refuse";
  /** Filter lists (ad blockers use the same). */
  block?: string | string[];
  /** Folders of plugins, which handle requests, pages, actions and secrets or give tools. */
  plugins?: string | string[];
  dialogs?: "dismiss" | "accept";
  /** The size of the window (default 1280×720), e.g. `{ width: 390, height: 844 }` for a phone. */
  viewport?: { width: number; height: number };
  /** Tokens of an observation (default 4000). */
  budget?: number;
  detail?: "full" | "compact";
  /** How long a page or an action may take (default `"30s"`). */
  timeout?: Duration;
  maxBytes?: number;
  /** A Playwright `storageState` file to start with, and one to keep up to date after each action. */
  state?: string;
  saveState?: string;
  /** Keep what sites leave with the browser (sign-ins, a check a person passed) under this name. */
  remember?: string;
  /** A directory that keeps the state of this browser between runs. */
  stateDir?: string;
  signIns?: string | string[];
  passkeys?: string;
  /** Record every exchange to a file, or replay one without the network. */
  record?: string;
  replay?: string;
  profile?: "agent" | "chrome";
  platform?: "host" | "macos" | "windows" | "linux";
  identity?: string;
  signatureTag?: string;
  robots?: "respect" | "ignore";
  proxy?: string;
  /** A folder for the files that pages download. Without it they stay in memory (`tab.save()`). */
  downloads?: string;
  crawlDir?: string;
  crawlIdentity?: string;
  maxRequests?: number;
  maxPayloadBytes?: number;
  allowJavascriptExec?: boolean;
  /** `false` runs page code outside the sandbox. */
  sandbox?: boolean;
  /** Where messages of the browser go: to your stderr (default) or nowhere. An exit quotes them. */
  stderr?: "inherit" | "ignore";
  /** The pageon program. Default: `PAGEON_BIN`, the one installed with this package, then `PATH`. */
  binary?: string;
}

/** The origin of an app on this machine: `localhost:3000` or its URL. */
function localOrigin(target: string): string {
  const url = URL.parse(target.includes("://") ? target : `http://${target}`);
  const host = url?.hostname ?? "";
  const here =
    host === "localhost" ||
    host.endsWith(".localhost") ||
    host === "[::1]" ||
    /^127(\.\d{1,3}){3}$/.test(host);
  if (!url || !here || !["http:", "https:"].includes(url.protocol) || url.username || url.password) {
    throw new TypeError('local must name an app on this machine, such as "localhost:3000"');
  }
  return url.origin;
}

const path = (p: string): string => (p === "~" || p.startsWith("~/") ? homedir() + p.slice(1) : p);
const many = (paths: string | string[] = []): string[] => [paths].flat().map(path);

// Complete by its type. Node runs TypeScript without checking it.
const KNOWN: Record<keyof BrowserOptions, true> = {
  local: true, origins: true, readOrigins: true, allowWrites: true, privateNetwork: true, allowFiles: true,
  secrets: true, files: true, approve: true, on: true, live: true, ui: true, guard: true, convert: true, crossSiteWrites: true,
  block: true, plugins: true, dialogs: true, viewport: true, budget: true, detail: true, timeout: true,
  maxBytes: true, state: true, saveState: true, remember: true, stateDir: true, signIns: true, passkeys: true,
  record: true, replay: true, profile: true, platform: true, identity: true, signatureTag: true,
  robots: true, proxy: true, downloads: true, crawlDir: true, crawlIdentity: true, maxRequests: true,
  maxPayloadBytes: true, allowJavascriptExec: true, sandbox: true, stderr: true, binary: true,
};

/**
 * `args` with the options that a method did not take, so that pageon refuses a misspelt one
 * and names those there are.
 */
export function given(args: Json, options: object = {}): Json {
  const all = { ...args };
  for (const [name, value] of Object.entries(options)) {
    const key = name.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`);
    if (name !== "signal" && !(key in all)) all[key] = value;
  }
  return all;
}

/** The arguments and the environment of `pageon mcp`. */
export function startWith(options: BrowserOptions): { args: string[]; env: NodeJS.ProcessEnv } {
  for (const name of Object.keys(options)) {
    if (!Object.hasOwn(KNOWN, name)) throw new TypeError(`Browser has no option ${JSON.stringify(name)}`);
  }
  let { origins, privateNetwork = false } = options;
  const { readOrigins, allowWrites, sandbox = true } = options;
  if (!sandbox && (options.maxRequests !== undefined || options.maxPayloadBytes !== undefined)) {
    throw new TypeError("maxRequests and maxPayloadBytes need the sandbox");
  }
  if (options.replay !== undefined && (options.proxy !== undefined || options.stateDir !== undefined)) {
    throw new TypeError("proxy and stateDir have no effect on a replayed session");
  }
  if (options.local !== undefined) {
    if (privateNetwork) throw new TypeError("local already opens this machine's app: leave out privateNetwork");
    origins = [localOrigin(options.local), ...(origins ?? [])];
    privateNetwork = "loopback";
  }
  // Programs call every tool; --tools only trims what model clients see.
  const args = ["mcp", "--tools", "all"];
  const flags: [string, boolean | undefined][] = [
    ["--no-sandbox", !sandbox],
    ["--allow-files", options.allowFiles],
    ["--allow-javascript-exec", options.allowJavascriptExec],
    ["--ui", options.ui],
    ["--approve", options.approve],
    ["--deny-network", !origins?.length && !readOrigins?.length && !allowWrites?.length && !!(origins ?? readOrigins)],
  ];
  for (const [flag, on] of flags) if (on) args.push(flag);
  const file = (p: string | undefined) => (p === undefined ? undefined : path(p));
  const values: [string, string | number | undefined | string[]][] = [
    ["--budget", options.budget],
    ["--profile", options.profile],
    ["--dialogs", options.dialogs],
    ["--viewport", options.viewport && `${options.viewport.width}x${options.viewport.height}`],
    ["--detail", options.detail],
    ["--timeout", options.timeout],
    ["--max-bytes", options.maxBytes],
    ["--private-network", privateNetwork === true ? "allow" : privateNetwork || undefined],
    ["--max-requests", options.maxRequests],
    ["--max-payload-bytes", options.maxPayloadBytes],
    ["--platform", options.platform],
    ["--signature-tag", options.signatureTag],
    ["--proxy", options.proxy],
    ["--cross-site-writes", options.crossSiteWrites],
    ["--robots", options.robots],
    ["--guard", options.guard],
    ["--live-port", options.live?.port],
    ["--live-url", options.live?.url],
    ["--live-embed", [options.live?.embed ?? []].flat()],
    ["--state", file(options.state)],
    ["--save-state", file(options.saveState)],
    ["--remember", options.remember],
    ["--replay", file(options.replay)],
    ["--record", file(options.record)],
    ["--state-dir", file(options.stateDir)],
    ["--identity", file(options.identity)],
    ["--passkeys", file(options.passkeys)],
    ["--downloads", file(options.downloads)],
    ["--crawl-dir", file(options.crawlDir)],
    ["--crawl-identity", file(options.crawlIdentity)],
    ["--convert", Object.entries(options.convert ?? {}).map(([type, command]) => `${type}=${command}`)],
    ["--block", many(options.block)],
    ["--plugin", many(options.plugins)],
    ["--sign-in", many(options.signIns)],
    ["--origin", origins],
    ["--read-origin", readOrigins],
    ["--allow-writes", allowWrites],
    ["--file", (options.files ?? []).map((f) => `${f.name}@${[f.origins].flat().join(",")}=${path(f.path)}`)],
  ];
  // As one argument, so that a value that begins with a dash stays a value.
  for (const [flag, value] of values) for (const v of [value ?? []].flat()) args.push(`${flag}=${v}`);
  const env = { ...process.env };
  for (const given of options.secrets ?? []) {
    const secret = given instanceof Secret ? given : new Secret(given);
    args.push(`--secret=${secret.name}${secret.totp ? ":totp" : ""}@${secret.origin}`);
    const value = Secret.reveal(secret);
    if (value !== undefined) env[`PAGEON_SECRET_${secret.name.toUpperCase().replace(/[-.]/g, "_")}`] = value;
  }
  return { args, env };
}

/** `"10m"` as seconds. */
export function seconds(duration: Duration): number {
  const [, n, unit] = /^(\d+(?:\.\d+)?)([smh])$/.exec(duration) ?? [];
  if (!n || !unit) throw new TypeError(`${JSON.stringify(duration)} is no duration: write "30s", "10m" or "1h"`);
  return Math.round(Number(n) * { s: 1, m: 60, h: 3600 }[unit as "s" | "m" | "h"]);
}
