import type { Check, Receipt, SandboxStop } from "./types.ts";

/** Any failure of pageon. */
export class PageonError extends Error {
  override name = "PageonError";
}

/**
 * An action failed. `message` is the text to show the agent; `kind` tells errors apart
 * (`stale_ref`, `ambiguous_ref`, `timeout`, …). Follow `guidance` before you go on, and never
 * repeat an `interrupted_drag` by yourself.
 */
export class ActionError extends PageonError {
  override name = "ActionError";
  readonly kind: string;
  readonly guidance: string;
  /** What the action sent before it failed. */
  readonly receipt: Receipt | undefined;
  /** Set when the session ended for good. */
  readonly sandboxStop: SandboxStop | undefined;

  constructor(kind: string, message: string, guidance = "", receipt?: Receipt, sandboxStop?: SandboxStop) {
    super(guidance ? `${message}\n${guidance}` : message);
    this.kind = kind;
    this.guidance = guidance;
    this.receipt = receipt;
    this.sandboxStop = sandboxStop;
  }
}

/** An action ran, but what it was expected to do did not happen. */
export class ExpectationError extends PageonError {
  override name = "ExpectationError";
  readonly checks: Check[];
  readonly receipt: Receipt | undefined;

  constructor(message: string, checks: Check[], receipt?: Receipt) {
    super(message);
    this.checks = checks;
    this.receipt = receipt;
  }
}
