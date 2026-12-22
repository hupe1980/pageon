//! The model the generator works from: grammar normalization and the extended attributes
//! pageon reads.

use super::model;

fn model_of(idl: &str) -> model::Model {
    let dir = std::env::temp_dir().join(format!("pageon-idl-{}-{}", std::process::id(), idl.len()));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    std::fs::write(dir.join("t.idl"), idl).unwrap_or_else(|e| panic!("{e}"));
    model::load(&dir).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn legacy_factory_functions_are_read() {
    let m = model_of(
        "[Exposed=Window, LegacyFactoryFunction=Image(optional unsigned long width, optional unsigned long height)]\n\
         interface HTMLImageElement { attribute DOMString alt; };",
    );
    let i = &m.interfaces["HTMLImageElement"];
    let (name, args) = i
        .ext
        .factory
        .clone()
        .unwrap_or_else(|| panic!("no factory"));
    assert_eq!(name, "Image");
    assert_eq!(
        args.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
        ["width", "height"]
    );
    assert!(args.iter().all(|a| a.optional));
}

#[test]
fn required_members_with_extended_attributes_parse() {
    // The current grammar puts extended attributes after `required` (WebCrypto's dictionaries).
    let m =
        model_of("dictionary RsaParams { required [EnforceRange] unsigned long modulusLength; };");
    assert!(m.dictionaries.contains_key("RsaParams"));
    assert_eq!(
        model::normalize("required [EnforceRange] unsigned long x;"),
        "[EnforceRange] required unsigned long x;"
    );
}

#[test]
fn exposure_to_workers_is_read() {
    let m = model_of(
        "[Exposed=(Window,Worker)] interface A {};\n\
         [Exposed=Window] interface B {};\n\
         [Exposed=DedicatedWorker] interface C {};\n\
         [Exposed=*] interface D {};",
    );
    let at = |n: &str| (m.interfaces[n].ext.window, m.interfaces[n].ext.worker);
    assert_eq!(at("A"), (true, true));
    assert_eq!(at("B"), (true, false));
    assert_eq!(at("C"), (false, true));
    assert_eq!(at("D"), (true, true));
}

/// The SHA-256 `SOURCE` records for `webmcp.idl`.
fn pinned_hash(source: &str) -> String {
    let after = source
        .split("SHA-256 of the file:")
        .nth(1)
        .unwrap_or_else(|| panic!("SOURCE records no SHA-256 for webmcp.idl"));
    after
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string()
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn webmcp_idl_is_the_pinned_draft() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let idl = std::fs::read(root.join("crates/pageon-js/idl/webmcp.idl"))
        .unwrap_or_else(|e| panic!("{e}"));
    let source = std::fs::read_to_string(root.join("crates/pageon-js/idl/SOURCE"))
        .unwrap_or_else(|e| panic!("{e}"));
    let pinned = pinned_hash(&source);
    assert_eq!(
        sha256(&idl),
        pinned,
        "webmcp.idl is not the IDL of the pinned draft (scripts/webmcp-drift.sh shows the draft)"
    );
    // One character changed: the check fails (SC-005).
    let mut flipped = idl.clone();
    flipped[0] ^= 1;
    assert_ne!(sha256(&flipped), pinned);
    // Where a maintainer keeps the saved draft (outside the repository): the same bytes.
    if let Ok(bs) = std::fs::read_to_string(root.join("concepts/reference/webmcp-2026-12-18.bs")) {
        assert_eq!(super::idl_blocks(&bs).as_bytes(), idl.as_slice());
    }
}

#[test]
fn idl_blocks_are_joined_in_order() {
    let bs = "intro\n<xmp class=\"idl\">\ninterface A {};\n</xmp>\ntext <xmp class=language-js>x</xmp>\n<xmp class=\"idl\">\ninterface B {};\n</xmp>\n";
    assert_eq!(
        super::idl_blocks(bs),
        "interface A {};\n\ninterface B {};\n"
    );
}
