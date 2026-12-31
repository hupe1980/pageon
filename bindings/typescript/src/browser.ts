import { createRequire } from "node:module";
import { findBinary } from "./binary.ts";
import { ActionError, PageonError } from "./errors.ts";
import type { Schema } from "./extract.ts";
import { Desk } from "./handlers.ts";
import { type BrowserOptions, given, seconds, startWith } from "./options.ts";
import { type Json, Pipe } from "./pipe.ts";
import { errorOf, textOf } from "./results.ts";
import { type CallOptions, Tab } from "./tab.ts";
import type { BrowserTool, ToolSet } from "./tools.ts";
import { Toolset, type ToolsetName } from "./toolset.ts";
import type { CrawlSummary, Duration, FoundUrl, Permissions, Receipt, Usage } from "./types.ts";

const { version } = createRequire(import.meta.url)("../package.json") as { version: string };
const PROTOCOL = "2025-11-25";

export interface CrawlOptions extends CallOptions {
  limit?: number;
  depth?: number;
  /** At most `"1h"` (default `"10m"`). */
  time?: Duration;
  prefix?: string;
  exclude?: string[];
  scripts?: "auto" | "on" | "off";
  /** Visit the pages that match first, and order the index. */
  query?: string;
  /** Also save linked pages of other sites, one hop. */
  external?: boolean;
  /** Archive every exchange. */
  warc?: boolean;
  /** Add what pages hold but do not show. */
  hidden?: boolean;
  /** Write the records of every page to `data.jsonl`. */
  extract?: Schema;
  onProgress?: (progress: Json) => unknown;
}

/**
 * One browser session: a `pageon mcp` process that starts with its first use.
 *
 * ```ts
 * await using browser = new Browser();
 * const tab = await browser.open("https://example.com");
 * console.log(await tab.observe());
 * ```
 *
 * One call runs at a time; more wait for their turn. Callbacks run during a call and cannot
 * make one.
 */
export class Browser implements AsyncDisposable {
  readonly #command: string;
  readonly #args: string[];
  readonly #env: NodeJS.ProcessEnv;
  readonly #wantsViewer: boolean;
  readonly #quiet: boolean;
  readonly #desk: Desk;
  readonly #live: string;
  #pipe: Pipe | undefined;
  #started: Promise<Pipe> | undefined;
  #closed = false;
  #turn: Promise<unknown> = Promise.resolve();
  #tabs = new Map<string, Tab>();
  /** The tab that pageon acts on; not known after a call was given up. */
  #current: string | undefined;

  constructor(options: BrowserOptions = {}) {
    const { args, env } = startWith(options);
    this.#command = findBinary(options.binary);
    this.#desk = new Desk(options.on);
    this.#live = options.live?.url ? "http" : "http://127.0.0.1:";
    this.#args = [...args, ...this.#desk.arguments];
    this.#env = env;
    this.#wantsViewer = !!(options.ui || options.approve);
    this.#quiet = options.stderr === "ignore";
  }

  /** Starts the browser now instead of with the first call. */
  async start(): Promise<this> {
    await this.#start();
    return this;
  }

  /** Loads `url` in the current tab (the first one when none is open). */
  async open(url: string, options: CallOptions & { expect?: string | string[] } = {}): Promise<Tab> {
    const expect = options.expect === undefined ? undefined : [options.expect].flat();
    return this.#loaded(await this.#call("browser_open", given({ url, expect }, options), options));
  }

  /** Opens `url` in a new tab, at most 8; the others keep their pages. */
  async newTab(url: string, options?: CallOptions): Promise<Tab> {
    return this.#loaded(await this.#call("browser_tabs", given({ action: "new", url }, options), options));
  }

