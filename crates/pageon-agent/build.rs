//! Compile the bundled mergeable ranks once. No external data or target code at build time.
use std::{env, fs, path::PathBuf};
#[path = "src/token_hash.rs"]
mod token_hash;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/token_hash.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing output directory")?);
    let bpe = tiktoken_rs::o200k_base()?;
    let mut bytes = Vec::new();
    let mut offsets = vec![0u32];
    let mut slots = vec![0u32; token_hash::SIZE];
    for rank in 0..199998 {
        let piece = bpe.decode_bytes(&[rank])?;
        let mut i = token_hash::slot(&piece);
        while slots[i] != 0 {
            let r = slots[i] as usize;
            assert_ne!(piece, bytes[offsets[r - 1] as usize..offsets[r] as usize]);
            i = (i + 1) % slots.len();
        }
        slots[i] = rank + 1;
        bytes.extend(piece);
        offsets.push(u32::try_from(bytes.len())?);
    }
    let mut chain = 0;
    for s in slots.iter().chain(&slots[..32]) {
        chain = if *s == 0 { 0 } else { chain + 1 };
        assert!(chain <= 32, "unexpected probe chain");
    }
    fs::write(out.join("tokens"), bytes)?;
    for (name, data) in [("offsets", offsets), ("slots", slots)] {
        fs::write(
            out.join(name),
            data.into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>(),
        )?;
    }
    fs::write(out.join("pattern"), tiktoken_rs::O200K_BASE_PAT_STR)?;
    Ok(())
}
