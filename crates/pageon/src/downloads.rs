//! Downloads as files: `--downloads DIR`, `pageon save`, `tab.save`.

use std::io::{Error, ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use crate::{Download, Outcome};

/// Most bytes of a file's name: file systems take 255, and a number may follow.
const MAX_NAME: usize = 200;

/// The name to save a download under. The site chose the name it comes with, so it is one
/// part of a path, shows, and says its true ending.
pub fn file_name(name: &str) -> String {
    let odd = |c: char| {
        c.is_control()
            || r#"/\:*?"<>|"#.contains(c)
            // These turn the direction of text: `exe.pdf` for a file that ends in `.exe`.
            || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    let name: String = name.chars().map(|c| if odd(c) { '_' } else { c }).collect();
    let name = name.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let (stem, ending) = split(name);
    let mut end = MAX_NAME.saturating_sub(ending.len()).min(stem.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    match &stem[..end] {
        "" => format!("download{ending}"),
        stem => format!("{stem}{ending}"),
    }
}

/// A name and its ending (`.pdf`); an ending is short.
fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if name.len() - at <= 16 => name.split_at(at),
        _ => (name, ""),
    }
}

/// Saves `bytes` in `dir` as `name`, or `name (1)` when that is taken. Only the owner can read
/// the file. Returns its path.
pub fn save_in(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let name = file_name(name);
    let (stem, ending) = split(&name);
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    for n in 0..10_000 {
        let path = dir.join(match n {
            0 => name.clone(),
            n => format!("{stem} ({n}){ending}"),
        });
        file = match file.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => e.file,
            Err(e) => return Err(e.error),
        };
    }
    Err(Error::other(format!("too many files are named {name}")))
}

/// Saves `bytes` where the caller says: in a folder under `name`, or as the file `to`, which
/// must be new.
pub fn save_to(to: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    if to.is_dir() {
        return save_in(to, name, bytes);
    }
    let dir = to.parent().filter(|d| !d.as_os_str().is_empty());
    let mut file = tempfile::NamedTempFile::new_in(dir.unwrap_or(Path::new(".")))?;
    file.write_all(bytes)?;
    file.persist_noclobber(to).map_err(|e| e.error)?;
    Ok(to.to_path_buf())
}

/// The folder the operator named for downloads (`--downloads`).
#[derive(Debug, Clone)]
pub struct Downloads(PathBuf);

impl Downloads {
    /// Saves into `dir`, made for the owner alone when it is missing.
    pub fn to(dir: &Path) -> std::io::Result<Self> {
        let mut make = std::fs::DirBuilder::new();
        make.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.create(dir)?;
        Ok(Self(dir.canonicalize()?))
    }

    /// Saves the downloads of an action and notes where they are; a line about each.
    pub fn keep(&self, outcome: &mut Outcome) -> Vec<String> {
        let files = outcome.downloads.iter_mut();
        files.map(|d| self.keep_one(d)).collect()
    }

    fn keep_one(&self, d: &mut Download) -> String {
        match save_in(&self.0, &d.filename, &d.bytes) {
            Ok(path) => {
                let path = path.to_string_lossy().into_owned();
                let told = pageon_agent::quote::quote(&path);
                d.path = Some(path);
                format!("saved {} as {told}", d.handle)
            }
            Err(e) => format!("{} was not saved: {e}", d.handle),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_a_site_stay_names() {
        for (given, want) in [
            ("report.pdf", "report.pdf"),
            ("../../.ssh/config", "_.._.ssh_config"),
            ("..\\up.txt", "_up.txt"),
            (".bashrc", "bashrc"),
            ("a\nb\u{1b}[2J.txt", "a_b_[2J.txt"),
            ("invoice\u{202e}fdp.exe", "invoice_fdp.exe"),
            ("", "download"),
            (" . ", "download"),
            ("Rechnung März.pdf", "Rechnung März.pdf"),
        ] {
            assert_eq!(file_name(given), want, "{given:?}");
        }
        let long = file_name(&format!("{}.pdf", "ü".repeat(300)));
        assert!(
            long.len() <= MAX_NAME && long.ends_with("ü.pdf"),
            "{}",
            long.len()
        );
    }

    #[test]
    fn no_file_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let text = |p: &Path| std::fs::read_to_string(p).unwrap();
        let first = save_in(dir.path(), "a.txt", b"one").unwrap();
        let second = save_in(dir.path(), "a.txt", b"two").unwrap();
        assert!(second.ends_with("a (1).txt"), "{second:?}");
        assert_eq!((text(&first), text(&second)), ("one".into(), "two".into()));
        let taken = save_to(&first, "x", b"three").unwrap_err();
        assert_eq!(taken.kind(), ErrorKind::AlreadyExists);
        let named = save_to(&dir.path().join("b.txt"), "x", b"four").unwrap();
        assert_eq!((text(&first), text(&named)), ("one".into(), "four".into()));
        let inside = save_to(dir.path(), "c.txt", b"five").unwrap();
        assert!(inside.ends_with("c.txt"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 4);
        // A link that waits under the name of a download is not followed.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("nowhere", dir.path().join("d.txt")).unwrap();
            let beside = save_in(dir.path(), "d.txt", b"six").unwrap();
            assert!(beside.ends_with("d (1).txt"), "{beside:?}");
        }
    }
}
