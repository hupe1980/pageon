//! Which tools a server lists (`pageon mcp --tools`): fewer tools, fewer tokens on every
//! connection.

use serde_json::Value;

/// The groups `--tools` names, with their tools (without the `browser_` prefix).
const GROUPS: &[(&str, &[&str])] = &[
    (
        "read",
        &["open", "observe", "view", "find", "tabs", "screenshot"],
    ),
    (
        "act",
        &[
            "act", "click", "type", "press", "select", "paste", "hover", "drag", "scroll", "wait",
            "back", "forward", "upload",
        ],
    ),
    ("recover", &["receipt", "reset"]),
    ("page", &["call_tool"]),
    ("people", &["takeover"]),
    ("workflow", &["workflow_run", "workflow_save"]),
    ("crawl", &["crawl"]),
    ("lookahead", &["lookahead"]),
];

/// The default set: what most tasks need.
const CORE: &[&str] = &["read", "act", "recover", "page", "people"];

/// The tools an MCP server lists and serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tools(Vec<&'static str>);

impl Default for Tools {
    /// `core`: read, act, recover, page and people.
    fn default() -> Self {
        Self::parse("core").unwrap_or_else(|_| Self::all())
    }
}

impl Tools {
    /// Every tool.
    pub fn all() -> Self {
        Self(GROUPS.iter().flat_map(|(_, t)| t.iter().copied()).collect())
    }

    /// Parses a comma-separated list of `core`, `all`, group names (`read`, `act`, `recover`,
    /// `page`, `people`, `workflow`, `crawl`, `lookahead`) and tool names (`crawl`, `browser_crawl`).
    pub fn parse(spec: &str) -> Result<Self, String> {
        let mut out: Vec<&'static str> = Vec::new();
        let mut add = |t: &'static str| {
            if !out.contains(&t) {
                out.push(t);
            }
        };
        for word in spec.split(',').map(str::trim).filter(|w| !w.is_empty()) {
            let word = word.strip_prefix("browser_").unwrap_or(word);
            let groups: Vec<&str> = match word {
                "all" => GROUPS.iter().map(|(g, _)| *g).collect(),
                "core" => CORE.to_vec(),
                w => vec![w],
            };
            for g in groups {
                if let Some((_, tools)) = GROUPS.iter().find(|(n, _)| *n == g) {
                    tools.iter().copied().for_each(&mut add);
                } else if let Some(t) = GROUPS.iter().flat_map(|(_, t)| t.iter()).find(|t| **t == g)
                {
                    add(t);
                } else {
                    let groups: Vec<&str> = GROUPS.iter().map(|(g, _)| *g).collect();
                    return Err(format!(
                        "unknown tool or group {word:?}: use core, all, {} or a tool name",
                        groups.join(", ")
                    ));
                }
            }
        }
        if out.is_empty() {
            return Err("--tools names no tool: use core, all or a group".into());
        }
        Ok(Self(out))
    }

    /// Whether `name` (`browser_click`) is served.
    pub fn serves(&self, name: &str) -> bool {
        name.strip_prefix("browser_")
            .is_some_and(|n| self.0.contains(&n))
    }

    /// Why a call to `name` is refused: the `--tools` value that adds it.
    pub(crate) fn refusal(&self, name: &str) -> String {
        let short = name.strip_prefix("browser_").unwrap_or(name);
        match GROUPS.iter().find(|(_, t)| t.contains(&short)) {
            Some((group, _)) => format!(
                "{name} is not enabled on this server: start it with --tools core,{group} (or --tools all)"
            ),
            None => format!("unknown tool: {name}"),
        }
    }

    /// The listed tools' definitions, in the server's order.
    pub(crate) fn list(&self) -> Vec<Value> {
        super::all_tools()
            .into_iter()
            .filter(|t| self.serves(t["name"].as_str().unwrap_or_default()))
            .collect()
    }

    /// The instructions for these tools: sentences about tools not listed are left out.
    pub(crate) fn instructions(&self) -> String {
        super::INSTRUCTIONS
            .iter()
            .filter(|(tool, _)| tool.is_empty() || self.serves(tool))
            .map(|(_, s)| *s)
            .collect::<Vec<_>>()
            .join(" ")
    }
}
