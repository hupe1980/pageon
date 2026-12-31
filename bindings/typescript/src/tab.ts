import type { Browser } from "./browser.ts";
import type { Extracted, Fields, Schema } from "./extract.ts";
import { given, seconds } from "./options.ts";
import type { Json } from "./pipe.ts";
import { Lookahead, Outcome, Screenshot, saveNew, textOf } from "./results.ts";
import type { Duration, PageData } from "./types.ts";

/** Gives a call up. It may still finish in the browser: observe the page before you go on. */
export interface CallOptions {
  signal?: AbortSignal;
}

export interface ActionOptions extends CallOptions {
  /** What must be true afterwards: `see "Thanks"`, `url /done`. */
  expect?: string | string[];
  /** The answer to a dialog that the action opens. */
  dialog?: string;
}

/** Runs a tool on a tab. Only `Browser` has one. */
export type Run = (tool: string, args: Json, options?: CallOptions, onUrl?: (url: string) => unknown) => Promise<Json>;

/** A page in its own tab. Actions return an `Outcome` or throw an `ActionError`. */
export class Tab {
  /** The handle (`t1`, `t2`, …), never used again in a session. */
  readonly id: string;
  readonly browser: Browser;
  /** What opening the page did. */
  opened: Outcome | undefined;
  readonly #run: Run;
  readonly #download: (handle: string, options?: CallOptions) => Promise<Json>;
  #observed = false;

  constructor(
    browser: Browser,
    id: string,
    run: Run,
    download: (handle: string, options?: CallOptions) => Promise<Json>,
  ) {
    this.browser = browser;
    this.id = id;
    this.#run = (tool, args, options, onUrl) => run(tool, given(args, options), options, onUrl);
    this.#download = download;
  }

  /** @internal */
  loaded(result: Json): this {
    this.opened = new Outcome(result);
    this.#observed = false;
    return this;
  }

  /** Closes the tab; the one used last before it becomes current. */
  async close(): Promise<void> {
    if (this.browser.tabs.includes(this)) await this.#run("browser_tabs", { action: "close", tab: this.id });
  }

