+++
title = "pageon – headless browser for AI agents, in Rust"
description = "pageon is a headless browser for AI agents, in Rust: compact page views, verified actions, offline replay. Use it over MCP, CLI, Python or TypeScript."
template = "index.html"

[extra]
lead = "pageon runs JavaScript in a sandbox without Chromium. Your agent gets a compact list of controls, acts by reference and sees what changed."

works_with = ["Claude Code", "Claude Desktop", "Cursor", "MCP over stdio", "Python", "TypeScript", "Puppeteer", "Playwright", "WebDriver BiDi", "BrowserGym"]

why_title = "What can an agent do with pageon?"
why_lead = "Find controls, verify actions and replay sessions with the same browser engine."

safety_lead = "Restrict where an agent can browse, bind credentials to a site and require approval for writes."

safety = [
  "The **sandbox** blocks direct network connections and file writes.",
  "The **broker** checks requests against your origin policy.",
  "Use **secret handles** for passwords and scope them to the intended origin.",
  "Use the **viewer** to review proposed writes or take over a tab.",
]

[[extra.features]]
icon = "M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0Zm-2 5 6 6"
title = "Compact page views"
text = "Find controls by name or heading, down to the bars of an SVG chart. Read articles in Markdown, or take a screenshot with labeled controls."
link = "@/docs/views.md"

[[extra.features]]
icon = "M14 2 4 14h7l-1 8 10-12h-7Z"
title = "Action results"
text = "A click checks visibility and reports navigation, dialogs and requests. Add an expectation to verify the result, or send up to 16 steps in one call."
link = "@/docs/actions.md"

[[extra.features]]
icon = "M12 2 4 5v6q0 7 8 11 8-4 8-11V5Zm-4 10 3 3 5-6"
title = "Sandboxed pages"
text = "The broker checks requests outside the page process. Set allowed origins and pass credentials by handle."
link = "@/docs/security.md"

[[extra.features]]
icon = "M3 5v6h6M3 11a9 9 0 1 1 2 7M12 7v5l4 2"
title = "Replay and lookahead"
text = "Replay recorded responses or preview actions on an offline copy of the page. Writes stay pending."
link = "@/docs/replay.md"

[[extra.features]]
icon = "M3 3h7v6H3zM14 15h7v6h-7zM6 9v6q0 3 3 3h5"
title = "Workflows and WebMCP"
text = "Rerun a solved task without a model, or call a tool the page declares."
link = "@/docs/workflows.md"

[[extra.features]]
icon = "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM2 12h20M12 2q-8 10 0 20 8-10 0-20Z"
title = "Web applications"
text = "Use forms, tabs, file uploads, drag and drop, WebSockets and server-sent events. Check the platform guide for limits."
link = "@/docs/platform.md"

[[extra.features]]
icon = "M4 4h16v16H4zM8 8h8M8 12h8M8 16h5"
title = "Site crawls"
text = "Save a site's docs as Markdown files for an agent, most relevant pages first. It respects robots.txt by default, and `--warc` keeps a web archive."
link = "@/docs/crawl.md"

[[extra.features]]
icon = "M6 2h9l5 5v15H6zM14 2v6h6M9 13h8M9 17h6"
title = "PDFs and Word documents"
text = "Read PDFs and `.docx` files as pages, with headings, lists, tables and links in reading order. Tagged and two-column PDFs included."
link = "@/docs/documents.md"

[[extra.features]]
icon = "M4 6h16M4 12h16M4 18h10M18 16l2 2 3-4"
title = "Structured extraction"
text = "Turn product lists and search results into typed JSON with CSS selectors, no model call per page. Each record keeps refs to act on."
link = "@/docs/extract.md"

[[extra.features]]
icon = "M14 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0ZM2 21q0-7 9-7m2 3 3 3 6-7"
title = "Human approval"
text = "Review a write before sending it, or take over a live tab for login and verification."
link = "@/docs/viewer.md"

[[extra.features]]
icon = "M9 3v5M15 3v5M6 8h12v4a6 6 0 0 1-12 0ZM12 18v4"
title = "Plugins"
text = "Handle requests, pages, actions and secrets in a folder of JavaScript, or give the agent tools of your own."
link = "@/docs/plugins.md"

