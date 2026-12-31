import { stat, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join, parse } from "node:path";
import { ActionError, ExpectationError, type PageonError } from "./errors.ts";
import type { Json } from "./pipe.ts";
import type { Challenge, Download, Provenance, Receipt, Refusal } from "./types.ts";

/** What an action did. As a string it is the line for the agent. */
export class Outcome {
  readonly line: string;
  /** The page after the action, or what changed on it. */
  readonly observation: string;
  /** The step this action made: `tab.reset(step)` goes back to it. */
  readonly step: number | undefined;
  /** The address the action led to. */
  readonly navigated: string | undefined;
  /**
   * The action changed nothing on the page (no request, navigation, dialog, scroll or change of
   * the document; focus or hover may have moved). Do not report it as done.
   */
  readonly noEffect: boolean;
  /** Messages that were shown and gone again, at most three (page data). */
  readonly briefly: string[];
  /** The tab that a window of this action opened in (`"t2"`). This tab stays current. */
  readonly opened: string | undefined;
  /** The files that the action downloaded. */
  readonly downloads: Download[];
  /** The page closed its own tab, as a sign-in window does when it is done. */
  readonly closed: boolean;
  /** The site refused the agent on the page. */
  readonly refusal: Refusal | undefined;
  /** Challenge widgets (CAPTCHAs) on the page. pageon never operates one for the agent. */
  readonly challenge: Challenge[];
  /** What `plugins` and `on.page` say about the page that was opened, quoted. */
  readonly notes: string[];
  /** After `tab.takeover()`: whether the challenge is gone. */
  readonly challengeState: "cleared" | "still_present" | "refused" | undefined;
  /** What the action sent. */
  readonly receipt: Receipt | undefined;
  /** Why `tab.act` ended before its last step. */
  readonly stopped: string | undefined;
  /** The steps of `tab.act` that did not run. */
  readonly notRun: string[];
  /** The outcome as pageon sent it. */
  readonly data: Json;

  constructor(result: Json) {
    const content: Json = result.structuredContent ?? {};
    const text = textOf(result);
    const all = text.split("\n");
    const page = all.findIndex((l) => l.startsWith("@page") || l.startsWith("@diff"));
    const lines = all.slice(0, page < 0 ? undefined : page).filter((l) => l.trim() !== "");
    if (/^step \d+$/.test(lines.at(-1) ?? "")) lines.pop();
    const data: Json = content.outcome ?? {};
    this.line = lines.join("\n");
    this.observation = content.observation || text;
    this.step = content.step ?? undefined;
    this.navigated = data.navigated ?? undefined;
    this.noEffect = data.no_effect === true;
    this.briefly = data.briefly ?? [];
    this.opened = data.opened?.tab;
    this.downloads = data.downloads ?? [];
    this.closed = data.closed === true;
    this.refusal = content.refusal ?? data.refusal ?? undefined;
    this.challenge = data.challenge ?? [];
    this.notes = data.notes ?? [];
    this.challengeState = content.challenge?.state;
    this.receipt = content.receipt ?? undefined;
    this.stopped = content.run?.stopped ?? undefined;
    this.notRun = content.run?.not_run ?? [];
    this.data = data;
  }

  toString(): string {
    return this.line;
  }
}

/** What actions would do, tried on a copy of the page. As a string it is pageon's summary. */
export class Lookahead {
  readonly text: string;
  readonly outcomes: Json[];
  /** What you would see after them. */
  readonly observation: string | undefined;
  /** The request the copy was stopped at. It was not sent. */
  readonly pending: { method: string; url: string } | undefined;
  /** The first action that failed. */
  readonly error: Json | undefined;
  readonly ms: number;
  /** A resource that the copy needed was not there. */
  readonly unavailable: boolean;
  readonly timedOut: boolean;
  readonly liveReads: boolean;

  constructor(result: Json) {
    const d: Json = result.structuredContent ?? {};
    this.text = textOf(result);
    this.outcomes = d.outcomes ?? [];
    this.observation = d.observation ?? undefined;
    this.pending = d.pending ?? undefined;
    this.error = d.error ?? undefined;
    this.ms = d.ms ?? 0;
    this.unavailable = d.unavailable === true;
    this.timedOut = d.timed_out === true;
    this.liveReads = d.live_reads === true;
  }

  toString(): string {
    return this.text;
  }
}

/** A painted image. */
export class Screenshot {
  readonly data: Buffer;
  readonly mime: string;
  readonly width: number;
  readonly height: number;
  /** What the image costs a model, about. */
  readonly tokens: number;
  /** What the image does not show. */
  readonly notes: string[];
  /** With `marks`: a line for each labelled element. */
  readonly legend: string | undefined;
  /** With `ref`: where the pixels come from. */
  readonly provenance: Provenance | undefined;
  /** What it shows: x, y, width and height in viewport pixels. */
  readonly area: readonly [number, number, number, number];

  constructor(result: Json) {
    const image = result.content.find((c: Json) => c.type === "image");
    const s: Json = result.structuredContent ?? {};
    this.data = Buffer.from(image.data, "base64");
    this.mime = image.mimeType;
    this.width = s.width ?? 0;
    this.height = s.height ?? 0;
    this.tokens = s.tokens ?? 0;
    this.notes = s.notes ?? [];
    this.legend = s.legend ?? undefined;
    this.provenance = s.provenance ?? undefined;
    this.area = s.area;
  }

  /** The point `x, y` of this image as a target: `tab.click(shot.point(340, 120))`. */
  point(x: number, y: number): string {
    const [left, top, width, height] = this.area;
    return `${(left + (x * width) / this.width).toFixed(1)},${(top + (y * height) / this.height).toFixed(1)}`;
  }

  async save(path: string): Promise<void> {
    await writeFile(path, this.data);
  }
}

/**
 * Writes `data` to a new file only you can read: at `path`, or as `name` in the folder `path`,
 * numbered when that name is taken. Returns the path.
 */
export async function saveNew(name: string, data: Buffer, path: string): Promise<string> {
  const to = path === "~" || path.startsWith("~/") ? homedir() + path.slice(1) : path;
  const folder = await stat(to).then((s) => s.isDirectory(), () => false);
  const file = parse(name);
  for (let n = 0; ; n++) {
    const place = folder ? join(to, n ? `${file.name} (${n})${file.ext}` : name) : to;
    try {
      await writeFile(place, data, { flag: "wx", mode: 0o600 });
      return place;
    } catch (error) {
      if (!folder || (error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
    }
  }
}

export function textOf(result: Json): string {
  const blocks: Json[] = result.content ?? [];
  return blocks.map((c) => (c.type === "text" ? c.text : "")).join("");
}

export function errorOf(result: Json): PageonError {
  const content: Json = result.structuredContent ?? {};
  const checks = content.expectations ?? [];
  if (checks.some((c: Json) => !c.ok)) return new ExpectationError(textOf(result), checks, content.receipt);
  const e: Json = content.error ?? {};
  let message: string = e.message ?? textOf(result);
  // It names the tool, which is none of the caller's.
  if (e.kind === "bad_arguments") message = message.slice(message.indexOf(": ") + 2);
  return new ActionError(e.kind ?? "engine", message, e.guidance, content.receipt, content.sandbox_stop);
}
