import type { CallOptions } from "./tab.ts";
import type { Json } from "./pipe.ts";

type Group = "core" | "all" | "read" | "act" | "recover" | "page" | "people" | "workflow" | "crawl";

/** Names of groups and tools, with commas: `"core"`, `"core,crawl"`, `"read,browser_click"`. */
export type ToolSet = Group | (string & {});

/** A tool that a model can call, for any SDK. */
export interface BrowserTool {
  readonly name: string;
  readonly description: string;
  /** The JSON Schema of the arguments. */
  readonly inputSchema: Json;
  /** Runs a call of the model and returns the text for it, also when the action failed. */
  execute(args: unknown, options?: CallOptions): Promise<string>;
}
