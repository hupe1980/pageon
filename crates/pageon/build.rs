//! Builds the V8 startup snapshot (`pageon_js::snapshot`) and embeds it: engines start from
//! it instead of building every interface per isolate and per document. A cross build writes
//! an empty file (a snapshot made on the host would not load on the target) and engines build
//! as before.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default());
    let native = std::env::var("TARGET").ok() == std::env::var("HOST").ok();
    let blob = if native {
        pageon_js::snapshot::create()
    } else {
        Vec::new()
    };
    if let Err(e) = std::fs::write(out.join("v8.snap"), blob) {
        panic!("writing the startup snapshot: {e}");
    }
}
