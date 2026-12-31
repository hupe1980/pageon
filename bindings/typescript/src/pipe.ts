import { type ChildProcess, spawn } from "node:child_process";
import type { Socket } from "node:net";
import type { Readable, Writable } from "node:stream";
import { PageonError } from "./errors.ts";
import type { Desk } from "./handlers.ts";

export type Json = Record<string, any>;
/** Sees pageon's notifications during a call and answers its requests. */
export type Asked = (message: Json) => Json | undefined | Promise<Json | undefined>;

interface Call {
  resolve(result: Json): void;
  reject(error: unknown): void;
}

/** How long the browser may take to save its state and exit. */
const CLOSE_MS = 30_000;
const VIEWER_MS = 10_000;

/**
 * The JSON-RPC pipe to a `pageon mcp` process. Every reply goes to its call by id, so the reply
 * to a call that was given up reaches `late` and never another call.
 */
export class Pipe {
  viewerUrl: string | undefined;
  readonly #child: ChildProcess & { stdin: Writable; stdout: Readable; stderr: Readable };
  readonly #calls = new Map<number, Call>();
  readonly #late: (reply: Json) => void;
  readonly #said: string[] = [];
  readonly #quiet: boolean;
  readonly #ended: Promise<void>;
  #asked: Asked | undefined;
  readonly #desk: Desk;
  /** The handlers at work, by the id of the question. */
  readonly #asks = new Map<string, AbortController>();
  #gone: PageonError | undefined;
  #next = 0;
  #heard = () => {};

  constructor(command: string, args: string[], env: NodeJS.ProcessEnv, late: (reply: Json) => void, desk: Desk, quiet = false) {
    this.#late = late;
    this.#desk = desk;
    this.#quiet = quiet;
    // In a process group of its own: Ctrl+C interrupts the program, and the browser still
    // saves its state when the pipe closes.
    this.#child = spawn(command, args, { env, stdio: ["pipe", "pipe", "pipe"], detached: true });
    this.#ended = new Promise((resolve) => {
      this.#child.once("error", (e) => {
        this.#end(new PageonError(`pageon did not start: ${e.message}`));
        resolve();
      });
      this.#child.once("close", (status, signal) => {
        const said = this.#said.join("").trim();
        this.#end(new PageonError(`pageon exited with ${status ?? signal}${said && `: ${said}`}`));
        resolve();
      });
    });
    // A write into a closed pipe: the exit says why.
    this.#child.stdin.on("error", () => {});
    lines(this.#child.stdout, (line) => this.#read(line));
    lines(this.#child.stderr, (line) => this.#hear(`${line}\n`));
    this.#hold(false);
  }

  /** Sends a request and returns its result. Calls must not overlap. */
  async request(method: string, params: Json, asked?: Asked, signal?: AbortSignal): Promise<Json> {
    signal?.throwIfAborted();
    if (this.#gone) throw this.#gone;
    const id = ++this.#next;
    const giveUp = (error: unknown) => {
      const call = this.#calls.get(id);
      if (!call) return;
      this.#calls.delete(id);
      this.send({ method: "notifications/cancelled", params: { requestId: id } });
      call.reject(error);
    };
    const abort = () => giveUp(signal?.reason);
    signal?.addEventListener("abort", abort, { once: true });
    this.#hold(true);
    try {
      return await new Promise<Json>((resolve, reject) => {
        this.#calls.set(id, { resolve, reject });
        this.#asked = async (message) => {
          try {
            return await asked?.(message);
          } catch (error) {
            giveUp(error);
            return undefined;
          }
        };
        this.send({ id, method, params });
      });
    } finally {
      this.#asked = undefined;
      for (const ask of this.#asks.values()) ask.abort();
      this.#asks.clear();
      this.#hold(false);
      signal?.removeEventListener("abort", abort);
    }
  }

  send(message: Json): void {
    if (!this.#gone) this.#child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  }

  /** Waits until the browser has printed the address of its viewer. */
  async viewer(): Promise<void> {
    if (this.viewerUrl) return;
    this.#hold(true);
    let timer: NodeJS.Timeout | undefined;
    await Promise.race([
      this.#ended,
      new Promise<void>((resolve) => {
        this.#heard = resolve;
        timer = setTimeout(resolve, VIEWER_MS);
      }),
    ]);
    clearTimeout(timer);
    this.#hold(false);
  }

  /** Ends the session: the browser saves its state and exits. */
  async close(): Promise<void> {
    this.#hold(true);
    this.#child.stdin.end();
    const late = setTimeout(() => this.#child.kill("SIGKILL"), CLOSE_MS);
    await this.#ended;
    clearTimeout(late);
  }

  #read(line: string): void {
    const message: Json = JSON.parse(line);
    if (typeof message.method === "string") {
      void this.#answer(message);
      return;
    }
    const call = this.#calls.get(message.id);
    if (!call) {
      this.#late(message);
      return;
    }
    this.#calls.delete(message.id);
    if (message.error) call.reject(new PageonError(message.error.message ?? "pageon error"));
    else call.resolve(message.result);
  }

  async #answer(message: Json): Promise<void> {
    if (message.method === "notifications/cancelled") {
      this.#asks.get(message.params.requestId)?.abort();
      return;
    }
    if (message.method === "pageon/ask") {
      const ask = new AbortController();
      this.#asks.set(message.id, ask);
      const answer = await this.#desk.answer(message.params, ask.signal);
      this.#asks.delete(message.id);
      this.send({ id: message.id, ...answer });
      return;
    }
    const answer = await this.#asked?.(message);
    if (message.id !== undefined) this.send({ id: message.id, result: answer ?? { action: "decline" } });
  }

  /** Hands on pageon's stderr unless it is ignored; its last lines explain an exit. */
  #hear(line: string): void {
    if (line.startsWith("viewer: ")) {
      this.viewerUrl = line.slice("viewer: ".length).trim();
      this.#heard();
    }
    this.#said.push(line);
    if (this.#said.length > 20) this.#said.shift();
    if (!this.#quiet) process.stderr.write(line);
  }

  #end(error: PageonError): void {
    this.#gone ??= error;
    for (const call of this.#calls.values()) call.reject(this.#gone);
    this.#calls.clear();
  }

  /** The browser keeps the program alive only while a call runs. */
  #hold(on: boolean): void {
    const { stdin, stdout, stderr } = this.#child;
    for (const held of [this.#child, stdin, stdout, stderr] as (ChildProcess | Socket)[]) {
      if (on) held.ref();
      else held.unref();
    }
  }
}

/** Calls `each` for every line of `stream`, however it is cut. */
function lines(stream: Readable, each: (line: string) => void): void {
  let parts: Buffer[] = [];
  stream.on("data", (data: Buffer) => {
    let from = 0;
    for (let end = data.indexOf(10); end >= 0; end = data.indexOf(10, from)) {
      parts.push(data.subarray(from, end));
      const line = parts.length === 1 ? parts[0]! : Buffer.concat(parts);
      parts = [];
      from = end + 1;
      if (line.length > 0) each(line.toString("utf8"));
    }
    if (from < data.length) parts.push(data.subarray(from));
  });
  stream.on("end", () => {
    if (parts.length > 0) each(Buffer.concat(parts).toString("utf8"));
  });
}