  /**
   * The whole page on the first call, then what changed since (`full`: the whole page again).
   * `ref` reads one part of the page: a ref or a name.
   * `detail: "compact"` leaves text runs out of this and later views, `"full"` brings them back.
   */
  async observe(
    options: CallOptions & ({ full?: boolean; detail?: "full" | "compact"; ref?: never } | { ref: string }) = {},
  ): Promise<string> {
    if (options.ref !== undefined) return textOf(await this.#run("browser_observe", { ref: options.ref }, options));
    const { full = false, detail } = options;
    const text = textOf(await this.#run("browser_observe", { full: full || !this.#observed, detail }, options));
    this.#observed = true;
    return text;
  }

  /** Finds controls; `under` is a heading, exactly as it is written. */
  async find(query: string, options: CallOptions & { limit?: number; under?: string } = {}): Promise<string> {
    const { limit, under } = options;
    return textOf(await this.#run("browser_find", { query, limit, under }, options));
  }

  /**
   * Does up to 16 steps in one call, e.g. to fill a form: `['type e1 "Ada"', "select e2 Germany",
   * "click e3"]`. A failed step throws. A refused request, an invalid form or a new page ends the
   * run early: `outcome.stopped` says why, `outcome.notRun` what is left.
   */
  act(steps: string[], options?: Omit<ActionOptions, "dialog">): Promise<Outcome> {
    return this.#act("browser_act", { steps }, options);
  }

  /**
   * Clicks the element that `ref` names in the last observation (`e7`), or the one with that
   * name (`"Add to cart"`, `button "Pay"`).
   */
  click(ref: string, options?: ActionOptions): Promise<Outcome> {
    return this.#act("browser_click", { ref }, options);
  }

  /** Replaces the value of a field. `secret://name` types a secret that the agent never sees. */
  type(ref: string, text: string, options: ActionOptions & { submit?: boolean } = {}): Promise<Outcome> {
    return this.#act("browser_type", { ref, text, submit: options.submit }, options);
  }

  /** Puts staged files (`files` of the browser) or a download (`download:1`) into a file field. */
  upload(ref: string, names: string | string[], options?: Omit<ActionOptions, "dialog">): Promise<Outcome> {
    return this.#act("browser_upload", { ref, files: [names].flat() }, options);
  }

  /**
   * Writes a download of this tab (`download:1`, see `outcome.downloads`) to a new file and
   * returns its path. In a folder it keeps its own name, made safe.
   */
  async save(download: string, path = ".", options?: CallOptions): Promise<string> {
    const { name, data } = await this.#download(download, options);
    return saveNew(name, Buffer.from(data, "base64"), path);
  }

  /** Presses a key or a chord on the focused element: `Enter`, `Control+A`. */
  press(key: string, options?: ActionOptions): Promise<Outcome> {
    return this.#act("browser_press", { key }, options);
  }

  /**
   * Chooses options by label in a dropdown or a list, also one the page made itself; on any other
   * element, selects that text in it.
   */
  select(ref: string, values: string | string[], options?: ActionOptions): Promise<Outcome> {
    return this.#act("browser_select", { ref, values: [values].flat() }, options);
  }

  /** Pastes `text` into `ref`, or into the focused element. */
  paste(text: string, options: ActionOptions & { ref?: string } = {}): Promise<Outcome> {
    return this.#act("browser_paste", { text, ref: options.ref }, options);
  }

  /** Moves the pointer over `ref`, which may open a menu. */
  hover(ref: string, options?: Omit<ActionOptions, "dialog">): Promise<Outcome> {
    return this.#act("browser_hover", { ref }, options);
  }

  /** Drags `ref` onto `to`, a ref or a name such as `region "Done"`, as a person does. */
  drag(ref: string, to: string, options?: Omit<ActionOptions, "dialog">): Promise<Outcome> {
    return this.#act("browser_drag", { ref, to }, options);
  }

  /**
   * Scrolls the page, or the container `ref`, by a page or `pixels`. `ref` alone brings that
   * element into view; actions already do so with their target.
   */
  scroll(
    options: Omit<ActionOptions, "dialog"> & {
      direction?: "down" | "up" | "left" | "right";
      pixels?: number;
      ref?: string;
    } = {},
  ): Promise<Outcome> {
    const { pixels, ref } = options;
    const direction = options.direction ?? (ref === undefined || pixels !== undefined ? "down" : undefined);
    return this.#act("browser_scroll", { direction, pixels, ref }, options);
  }

  /** Lets the page run for `ms` milliseconds. */
  wait(ms: number, options?: Omit<ActionOptions, "dialog">): Promise<Outcome> {
    return this.#act("browser_wait", { ms }, options);
  }

  /** Goes back in the history of the tab. */
  back(options?: Omit<ActionOptions, "dialog">): Promise<Outcome> {
    return this.#act("browser_back", {}, options);
  }

  /** Goes forward in the history of the tab. */
  forward(options?: Omit<ActionOptions, "dialog">): Promise<Outcome> {
    return this.#act("browser_forward", {}, options);
  }

  /** Gives the window another size, as `resize(390, 844)` for the layout of a phone. */
  resize(width: number, height: number, options?: Omit<ActionOptions, "dialog">): Promise<Outcome> {
    return this.#act("browser_act", { steps: [`resize ${width}x${height}`] }, options);
  }

  /**
   * Goes back to an earlier step (unset: undoes the last one), exactly and without sending
   * anything again. Returns the observation there, with the refs of then.
   */
  async reset(step?: number, options?: CallOptions): Promise<string> {
    return textOf(await this.#run("browser_reset", { step }, options));
  }

  /** Tries actions (`click e5`, `type e3 "ada"`) on a copy of the page. Writes are held. */
  async lookahead(actions: string | string[], options?: CallOptions): Promise<Lookahead> {
    return new Lookahead(await this.#run("browser_lookahead", { actions: [actions].flat() }, options));
  }

  /**
   * Calls a tool that the page declares (WebMCP; a `tool "NAME"` line of the observation) and
   * returns its result (page data). `origin` says whose tool when two frames declare the name.
   */
  async callTool(
    name: string,
    args: Record<string, unknown> = {},
    options: CallOptions & { origin?: string; dialog?: string } = {},
  ): Promise<unknown> {
    const { origin, dialog } = options;
    const result = await this.#run("browser_call_tool", { name, arguments: args, origin, dialog }, options);
    const text = result.structuredContent?.outcome?.tool_result;
    if (typeof text !== "string") return null;
    try {
      return JSON.parse(text);
    } catch {
      return text; // cut at 32 KB: the text as it is
    }
  }

  /**
   * The main content as Markdown, in parts when it is longer than the browser's `budget`: the
   * last line of a part names the `from` of the next. A line at the end counts what it left out.
   */
  markdown(
    options: CallOptions & {
      /** Where the part begins. */
      from?: number;
      /** Add the addresses of links. */
      links?: boolean;
      /** Also navigation, header, footer and asides. */
      wholePage?: boolean;
      /** Also, after the mark `@hidden`, what the page holds but does not show. */
      hidden?: boolean;
    } = {},
  ): Promise<string> {
    const { from, links, wholePage, hidden } = options;
    return this.#view({ kind: "markdown", from, links, whole_page: wholePage, hidden }, options);
  }

  /** The text of the page, in parts as with `markdown`, or its requests, errors or console. */
  view(kind: "text", options?: CallOptions & { from?: number }): Promise<string>;
  view(kind: "requests" | "errors" | "console", options?: CallOptions): Promise<string>;
  view(kind: string, options: CallOptions & { from?: number } = {}): Promise<string> {
    return this.#view({ kind, from: options.from }, options);
  }

  /** What the page says about itself: metadata, structured data, its other languages. */
  async data(options?: CallOptions): Promise<PageData> {
    return (await this.#run("browser_view", { kind: "data" }, options)).structuredContent.data;
  }

  /**
   * Reads records without a model: with `items` one for each element it selects, without it one
   * of the page. The type of the records follows from the schema.
   *
   * ```ts
   * const lamps = await tab.extract({
   *   items: "article",
   *   fields: { name: "h2", price: { css: ".price", type: "number" }, buy: { css: "button", type: "ref" } },
   * });
   * lamps[0]?.price; // number | null | undefined
   * ```
   */
  async extract<const S extends { readonly items?: string; readonly fields: Fields }>(
    schema: S & Schema,
    options?: CallOptions,
  ): Promise<Extracted<S>> {
    return (await this.#run("browser_view", { kind: "data", schema }, options)).structuredContent.records;
  }

  /**
   * The page as an image. `marks` labels every visible control with its ref; `mask` paints over
   * frames of others and text that a person cannot read; `ref` takes one element, `region` the
   * box `[x0, y0, x1, y1]` in viewport pixels. `shot.point(x, y)` is what to click.
   */
  async screenshot(
    options: CallOptions & { format?: "png" | "jpeg"; marks?: boolean; mask?: boolean; scale?: number } & (
        | { ref?: string; region?: never; fullPage?: never }
        | { ref?: never; region: readonly [number, number, number, number]; fullPage?: never }
        | { ref?: never; region?: never; fullPage?: boolean }
      ) = {},
  ): Promise<Screenshot> {
    const { ref, region, marks, fullPage, mask, format, scale = 1 } = options;
    return new Screenshot(
      await this.#run(
        "browser_screenshot",
        { ref, region, marks, full_page: fullPage, mask, format, scale },
        options,
      ),
    );
  }

  /**
   * Hands the page to a person (a CAPTCHA, a login) and waits until they are done. A
   * handler for `handoff` gets the link of the live view; without one `onUrl` does, and unset, it is
   * printed to stderr. Throws an `ActionError`: `timeout` when nobody comes, `declined` when they
   * say no.
   */
  async takeover(
    reason: string,
    options: CallOptions & { timeout?: Duration; onUrl?: (url: string) => unknown } = {},
  ): Promise<Outcome> {
    const { timeout = "10m", onUrl, ...rest } = options;
    const show = onUrl ?? ((url) => console.error(`pageon needs you (${JSON.stringify(reason)}): open ${url}`));
    return new Outcome(
      await this.#run("browser_takeover", { reason, timeout_s: seconds(timeout) }, rest, show),
    );
  }

  /** The steps of this session as a workflow. Store it, then give it to `workflowRun`. */
  async workflowSave(options?: CallOptions): Promise<Json> {
    return (await this.#run("browser_workflow_save", {}, options)).structuredContent.workflow;
  }

  /** Runs a workflow. `status` of the report is `done`, or `drifted` with `stop` saying why. */
  async workflowRun(workflow: Json, params: Record<string, string> = {}, options?: CallOptions): Promise<Json> {
    return (await this.#run("browser_workflow_run", { workflow, params }, options)).structuredContent;
  }

  /** The steps of this session as a test for `@playwright/test`. */
  async playwrightTest(options?: CallOptions): Promise<string> {
    return (await this.#run("browser_workflow_save", { playwright: true }, options)).structuredContent.playwright;
  }

  async #view(args: Json, options?: CallOptions): Promise<string> {
    // The raw view: the text of the reply wraps it in marks for models.
    return (await this.#run("browser_view", args, options)).structuredContent.view;
  }

  async #act(tool: string, args: Json, options: ActionOptions = {}): Promise<Outcome> {
    const expect = options.expect === undefined ? undefined : [options.expect].flat();
    return new Outcome(await this.#run(tool, { ...args, expect, dialog: options.dialog }, options));
  }
}