[[extra.features]]
icon = "m8 6-6 6 6 6M16 6l6 6-6 6M14 4l-4 16"
title = "Your own code"
text = "Hand CAPTCHAs to your people, approve writes and give secrets with functions in Python, TypeScript or Rust."
link = "@/docs/handlers.md"

[[extra.features]]
icon = "M8 5H4v16h16V5h-4M8 3h8v4H8zm0 11 3 3 5-6"
title = "Site audits"
text = "Find unnamed controls and covered targets. Set a minimum audit score in CI with `--fail-under`."
link = "@/docs/audit.md"

[[extra.features]]
icon = "M3 4h18v16H3zm4 5 3 3-3 3m6 0h4"
title = "Browser interfaces"
text = "Connect through MCP, CDP or WebDriver BiDi. Use the same engine from Rust, Python, TypeScript and the shell."
link = "@/docs/mcp.md"

[[extra.connect]]
name = "MCP"
text = "Add pageon to Claude Code. With Node 24 or newer there is nothing to install first."
link = "@/docs/mcp.md"
code = '''
```sh
claude mcp add pageon -- npx -y pageon mcp
```
'''

[[extra.connect]]
name = "CLI"
text = "From the repository root, search 1,000 products offline. The initial view omits Product 777. `find` returns its link and Add to cart button first."
link = "@/docs/views.md"
code = '''
```sh
pageon -s catalog open ./bench/fixtures/pages/long-list.html --allow-files
pageon -s catalog find "Product 777"
pageon -s catalog close
```
'''

[[extra.connect]]
name = "Python"
text = "From the repository root, open the offline checkout and select Express shipping."
link = "@/docs/python.md"
code = '''
```python
from pageon import Browser

with Browser(allow_files=True) as browser:
    tab = browser.open("./bench/fixtures/pages/checkout.html")
    print(tab.opened.observation)
    print(tab.click("e7").observation)
```
'''

[[extra.connect]]
name = "TypeScript"
text = "npm install pageon brings the browser. The types of extracted records follow from the schema."
link = "@/docs/typescript.md"
code = '''
```ts
import { Browser } from "pageon";

await using browser = new Browser();
const tab = await browser.open("https://example.com");
const { title } = await tab.extract({ fields: { title: "h1" } }); // string | null
```
'''

[[extra.connect]]
name = "Puppeteer & Playwright"
text = "`pageon cdp` is a DevTools endpoint for Puppeteer and Playwright. Check the supported methods before migrating a test suite."
link = "@/docs/cdp.md"
code = '''
```js
// pageon cdp prints its ws:// URLs (with a per-run secret); connect to them
const browser = await puppeteer.connect({ browserWSEndpoint: cdpUrl });
const pw = await chromium.connectOverCDP(cdpUrl);
```
'''

[[extra.connect]]
name = "WebDriver BiDi"
text = "Connect a BiDi client to the `/session/…` URL printed by `pageon cdp`. Use `pageon:observe` and `pageon:act` for the agent view."
link = "@/docs/bidi.md"
code = '''
```js
// the printed ws://127.0.0.1:9222/session/<secret> URL
const browser = await puppeteer.connect({ browserWSEndpoint: bidiUrl, protocol: 'webDriverBiDi' });
```
'''

[[extra.connect]]
name = "Rust"
text = "Run this example from the repository root with the trusted checkout fixture. Session runs in process."
link = "@/docs/rust.md"
code = '''
```rust
use pageon::{Live, LoadOptions, Session};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let session = Session::new(Live::default());
    let mut tab = session.open("./bench/fixtures/pages/checkout.html", LoadOptions::default())?;
    println!("{}", tab.observe());
    println!("{}", tab.act("click e7".parse()?)?);
    Ok(())
}
```
'''

[[extra.faq]]
q = "What is pageon?"
a = "pageon is an open-source headless browser engine written in Rust for AI agents. It runs JavaScript with V8 and supplies its own DOM, layout and accessibility views without Chromium."

[[extra.faq]]
q = "Do I need Chrome or Chromium to run pageon?"
a = "No. pageon is one binary with its own browser engine. It downloads no browser."

[[extra.faq]]
q = "How do I install pageon?"
a = "Run brew install hupe1980/tap/pageon, pip install pageon or npm install pageon. Each brings the browser. pageon runs on Linux and on macOS 13 or later with Apple silicon."

