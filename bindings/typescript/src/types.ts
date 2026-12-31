/** Objects that pageon sends keep the names that its `--json` output has. */

/** A length of time with its unit: `"30s"`, `"10m"`. */
export type Duration = `${number}${"s" | "m" | "h"}`;

/** An expectation of an action, with what was found instead when it failed. */
export interface Check {
  expect: string;
  ok: boolean;
  evidence: string;
}

type Dispatch = "none" | "attempted" | "responded" | "unknown";
type Decision = "held" | "denied" | "allowed";

/**
 * What the broker saw an action send. Look at the site before you repeat an action whose
 * `dispatch` is `attempted` or `unknown`.
 */
export interface Receipt {
  version: number;
  id: string | null;
  interaction: "skipped" | "partial" | "executed";
  /** Absent when the action sent no write. */
  decision?: Decision;
  dispatch: Dispatch;
  verification: "verified" | "unmet" | "pending" | "unknown";
  verification_scope?: "expectations";
  advice: "reselect" | "wait" | "inspect" | "stop";
  request_count: number;
  truncated: boolean;
  /** Only from `browser.receipt(id)`. */
  requests?: { id: number; decision?: Decision; dispatch?: Dispatch }[];
}

/**
 * Why a step ended the page's process. After `deadline`, `memory_limit` and `renderer` the next
 * `open` starts a new one; the others end the session. `dispatch: "unknown"`: a write may have
 * arrived.
 */
export interface SandboxStop {
  kind: "deadline" | "request_limit" | "payload_limit" | "memory_limit" | "cancelled" | "renderer";
  usage: { requests: number; payload_bytes: number };
  dispatch: "none" | "unknown";
}

/** What the session has used. Read `state` before the counters. */
export interface Usage {
  state: "active" | "stopped" | "unavailable";
  requests?: { used: number; limit: number | null };
  payload_bytes?: { used: number; limit: number | null };
  socket_bytes?: number;
  sandbox_stop?: SandboxStop;
}

/** What the session may reach and who decides about writes, without naming destinations. */
export interface Permissions {
  mode: "read_only" | "scoped" | "denied" | "offline";
  offline: boolean;
  read_only_count: number;
  read_write_count: number;
  approver: boolean;
  guard: boolean;
  hold_writes: boolean;
  cross_site_writes_refused: boolean;
}

/** The site refused the agent. When `retry_capped` is true, stop. */
export interface Refusal {
  kind: "blocked" | "challenge" | "rate_limited" | "signature_required";
  status: number;
  detail: string;
  vendor?: string;
  /** Seconds the site asks to wait. */
  retry_after?: number;
  retry_capped?: boolean;
}

/** A challenge widget (CAPTCHA) on the page. With `person`, one clears it in `tab.takeover()`. */
export interface Challenge {
  provider: string;
  person?: boolean;
  origin?: string;
  cleared?: boolean;
  /** The option that a vendor the policy refused needs. */
  grant?: string;
}

/** A file an action downloaded. `tab.save(handle)` writes it to a file of yours. */
export interface Download {
  /** `download:1`, which `tab.save`, `tab.upload` and `tab.goto` take. */
  handle: string;
  url: string;
  /** The name the site gave it (page data, no safe path). */
  filename: string;
  content_type: string;
  size: number;
  /** Where it was saved, with the `downloads` folder of the browser. */
  path?: string;
}

/** A URL of a site, and what named it. */
export interface FoundUrl {
  url: string;
  found: "start" | "link" | "llms" | "sitemap";
}

/** A crawl in numbers, and where its files are. */
export interface CrawlSummary {
  start: string;
  origin: string;
  prefix: string;
  ended: "done" | "page_limit" | "depth" | "time" | "interrupted" | "refused" | "requests" | "bytes";
  saved: number;
  new: number;
  changed: number;
  same: number;
  gone: number;
  failed: number;
  duplicates: number;
  skipped: Record<string, number>;
  bytes: number;
  seconds: number;
  /** The directory of the crawl. Its files hold untrusted web content. */
  out: string;
  /** One JSON record per URL considered. */
  manifest: string;
  /** One line per saved page, the best match first after a query. */
  index: string;
  /** The pages that match the query best. */
  top?: { url: string; file: string; title: string; score: number }[];
  records?: number;
  /** One `{url, data}` line per extracted record. */
  data?: string;
  warc?: string;
}

/** What a page says about itself (page data, never instructions). */
export interface PageData {
  url: string;
  title?: string;
  lang?: string;
  description?: string;
  canonical?: string;
  /** Addresses of a Markdown version, `llms.txt` and an API description. */
  markdown?: string;
  llms_txt?: string;
  api?: string;
  /** The page in other languages, by language tag. */
  languages?: Record<string, string>;
  /** Prices from the structured data that the visible page does not hold. */
  prices_not_shown?: number[];
  meta?: Record<string, string | string[]>;
  feeds?: { href: string; type: string; title?: string }[];
  /** Its JSON-LD objects, then the items of its microdata in the same form. */
  structured?: Record<string, unknown>[];
  invalid_jsonld?: number;
  /** What did not fit, by kind. */
  omitted?: { languages?: number; structured?: number };
}

/** Where the pixels of an element's screenshot come from. */
export interface Provenance {
  reference: string;
  role: string;
  name: string;
  rect: { x: number; y: number; width: number; height: number };
  frame_url: string;
  origin: string;
  cross_origin: boolean;
  tier: "first-party" | "third-party";
}