  /** The open tabs, in the order they were opened. */
  get tabs(): Tab[] {
    return [...this.#tabs.values()];
  }

  /** The address of the viewer, with `ui` or `approve`, once the browser has started. */
  get viewerUrl(): string | undefined {
    return this.#pipe?.viewerUrl;
  }

  /** What the session has used so far. */
  async usage(options?: CallOptions): Promise<Usage> {
    return (await this.#call("browser_tabs", { action: "usage" }, options)).structuredContent.usage;
  }

  /** What the session may reach, without the destinations. */
  async permissions(options?: CallOptions): Promise<Permissions> {
    return (await this.#call("browser_tabs", { action: "list" }, options)).structuredContent.permissions;
  }

  /** The writes of an action, one by one. Nothing is sent again. */
  async receipt(id: string, options?: CallOptions): Promise<Receipt> {
    return (await this.#call("browser_receipt", { id }, options)).structuredContent.receipt;
  }

  /**
   * Saves one site as Markdown files in the browser's `crawlDir`, politely: one request at a
   * time, and robots.txt applies unless the browser has `robots: "ignore"`. Another crawl of
   * the site reports what changed.
   */
  async crawl(url: string, options: CrawlOptions = {}): Promise<CrawlSummary> {
    const { signal: _, onProgress, time, ...rest } = options;
    const args = { url, ...rest, time_s: time && seconds(time) };
    return (await this.#call("browser_crawl", args, options, undefined, onProgress)).structuredContent.crawl;
  }

  /** The URLs of a site from its start page, `llms.txt` and sitemaps, without saving pages. */
  async map(
    url: string,
    options: CallOptions & { limit?: number; prefix?: string; query?: string } = {},
  ): Promise<FoundUrl[]> {
    const { limit, prefix, query } = options;
    const args = given({ url, map: true, limit: limit ?? 1000, prefix, query }, options);
    return (await this.#call("browser_crawl", args, options)).structuredContent.urls;
  }

  /**
   * The browser tool of a model vendor, run by this browser. Send `definition` as a tool and
   * give `run()` each response.
   */
  async toolset(name: ToolsetName, options: { console?: boolean; network?: boolean } = {}): Promise<Toolset> {
    const flags = { toolset: name, console: options.console ?? false, network: options.network ?? false };
    const definition = await this.#take(() => this.#request("pageon/toolset/definition", flags));
    const run = async (params: Json) => {
      const { results } = await this.#request("pageon/toolset/run", params);
      // Follow the tabs that the toolset opened or closed. The first one is not announced.
      for (const result of results as Json[]) {
        for (const block of Array.isArray(result.content) ? (result.content as Json[]) : []) {
          if (block.type !== "browser_state") continue;
          const tabs = block.tabs as Json[];
          this.#keep(tabs.map((t) => t.tab_id), tabs.find((t) => t.active)?.tab_id);
        }
      }
      // The results count, also of a session that ended.
      if (this.#tabs.size === 0) await this.#tool("browser_tabs", { action: "list" }).catch(() => {});
      return results;
    };
    return new Toolset(flags, definition, (params) => this.#take(() => run(params)));
  }

  /**
   * Tools for a model, whatever SDK runs it: a name, a description, the JSON Schema of the input
   * and `execute`. They act on the current tab. `core` reads and acts; name `"core,workflow"`,
   * `"read"`, `"all"` or single tools for another set. Screenshots are not among them: their
   * reply is an image (`tab.screenshot()`).
   *
   * ```ts
   * const tools = await browser.tools();
   * const reply = await tools.find((t) => t.name === "browser_open")!.execute({ url });
   * ```
   */
  async tools(set: ToolSet = "core", options: { onUrl?: (url: string) => unknown } = {}): Promise<BrowserTool[]> {
    const onUrl = options.onUrl ?? ((url) => console.error(`pageon needs you: open ${url}`));
    const { tools } = await this.#take(() => this.#request("pageon/tools", { set }));
    return (tools as Json[]).map(({ name, description, inputSchema }) => ({
      name,
      description,
      inputSchema,
      execute: (args, options) =>
        this.#take(async () => {
          const url = name === "browser_takeover" ? onUrl : undefined;
          const params: Json = { name, arguments: args ?? {} };
          if (url) params._meta = { progressToken: 1 };
          const result = await this.#request("tools/call", params, options, url);
          this.#track(result);
          return textOf(result);
        }, options?.signal),
    }));
  }

  /** Ends the session and saves its state. A call that still runs fails. */
  async close(): Promise<void> {
    this.#closed = true;
    await this.#pipe?.close();
  }

  [Symbol.asyncDispose](): Promise<void> {
    return this.close();
  }

  #start(): Promise<Pipe> {
    if (this.#closed) return Promise.reject(new PageonError("the browser is closed"));
    this.#started ??= this.#hello().catch(async (error: unknown) => {
      await this.close();
      throw error;
    });
    return this.#started;
  }

  async #hello(): Promise<Pipe> {
    const pipe = new Pipe(this.#command, this.#args, this.#env, (reply) => {
      // The answer to a call that was given up: only its tabs count.
      if (reply.result) this.#track(reply.result);
    }, this.#desk, this.#quiet);
    this.#pipe = pipe;
    const hello = await pipe.request("initialize", {
      protocolVersion: PROTOCOL,
      // The address of a takeover comes as a request of its own: for the person, never in a
      // tool result.
      capabilities: { elicitation: { url: {} } },
      clientInfo: { name: "pageon-typescript", version },
    });
    pipe.send({ method: "notifications/initialized" });
    if (this.#wantsViewer) await pipe.viewer();
    const remote = hello.serverInfo?.version;
    if (typeof remote === "string" && remote !== version) {
      process.emitWarning(`pageon ${version} for TypeScript runs the browser ${remote}: install matching versions`);
    }
    return pipe;
  }

  /** Runs `work` when every call before it is done, and not at all when `signal` fires before. */
  #take<T>(work: () => Promise<T>, signal?: AbortSignal): Promise<T> {
    if (signal?.aborted) return Promise.reject(signal.reason);
    let begun = false;
    const result = this.#turn.then(() => {
      signal?.throwIfAborted();
      begun = true;
      return work();
    });
    this.#turn = result.catch(() => {});
    if (!signal) return result;
    return new Promise((resolve, reject) => {
      // Once it runs, the pipe gives it up and tells the browser.
      const abort = () => begun || reject(signal.reason);
      signal.addEventListener("abort", abort, { once: true });
      result.then(resolve, reject).finally(() => signal.removeEventListener("abort", abort));
    });
  }

  async #request(
    method: string,
    params: Json,
    options?: CallOptions,
    onUrl?: (url: string) => unknown,
    onProgress?: (progress: Json) => unknown,
  ): Promise<Json> {
    const pipe = await this.#start();
    const asked = async (message: Json): Promise<Json | undefined> => {
      const about: Json = message.params ?? {};
      if (message.method === "notifications/progress") {
        await onProgress?.(about);
        // The address is pageon's, in a field of its own; the message may carry page text.
        if (this.#isLiveView(about._meta?.url)) await onUrl?.(about._meta.url);
      } else if (message.method === "elicitation/create" && about.mode === "url" && onUrl && this.#isLiveView(about.url)) {
        await onUrl(about.url);
        return { action: "accept" };
      }
      return undefined;
    };
    const current = this.#current;
    this.#current = undefined;
    const reply = await pipe.request(method, params, asked, options?.signal);
    this.#current = current;
    return reply;
  }

  #call(
    tool: string,
    args: Json,
    options?: CallOptions,
    tab?: string,
    onProgress?: (progress: Json) => unknown,
    onUrl?: (url: string) => unknown,
  ): Promise<Json> {
    return this.#take(async () => {
      if (tab !== undefined) await this.#select(tab, options);
      return this.#tool(tool, args, options, onUrl, onProgress);
    }, options?.signal);
  }

  async #select(tab: string, options?: CallOptions): Promise<void> {
    if (tab === this.#current) return;
    if (!this.#tabs.has(tab)) {
      throw new ActionError("unknown_tab", `tab ${tab} is closed`, "open one with browser.newTab(url)");
    }
    await this.#tool("browser_tabs", { action: "select", tab }, options);
  }

  async #tool(
    name: string,
    args: Json,
    options?: CallOptions,
    onUrl?: (url: string) => unknown,
    onProgress?: (progress: Json) => unknown,
  ): Promise<Json> {
    const params: Json = { name, arguments: args };
    if (onUrl || onProgress) params._meta = { progressToken: 1 };
    const result = await this.#request("tools/call", params, options, onUrl, onProgress);
    this.#track(result);
    if (result.isError) throw errorOf(result);
    return result;
  }

  #isLiveView(url: unknown): url is string {
    return typeof url === "string" && url.startsWith(this.#live);
  }

  /** Follows pageon's tabs: every reply names the current one, a list names them all. */
  #track(result: Json): void {
    const content: Json = result.structuredContent ?? {};
    if (content.tabs) {
      const tabs = content.tabs as Json[];
      this.#keep(tabs.map((t) => t.id), tabs.find((t) => t.current)?.id);
    }
    if (content.outcome?.closed && this.#current) this.#tabs.delete(this.#current);
    if (content.outcome?.opened?.tab) this.#tab(content.outcome.opened.tab);
    if (content.tab) {
      this.#tab(content.tab);
      this.#current = content.tab;
    }
  }

  #keep(ids: string[], current: string | undefined): void {
    const before = this.#tabs;
    this.#tabs = new Map(ids.map((id) => [id, before.get(id) ?? this.#newTab(id)]));
    this.#current = current;
  }

  #tab(id: string): Tab {
    const tab = this.#tabs.get(id) ?? this.#newTab(id);
    this.#tabs.set(id, tab);
    return tab;
  }

  #newTab(id: string): Tab {
    return new Tab(
      this,
      id,
      (tool, args, options, onUrl) => this.#call(tool, args, options, id, undefined, onUrl),
      (handle, options) =>
        this.#take(async () => {
          await this.#select(id, options);
          return this.#request("pageon/download", { handle }, options);
        }, options?.signal),
    );
  }

  #loaded(result: Json): Tab {
    return this.#tab(result.structuredContent.tab).loaded(result);
  }
}