[[extra.faq]]
q = "How is pageon different from Playwright MCP?"
a = "Playwright MCP controls a browser such as Chrome. pageon is the browser: its own Rust engine with an MCP server, compact page views, action receipts, approvals and offline replay. Choose Chrome when you need exact Chrome behavior."

[[extra.faq]]
q = "How do I connect an agent?"
a = "Configure your MCP client to launch pageon mcp over stdio. In Python, use pageon.Browser; in TypeScript, import Browser from the npm package pageon. In a shell, start with pageon open URL."

[[extra.faq]]
q = "How do I check whether a click worked?"
a = "Read the changes in the action result. For a form submission, check the request status and look for the expected confirmation on the page before retrying."

[[extra.faq]]
q = "Can an agent test my app on localhost?"
a = "Yes. pageon open localhost:3000 --local, or pageon mcp --local localhost:3000 for an MCP client. The agent reads the app and reaches no other private address. Add --approve to confirm each form it submits."

[[extra.faq]]
q = "Does the agent see closed menus and hidden text?"
a = "Yes. The view names what a closed menu holds, and find looks into it. Markdown reads accordions and closed sections in place, marked as collapsed, and its last line counts what it left out. Other hidden text comes only on request, after a mark."

[[extra.faq]]
q = "Can an agent use \"Sign in with …\" buttons?"
a = "Yes. The login window opens as a tab. The agent fills it in with secret handles, or a person takes over for a second factor. When the window closes, the page that opened it is signed in."

[[extra.faq]]
q = "Can I run Playwright tests with pageon?"
a = "Playwright can connect to pageon over the Chrome DevTools Protocol (CDP). pageon supports a subset of CDP, so check the methods your tests use before switching."

[[extra.faq]]
q = "Can pageon crawl a website into Markdown for an LLM?"
a = "Yes. pageon crawl URL saves one site as Markdown files with an index and a manifest. Add --query to save the most relevant pages first. It respects robots.txt by default and paces its requests."

[[extra.faq]]
q = "Can pageon extract structured data without an LLM?"
a = "Yes. pageon extract takes a schema of CSS selectors and returns typed JSON records (text, number, URL or a clickable ref) for every visible item. view data returns the page's metadata, JSON-LD and microdata. crawl --extract does the same for every page of a site."

[[extra.faq]]
q = "Can I extend pageon with plugins?"
a = "Yes. A plugin is a folder with a plugin.json and JavaScript. It can block or answer requests, add notes to pages, refuse actions, supply secrets and give the agent tools. pageon plugin new creates one, and pageon mcp --plugin DIR uses it."

[[extra.faq]]
q = "Can an agent log in with my password manager?"
a = "Yes, through a plugin that asks your vault for the login. The agent types a handle such as secret://vault/shop and never sees the password or the one-time code. An example plugin reads a password-protected Bitwarden export."

[[extra.faq]]
q = "Can pageon block ads and trackers?"
a = "Yes. Pass a list in Adblock Plus syntax, such as EasyList: pageon fetch URL --block easylist.txt. Requests the list names are not sent, so ads do not reach the agent's view."

[[extra.faq]]
q = "Can pageon convert a PDF or Word document to Markdown?"
a = "Yes. pageon fetch URL --dump markdown reads a PDF or .docx file like a page: headings, lists, tables, links and figure text in reading order, with running headers and page numbers listed once. Its own PDF reader handles tagged PDFs, multi-column papers and embedded fonts."

[[extra.faq]]
q = "What does offline replay do?"
a = "pageon rebuilds a session from recorded responses so you can repeat a sequence without contacting the site. Replay cannot undo an order or other change already sent to a live site."

[[extra.faq]]
q = "Which platforms does pageon support?"
a = "Linux on x86_64 and arm64, and macOS 13 or later on Apple silicon."

[[extra.faq]]
q = "What happens when a site requests a CAPTCHA?"
a = "The agent can pause and ask a person to take over the live tab. pageon does not solve CAPTCHAs."

[[extra.faq]]
q = "Can my own app handle CAPTCHAs, approvals and secrets?"
a = "Yes. Pass functions in Python, TypeScript or Rust. pageon calls them when the agent needs a person, before a write leaves and when a secret is typed. The person gets a link to a live view, which your app can also embed."

[[extra.faq]]
q = "What does pageon cost?"
a = "pageon is free to use under the MIT or Apache-2.0 license. You pay for any hosting or model services you choose."
+++
