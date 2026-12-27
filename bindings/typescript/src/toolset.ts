import type { Json } from "./pipe.ts";

/** The browser tools of Anthropic (`…_toolset_20260801`) and OpenAI (`computer`). */
export type ToolsetName = "browser_toolset_20260801" | "computer_toolset_20260801" | "computer";

/** Asked before a call that may write; `false` stops the turn there. */
export type Confirm = (member: string, input: Json) => boolean | Promise<boolean>;

/** The members that may change a page or send something. */
const WRITES = new Set([
  "navigate",
  "left_click",
  "right_click",
  "middle_click",
  "double_click",
  "triple_click",
  "left_click_drag",
  "left_mouse_down",
  "left_mouse_up",
  "type",
  "key",
  "hold_key",
  "form_input",
  "file_upload",
  "javascript_exec",
  "scroll",
]);

/**
 * A browser tool of a model vendor. Calls run in order, and the first failure stops the turn.
 *
 * ```ts
 * const tools = await browser.toolset("browser_toolset_20260801");
 * const reply = await client.messages.create({ ..., tools: [tools.definition], messages });
 * messages.push({ role: "assistant", content: reply.content });
 * messages.push({ role: "user", content: await tools.run(reply.content) });
 * ```
 */
export class Toolset {
  readonly name: ToolsetName;
  /** The tool to send with a request to the model. */
  readonly definition: any;
  readonly #flags: Json;
  readonly #send: (params: Json) => Promise<Json[]>;

  /** @internal */
  constructor(flags: Json & { toolset: ToolsetName }, definition: Json, send: (params: Json) => Promise<Json[]>) {
    this.name = flags.toolset;
    this.definition = definition;
    this.#flags = flags;
    this.#send = send;
  }

  /**
   * Runs the calls of this toolset in a response (its content or output) and returns their
   * results: the next user message for Anthropic, input items for OpenAI. For OpenAI `confirm`
   * is asked about calls with pending safety checks.
   */
  async run(blocks: readonly object[], options: { confirm?: Confirm } = {}): Promise<any[]> {
    const { confirm } = options;
    const items = blocks as readonly Json[];
    if (this.name === "computer") {
      const calls = items.filter((c) => c.type === "computer_call");
      const confirmed: string[] = [];
      for (const c of calls) {
        if (c.pending_safety_checks?.length && (await confirm?.("computer", c))) confirmed.push(c.call_id);
      }
      return this.#run(calls, confirmed);
    }
    const toolset = this.name.startsWith("browser") ? "browser" : "computer";
    const calls = items.filter((c) => c.type === "tool_use" && (c.toolset_name ?? toolset) === toolset);
    if (!confirm) return this.#run(calls, []);
    const results: Json[] = [];
    for (const [i, call] of calls.entries()) {
      if (WRITES.has(call.name) && !(await confirm(call.name, call.input ?? {}))) {
        return [...results, ...stopped(calls.slice(i), toolset, "Error: the user declined this action.")];
      }
      const out = await this.#run([call], []);
      results.push(...out);
      if (out[0]?.is_error) return [...results, ...stopped(calls.slice(i + 1), toolset)];
    }
    return results;
  }

  async #run(calls: Json[], confirmed: string[]): Promise<Json[]> {
    return calls.length === 0 ? [] : this.#send({ ...this.#flags, calls, confirmed });
  }
}

/** Results for the calls that a stopped turn does not run. */
function stopped(calls: Json[], toolset: string, first?: string): Json[] {
  const kind = toolset === "browser" ? "" : "computer ";
  const skipped = `Not executed: an earlier ${kind}action in this turn failed.`;
  return calls.map((call, i) => ({
    type: "tool_result",
    tool_use_id: call.id,
    toolset_name: toolset,
    content: [{ type: "text", text: i === 0 && first ? first : skipped }],
    is_error: true,
  }));
}
