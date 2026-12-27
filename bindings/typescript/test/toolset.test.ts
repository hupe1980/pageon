import assert from "node:assert/strict";
import { test } from "node:test";
import { Browser } from "../src/index.ts";
import { site } from "./site.ts";

const { origin } = await site();
const call = (id: string, name: string, input: object) => ({
  type: "tool_use",
  id,
  name,
  toolset_name: "browser",
  input,
});

test("a vendor's calls run in order, and a refusal stops the turn", async () => {
  await using browser = new Browser({ local: origin });
  const tools = await browser.toolset("browser_toolset_20260801");
  assert.equal(tools.definition.type, "browser_toolset_20260801");
  assert.deepEqual(await tools.run([{ type: "text", text: "hi" }]), []);
  const [opened, read] = await tools.run([
    call("1", "navigate", { url: origin }),
    call("2", "read_page", { filter: "interactive" }),
  ]);
  assert.equal(opened.tool_use_id, "1");
  assert.match(JSON.stringify(read), /Buy/);
  assert.equal(browser.tabs.length, 1);
  assert.match(await browser.tabs[0]!.observe(), /"Shop"/);

  const asked: string[] = [];
  const confirm = (member: string) => {
    asked.push(member);
    return false;
  };
  const results = await tools.run(
    [
      call("3", "read_page", {}),
      call("4", "navigate", { url: `${origin}/lamp/1` }),
      call("5", "read_page", {}),
    ],
    { confirm },
  );
  assert.deepEqual(asked, ["navigate"]);
  assert.deepEqual(
    results.map((r) => r.is_error ?? false),
    [false, true, true],
  );
  assert.match(results[1].content[0].text, /declined/);
  assert.match(results[2].content[0].text, /Not executed/);
});
