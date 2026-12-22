//! pageon's WebIDL binding generator: pinned IDL plus an allowlist in, `generated.rs` out.
//!
//! `cargo xtask idl` writes the file; `cargo xtask idl --check` fails when the committed one is stale.

mod emit;
mod model;
#[cfg(test)]
mod tests;

use std::path::Path;

/// The WebIDL of a Bikeshed source (the WebMCP draft's `index.bs`): its `<xmp class="idl">`
/// blocks in document order, joined by one blank line. `webmcp.idl` is this, for the pinned
/// commit.
pub fn idl_blocks(bs: &str) -> String {
    const OPEN: &str = "<xmp class=\"idl\">\n";
    let mut blocks = Vec::new();
    let mut rest = bs;
    while let Some(i) = rest.find(OPEN) {
        rest = &rest[i + OPEN.len()..];
        let Some(end) = rest.find("</xmp>") else {
            break;
        };
        blocks.push(&rest[..end]);
        rest = &rest[end..];
    }
    blocks.join("\n")
}

/// Generates `generated.rs` from the IDL directory (with its `allowlist.toml`).
pub fn generate(idl_dir: &Path) -> Result<String, Vec<String>> {
    let model = model::load(idl_dir).map_err(|e| vec![e])?;
    let text = std::fs::read_to_string(idl_dir.join("allowlist.toml"))
        .map_err(|e| vec![format!("allowlist.toml: {e}")])?;
    let table: toml::Table =
        toml::from_str(&text).map_err(|e| vec![format!("allowlist.toml: {e}")])?;
    let mut allow = emit::Allow::new();
    for (owner, v) in table {
        let members = v
            .get("members")
            .and_then(|m| m.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        allow.insert(owner, members);
    }
    emit::generate(&model, &allow)
}
