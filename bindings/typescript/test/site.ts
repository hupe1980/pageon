import { createServer, type IncomingMessage } from "node:http";
import type { AddressInfo } from "node:net";
import { after } from "node:test";

const PAGES: Record<string, string> = {
  "/": `<title>Shop</title><h1>Lamps</h1>
    <article><h2>Desk lamp</h2><b class=price>1.299,00 €</b><a href=/lamp/1>More</a><button onclick="
      out.textContent='In your basket'">Buy</button></article>
    <article><h2>Floor lamp</h2><a href=/lamp/2>More</a></article>
    <p id=out></p><form action=/hello method=get><input name=who aria-label=Name><button>Send</button></form>
    <script type=application/ld+json>{"@type":"Product","offers":{"price":999}}</script>
    <link rel=alternate hreflang=de href=/de><button onclick="window.open('/lamp/2')">Window</button>
    <a href=/invoice>Invoice</a><button>Nothing</button><button onclick="alert(1);fetch('/save',{method:'POST',body:'x'})">Save</button>`,
  "/lamp/1": "<title>Desk lamp</title><h1>Desk lamp</h1>",
  "/again": "<p id=out></p><script>out.textContent = localStorage.been ? 'back again' : 'new here'; localStorage.been = 1</script>",
  "/lamp/2": "<title>Floor lamp</title><h1>Floor lamp – ünïcödé 灯</h1>",
};

/** A site on this machine for one test file. `/slow` answers late. */
export async function site(): Promise<{ origin: string; seen: string[] }> {
  const seen: string[] = [];
  const server = createServer((request: IncomingMessage, response) => {
    const url = new URL(request.url ?? "/", "http://site");
    seen.push(`${request.method} ${url.pathname}`);
    const send = (body: string, status = 200) =>
      response.writeHead(status, { "content-type": "text/html; charset=utf-8" }).end(body);
    if (url.pathname === "/slow") setTimeout(() => send("<title>Slow</title><h1>Slow</h1>"), 1500);
    else if (url.pathname === "/invoice")
      response
        .writeHead(200, {
          "content-type": "application/pdf",
          "content-disposition": "attachment; filename=invoice.pdf",
        })
        .end("%PDF one");
    else if (url.pathname === "/hello") send(`<h1>Hello ${url.searchParams.get("who")}</h1>`);
    else if (url.pathname === "/large") send(`<title>Large</title><p>${"灯 word ".repeat(200_000)}</p>`);
    else send(PAGES[url.pathname] ?? "<h1>Nothing here</h1>", url.pathname in PAGES ? 200 : 404);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  after(() => {
    server.closeAllConnections();
    server.close();
  });
  return { origin: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, seen };
}

/** The ref of the control that a line of the view with `name` has. */
export function ref(view: string, name: string): string {
  const line = view.split("\n").find((l) => l.includes(name));
  const found = line && / (e\d+)\b/.exec(line)?.[1];
  if (!found) throw new Error(`no ref for ${name} in\n${view}`);
  return found;
}
