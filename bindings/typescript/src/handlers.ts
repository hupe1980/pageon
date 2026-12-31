import type { Json } from "./pipe.ts";

type May<T> = T | void | Promise<T | void>;

/** A request that is about to leave: without cookies, and with handles in place of secrets. */
export interface RequestEvent {
  url: string;
  method: string;
  /** What for: `document`, `frame`, `script`, `image`, `fetch`, … */
  type: string;
  /** The site of the page that asks. */
  site: string;
}

/** A document that was opened. `title` and `text` are the page's words. */
export interface PageEvent {
  url: string;
  title: string;
  text: string;
}

/** What the agent is about to do. */
export interface ActionEvent {
  /** `click`, `type`, … */
  kind: string;
  /** All of it (`click e5`), with handles in place of secrets. */
  text: string;
  url: string;
  /** The line of the element, in the page's words. */
  target: string | null;
}

/** `secret://app/NAME` is about to be typed into a page of `origin`. */
export interface SecretEvent {
  name: string;
  origin: string;
}

/** Something needs a yes: a write that is held, or an action whose handler gave `{ ask: true }`. */
export interface ApproveEvent {
  /** For a person: pageon's words, with those of the page quoted. */
  question: string;
  url: string;
  /** Of a write. */
  method?: string;
  /** What a write sends, with handles in place of secrets. */
  sends?: { fields: [name: string, value: string][]; more: number; note: string | null };
  labels?: string[];
  action?: ActionEvent;
}

/** The agent needs a person. Whoever opens `link` sees the page and can use it. */
export interface HandoffEvent {
  /** In the agent's words, which may carry the page's. */
  reason: string;
  /** The makers of the captchas on the page. */
  challenges: string[];
  url: string;
  link: string;
}

/** What a handler gets, and what it may give. Nothing changes nothing. */
interface Events {
  request(request: RequestEvent): May<{ block: string } | { headers: Record<string, string> } | Response>;
  response(request: RequestEvent, response: Response): May<Response>;
  page(page: PageEvent): May<{ note: string }>;
  action(action: ActionEvent): May<{ deny: string } | { ask: true }>;
  secret(secret: SecretEvent): May<string | null>;
  /** Only `true` lets it go. */
  approve(what: ApproveEvent): May<boolean>;
  /** Without an answer the agent waits until the person presses Done. `signal`: it is over. */
  handoff(handoff: HandoffEvent, signal: AbortSignal): May<{ done: true } | { refuse: string }>;
}

/** Which of its events a handler is asked about; what is left out stands for all. */
export interface Filter {
  /** Address patterns: `https://*.example/*`. */
  urls?: string[];
  /** What a request is for: `image`, `fetch`, … */
  types?: string[];
  /** Of an answer: `text/html`, `image/*`. */
  contentTypes?: string[];
  /** `click`, `type`, … */
  actions?: string[];
}

type One<E extends keyof Events> = Events[E] | (Filter & { handler: Events[E] });

/** Your own code for what happens in a session. */
export type Handlers = { [E in keyof Events]?: One<E> | One<E>[] };

const EVENTS: Record<keyof Events, true> = {
  request: true, response: true, page: true, action: true, secret: true, approve: true, handoff: true,
};
const FILTERS: Record<keyof Filter, true> = { urls: true, types: true, contentTypes: true, actions: true };

/** An answer as the site gave it: also one that `Response` would not make. */
function responseOf(status: number, headers: [string, string][], body: string): Response {
  const legal = status >= 200 && status <= 599;
  const init = {
    status: legal ? status : 200,
    headers: headers.map(([name, text]): [string, string] => [name, text.replace(/[^\t\x20-\x7e\x80-\xff]/g, "?")]),
  };
  const response = new Response([204, 205, 304].includes(status) ? null : Buffer.from(body, "base64"), init);
  if (!legal) Object.defineProperty(response, "status", { value: status });
  return response;
}

/** The handlers of one browser, in the order in which pageon numbers them. */
export class Desk {
  readonly #all: { event: string; handler: (...args: any[]) => unknown }[] = [];
  readonly #told: Json[] = [];

  constructor(on: Handlers = {}) {
    for (const [event, given] of Object.entries(on)) {
      if (!Object.hasOwn(EVENTS, event)) {
        throw new TypeError(`no event ${JSON.stringify(event)}: there are ${Object.keys(EVENTS).join(", ")}`);
      }
      for (const one of [given].flat()) {
        const { handler, ...filter } = typeof one === "function" ? { handler: one } : one;
        if (typeof handler !== "function") {
          throw new TypeError(`on.${event}: give a function, or an object with one as "handler"`);
        }
        const unknown = Object.keys(filter).find((f) => !Object.hasOwn(FILTERS, f));
        if (unknown) throw new TypeError(`on.${event}: no filter ${JSON.stringify(unknown)}: there are ${Object.keys(FILTERS).join(", ")}`);
        this.#all.push({ event, handler });
        this.#told.push({ event, filter });
      }
    }
  }

  /** What the browser is started with. */
  get arguments(): string[] {
    return this.#told.length ? [`--handlers=${JSON.stringify(this.#told)}`] : [];
  }

  /** Calls the handler that pageon asks, and gives its answer. */
  async answer(params: Json, signal: AbortSignal): Promise<Json> {
    const { event, handler } = this.#all[params.handler]!;
    try {
      const args = [params.input];
      if (event === "response") {
        const { status, headers, body } = params.response;
        args.push(responseOf(status, headers, body));
      }
      if (event === "handoff") args.push(signal);
      const value = await handler(...args);
      if (!(value instanceof Response)) {
        JSON.stringify(value);
        return { result: { value: value ?? null } };
      }
      const body = Buffer.from(await value.arrayBuffer()).toString("base64");
      return { result: { response: { status: value.status, headers: [...value.headers], body } } };
    } catch (error) {
      // The agent reads why: the kind of the error only, as its words may hold a secret.
      if (!signal.aborted) console.error(error);
      const name = error instanceof Error ? error.name : "an error";
      return { error: { code: -32000, message: `it threw ${name}` } };
    }
  }
}
