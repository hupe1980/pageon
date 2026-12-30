/** What a plugin gets: `export default (pageon) => { … }`. */
export interface Pageon {
  /** The values of the environment variables that `settings` in plugin.json names. */
  settings: Record<string, string>;

  /** Before a request leaves: block it, add headers, or answer it. */
  on(event: "request", handler: (request: PageRequest) => Maybe<{ block: string } | { headers: Record<string, string> } | Response>): void;
  on(event: "request", filter: NetworkFilter, handler: (request: PageRequest) => Maybe<{ block: string } | { headers: Record<string, string> } | Response>): void;

  /** The answer of the network: give another one in its place. */
  on(event: "response", handler: (request: PageRequest, response: Response) => Maybe<Response>): void;
  on(event: "response", filter: NetworkFilter & { contentTypes?: string[] }, handler: (request: PageRequest, response: Response) => Maybe<Response>): void;

  /** A page was opened: leave a note for the agent. */
  on(event: "page", handler: (page: Page) => Maybe<{ note: string }>): void;
  on(event: "page", filter: { urls?: string[] }, handler: (page: Page) => Maybe<{ note: string }>): void;

  /** The agent is about to act: refuse it. */
  on(event: "action", handler: (action: Action) => Maybe<{ deny: string }>): void;
  on(event: "action", filter: { urls?: string[]; actions?: string[] }, handler: (action: Action) => Maybe<{ deny: string }>): void;

  /** The agent types `secret://PLUGIN/NAME`: give its value for this origin. An `otpauth:` address stands for its current code. */
  on(event: "secret", handler: (secret: { name: string; origin: string }) => Maybe<string>): void;

  /** The session is over. */
  on(event: "end", handler: () => unknown): void;

  /** A tool for the agent, which calls it as PLUGIN_NAME. */
  tool(name: string, about: { description: string; inputSchema?: object }, handler: (input: any) => unknown): void;
}

export type Maybe<T> = T | null | undefined | void | Promise<T | null | undefined | void>;

export interface NetworkFilter {
  /** Addresses, such as `https://*.example.com/shop/*`. */
  urls?: string[];
  /** What a request is for: `document`, `frame`, `script`, `style`, `image`, `font`, `fetch`, `websocket`, … */
  types?: string[];
}

export interface PageRequest {
  /** The address, with `secret://NAME` in place of secrets. */
  url: string;
  method: string;
  type: string;
  /** The site of the page that asks; empty for a page that the agent opens. */
  site: string;
}

export interface Page {
  url: string;
  title: string;
  /** The main content as Markdown. */
  text: string;
}

export interface Action {
  /** Its first word, such as `click` or `type`. */
  kind: string;
  /** All of it, such as `click e5`. */
  text: string;
  url: string;
  /** The element's line in the agent's view, such as `e5 button "Pay now"`. */
  target: string | null;
}
