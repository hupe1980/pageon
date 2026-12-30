// Each event and tool: https://hupe1980.github.io/pageon/docs/plugins/

/** @param {import("./pageon").Pageon} pageon */
export default (pageon) => {
  // A note for the agent on each page of a site.
  pageon.on("page", { urls: ["https://*.example.com/*"] }, (page) => {
    return { note: `${page.title} is only an example` };
  });

  // A tool for the agent: it calls mine_greet.
  pageon.tool("greet", {
    description: "Greets somebody",
    inputSchema: { type: "object", properties: { name: { type: "string" } }, required: ["name"] },
  }, ({ name }) => `Hello ${name}`);
};
