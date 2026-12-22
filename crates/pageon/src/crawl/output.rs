//! A crawl's directory: `crawl.json` (whose crawl it is), `pages/…md` (one Markdown file per
//! saved page), `manifest.jsonl` (one line per URL, flushed as the crawl goes, then a summary
//! line), `index.md` and, with a schema, `data.jsonl` (one line per record). Directories are
//! the owner's only (0700), files too (0600). The directory always matches its manifest: files
//! the manifest does not list are removed.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The longest file or directory name a page gets (bytes, before `.md`).
const MAX_NAME: usize = 120;

/// Whose crawl a directory holds.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Owner {
    version: u32,
    origin: String,
    prefix: String,
    start: String,
}

/// What happened to one URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Saved (or unchanged and kept).
    Saved,
    /// The same content as an earlier page (`duplicate_of`).
    Duplicate,
    /// Another origin or outside the prefix: counted, never requested.
    Outside,
    /// Matched `--exclude`.
    Excluded,
    /// robots.txt disallows it, or robots.txt could not be read.
    Robots,
    /// The site's `Content-Usage` says `ai-use=n`.
    ContentUsage,
    /// The site asked for payment (402).
    Payment,
    /// The site refused the crawler (a block, a challenge, a stopped host).
    Blocked,
    /// Not a document the crawl reads (an image, an archive, …).
    Unsupported,
    /// Failed after retries (an error status, the network).
    Failed,
    /// Found but not visited: the crawl ended first.
    Unvisited,
}

impl Outcome {
    /// The manifest's name for it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Saved => "saved",
            Self::Duplicate => "duplicate",
            Self::Outside => "outside",
            Self::Excluded => "excluded",
            Self::Robots => "robots",
            Self::ContentUsage => "content_usage",
            Self::Payment => "payment",
            Self::Blocked => "blocked",
            Self::Unsupported => "unsupported",
            Self::Failed => "failed",
            Self::Unvisited => "unvisited",
        }
    }
}

/// A saved page against the previous crawl of the directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    /// Not saved by the previous crawl.
    New,
    /// The same content.
    Same,
    /// Different content.
    Changed,
    /// Saved by the previous crawl, now 404 or 410.
    Gone,
}

/// One manifest line.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Record {
    /// The URL as found.
    pub url: String,
    /// Where it ended after redirects, when that differs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_url: Option<String>,
    /// Its `<link rel=canonical>`, when that differs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical: Option<String>,
    /// Links from the start page.
    pub depth: u32,
    /// How it was found: `start`, `llms`, `sitemap` or `link`.
    pub found: String,
    /// The page that linked to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The HTTP status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// What happened.
    pub outcome: Option<Outcome>,
    /// Why, in a few words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The page's title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The page's description, on one line, at most 200 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Records extracted from the page (`--extract`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub records: Option<usize>,
    /// Tokens (o200k) of the saved Markdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<usize>,
    /// SHA-256 of the saved Markdown (hex, first 16 bytes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    /// The file, relative to the crawl directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// In-scope links found on the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<usize>,
    /// How the document request was answered (`network`, `fresh`, `revalidated`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<String>,
    /// Against the previous crawl.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<Change>,
    /// The URL whose content this repeats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<String>,
    /// The refusal's kind (`blocked`, `challenge`, `rate_limited`, `signature_required`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
    /// The query score the URL was chosen with (a query crawl).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    /// The price a pay-per-crawl site asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<String>,
}

/// The previous crawl's saved pages: URL → (hash, file).
type Previous = HashMap<String, (String, String)>;

/// A page saved by this crawl, for `index.md`.
struct Saved {
    file: String,
    title: String,
    url: String,
    tokens: usize,
    description: Option<String>,
}

/// An open crawl directory.
pub struct Output {
    dir: PathBuf,
    /// The crawled origin: pages of other origins go under `pages/~host/`.
    origin: String,
    manifest: std::fs::File,
    /// `data.jsonl`, with a schema.
    data: Option<std::fs::File>,
    previous: Previous,
    /// Pages saved by this crawl, in order.
    saved: Vec<Saved>,
    /// Names in use, lowercased (case-insensitive file systems).
    taken: HashSet<String>,
}

fn io(path: &Path, e: std::io::Error) -> String {
    format!("{}: {e}", path.display())
}

/// Creates `dir` (and parents) readable by its owner only.
pub(crate) fn mkdir(dir: &Path) -> Result<(), String> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir).map_err(|e| io(dir, e))
}

/// Writes `bytes` to `path` through a temporary file and a rename, owner-only.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_file_name(format!(
        ".{}.tmp",
        path.file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default()
    ));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp).map_err(|e| io(&tmp, e))?;
    f.write_all(bytes).map_err(|e| io(&tmp, e))?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| io(path, e))
}

/// The previous manifest's saved pages; lines that do not parse (a crawl killed mid-line) are
/// skipped.
fn previous(path: &Path) -> Previous {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Previous::new();
    };
    text.lines()
        .filter_map(|l| serde_json::from_str::<Record>(l).ok())
        .filter(|r| r.outcome == Some(Outcome::Saved))
        .filter_map(|r| Some((r.url, (r.hash?, r.file?))))
        .collect()
}

/// Every file under `dir`, relative to `base` (symbolic links included, never followed).
fn files(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => files(base, &path, out),
            Ok(_) => out.extend(path.strip_prefix(base).ok().map(Path::to_path_buf)),
            Err(_) => {}
        }
    }
}

/// Removes files under `pages/` that `keep` does not list, and directories left empty.
fn prune(dir: &Path, keep: &HashSet<String>) {
    let pages = dir.join("pages");
    let mut all = Vec::new();
    files(dir, &pages, &mut all);
    for f in all {
        let rel = f.to_string_lossy().replace('\\', "/");
        if !keep.contains(&rel) {
            let _ = std::fs::remove_file(dir.join(&f));
        }
    }
    fn empty_dirs(d: &Path) {
        if let Ok(entries) = std::fs::read_dir(d) {
            for e in entries.flatten() {
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    empty_dirs(&e.path());
                    let _ = std::fs::remove_dir(e.path());
                }
            }
        }
    }
    empty_dirs(&pages);
}

impl Output {
    /// Opens `dir` for a crawl of `origin` from `start`. An empty or missing directory is
    /// created; one holding this origin's crawl is reused (its pages are compared against);
    /// another origin's crawl is refused unless `replace`; anything else is refused.
    pub fn open(
        dir: &Path,
        origin: &str,
        prefix: &str,
        start: &str,
        replace: bool,
    ) -> Result<Self, String> {
        if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!(
                "{} is a symbolic link: give the crawl a directory of its own",
                dir.display()
            ));
        }
        let owner_path = dir.join("crawl.json");
        let owner: Option<Owner> = std::fs::read(&owner_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        match &owner {
            Some(o) if o.origin != origin && !replace => {
                return Err(format!(
                    "{} holds a crawl of {}: choose another --out, or pass --replace to crawl {origin} into it",
                    dir.display(),
                    o.origin
                ));
            }
            Some(_) => {}
            None => {
                let used = std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some());
                if used {
                    return Err(format!(
                        "{} is not empty and holds no crawl: choose an empty or new --out",
                        dir.display()
                    ));
                }
            }
        }
        mkdir(&dir.join("pages"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
        let manifest_path = dir.join("manifest.jsonl");
        let prev_path = dir.join("manifest.prev.jsonl");
        // The previous crawl's manifest stays as manifest.prev.jsonl until this crawl ends; a
        // crawl that was killed left both, and what it saved is part of the previous crawl.
        let previous = match &owner {
            Some(o) if o.origin == origin => {
                let mut p = previous(&prev_path);
                p.extend(previous(&manifest_path));
                p
            }
            _ => Previous::new(),
        };
        if previous.is_empty() {
            let _ = std::fs::remove_file(&prev_path);
        } else {
            let lines: String = previous
                .iter()
                .filter_map(|(url, (hash, file))| {
                    serde_json::to_string(&Record {
                        url: url.clone(),
                        outcome: Some(Outcome::Saved),
                        hash: Some(hash.clone()),
                        file: Some(file.clone()),
                        found: "previous".into(),
                        ..Record::default()
                    })
                    .ok()
                })
                .map(|l| l + "\n")
                .collect();
            write_atomic(&prev_path, lines.as_bytes())?;
        }
        // Leftovers of a crawl that was killed: files its manifest never listed.
        prune(dir, &previous.values().map(|(_, f)| f.clone()).collect());
        let owner = Owner {
            version: 1,
            origin: origin.to_string(),
            prefix: prefix.to_string(),
            start: start.to_string(),
        };
        let json = serde_json::to_vec_pretty(&owner).map_err(|e| e.to_string())?;
        write_atomic(&owner_path, &json)?;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let manifest = o.open(&manifest_path).map_err(|e| io(&manifest_path, e))?;
        // Records belong to the crawl that extracted them.
        let _ = std::fs::remove_file(dir.join("data.jsonl"));
        let taken = previous
            .values()
            .map(|(_, f)| f.to_ascii_lowercase())
            .collect();
        Ok(Self {
            dir: dir.to_path_buf(),
            origin: origin.to_string(),
            manifest,
            data: None,
            previous,
            saved: Vec::new(),
            taken,
        })
    }

    /// The directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `url` against the previous crawl, for content with `hash`.
    pub fn change(&self, url: &str, hash: &str) -> Change {
        match self.previous.get(url) {
            None => Change::New,
            Some((h, _)) if h == hash => Change::Same,
            Some(_) => Change::Changed,
        }
    }

    /// Whether the previous crawl saved `url` (a 404 now makes it `gone`).
    pub fn was_saved(&self, url: &str) -> bool {
        self.previous.contains_key(url)
    }

    /// Writes extracted records to `data.jsonl` (0600), one `{url, data}` line each.
    /// Returns how many were written.
    pub fn records(&mut self, url: &str, records: &[serde_json::Value]) -> Result<usize, String> {
        let path = self.dir.join("data.jsonl");
        if self.data.is_none() {
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            self.data = Some(o.open(&path).map_err(|e| io(&path, e))?);
        }
        let Some(f) = self.data.as_mut() else {
            return Ok(0);
        };
        let mut lines = Vec::new();
        for r in records {
            serde_json::to_writer(&mut lines, &serde_json::json!({"url": url, "data": r}))
                .map_err(|e| e.to_string())?;
            lines.push(b'\n');
        }
        f.write_all(&lines).map_err(|e| io(&path, e))?;
        f.flush().map_err(|e| io(&path, e))?;
        Ok(records.len())
    }

    /// Saves a page: frontmatter and Markdown under `pages/`, unless the previous crawl saved
    /// the same content there. Returns the file, relative to the directory.
    pub fn save(
        &mut self,
        url: &str,
        title: &str,
        description: Option<&str>,
        markdown: &str,
        hash: &str,
        tokens: usize,
    ) -> Result<String, String> {
        let rel = match self.previous.get(url) {
            Some((_, f)) => f.clone(),
            None => self.name(url),
        };
        let path = self.dir.join(&rel);
        let under = Path::new(&rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
            && rel.starts_with("pages/");
        if !under {
            return Err(format!("refused to write outside pages/: {rel}"));
        }
        let unchanged = self.previous.get(url).is_some_and(|(h, _)| h == hash) && path.is_file();
        if !unchanged {
            if let Some(parent) = path.parent() {
                mkdir(parent)?;
            }
            let q = |s: &str| serde_json::to_string(s).unwrap_or_default();
            let text = format!(
                "---\nurl: {}\ntitle: {}\ntokens: {tokens}\ncontent: untrusted web page\n---\n\n{markdown}\n",
                q(url),
                q(title),
            );
            write_atomic(&path, text.as_bytes())?;
        }
        self.saved.push(Saved {
            file: rel.clone(),
            title: title.to_string(),
            url: url.to_string(),
            tokens,
            description: description.map(str::to_string),
        });
        Ok(rel)
    }

    /// A new file name for `url` under `pages/`: its path's segments reduced to
    /// `[A-Za-z0-9._-]`, `index` for a directory, `~<hash>` for a query, unique ignoring case.
    fn name(&mut self, url: &str) -> String {
        let parsed = url::Url::parse(url).ok();
        let path = parsed.as_ref().map_or("/", url::Url::path);
        let mut segs: Vec<String> = path
            .split('/')
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
            .map(|s| {
                let decoded = percent_decode(s);
                let clean: String = decoded
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                let clean = clean.trim_start_matches('.').to_string();
                let mut clean = if clean.is_empty() { "_".into() } else { clean };
                clean.truncate(MAX_NAME);
                clean
            })
            .collect();
        if path.ends_with('/') || segs.is_empty() {
            segs.push("index".into());
        }
        let mut file = segs.pop().unwrap_or_else(|| "index".into());
        for ext in [".html", ".htm", ".md"] {
            if file.len() > ext.len() && file.to_ascii_lowercase().ends_with(ext) {
                file.truncate(file.len() - ext.len());
                break;
            }
        }
        if let Some(q) = parsed.as_ref().and_then(url::Url::query) {
            file.push('~');
            file.push_str(&crate::crawl::hash(q.as_bytes())[..8]);
        }
        // A directory named like a page file would clash with it.
        for s in &mut segs {
            if s.to_ascii_lowercase().ends_with(".md") {
                s.push('_');
            }
        }
        // Another site's page: under `pages/~host[_port]/` (`~` is never in this site's folders).
        let root = match parsed.as_ref() {
            Some(u) if crate::crawl::scope::origin(u) != self.origin => {
                let host = u.host_str().unwrap_or("_").trim_matches(['[', ']']);
                let host = match u.port() {
                    Some(p) => format!("{host}_{p}"),
                    None => host.to_string(),
                };
                let host: String = host
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                format!("pages/~{}/", host.trim_start_matches('.'))
            }
            _ => String::from("pages/"),
        };
        let dir = segs.iter().fold(root, |mut d, s| {
            d.push_str(s);
            d.push('/');
            d
        });
        let mut n = 1;
        loop {
            let candidate = if n == 1 {
                format!("{dir}{file}.md")
            } else {
                format!("{dir}{file}-{n}.md")
            };
            if self.taken.insert(candidate.to_ascii_lowercase()) {
                return candidate;
            }
            n += 1;
        }
    }

    /// Appends one line to the manifest and flushes it.
    pub fn record(&mut self, r: &Record) -> Result<(), String> {
        let mut line = serde_json::to_vec(r).map_err(|e| e.to_string())?;
        line.push(b'\n');
        self.line(&line)
    }

    fn line(&mut self, line: &[u8]) -> Result<(), String> {
        let path = self.dir.join("manifest.jsonl");
        self.manifest.write_all(line).map_err(|e| io(&path, e))?;
        self.manifest.flush().map_err(|e| io(&path, e))
    }

    /// Ends the crawl: the summary line, `index.md`, and files no longer listed removed.
    /// With `order` (file, score), `index.md` lists pages best match first with their score.
    pub fn finish(
        &mut self,
        summary: &serde_json::Value,
        order: &[(String, f64)],
    ) -> Result<(), String> {
        let mut line = serde_json::to_vec(&serde_json::json!({ "summary": summary }))
            .map_err(|e| e.to_string())?;
        line.push(b'\n');
        self.line(&line)?;
        let _ = self.manifest.sync_all();
        let origin = summary["origin"].as_str().unwrap_or_default();
        let prefix = summary["prefix"].as_str().unwrap_or_default();
        let mut index = format!(
            "# {}{}\n\n{} pages (content: untrusted web pages)\n\n",
            one_line(origin),
            one_line(prefix),
            self.saved.len(),
        );
        let scores: HashMap<&str, (usize, f64)> = order
            .iter()
            .enumerate()
            .map(|(i, (f, sc))| (f.as_str(), (i, *sc)))
            .collect();
        let mut listed: Vec<&Saved> = self.saved.iter().collect();
        if !order.is_empty() {
            listed.sort_by_key(|p| scores.get(p.file.as_str()).map_or(usize::MAX, |s| s.0));
        }
        for Saved {
            file,
            title,
            url,
            tokens,
            description,
        } in listed
        {
            let title = if title.trim().is_empty() {
                url.as_str()
            } else {
                title.as_str()
            };
            let score = scores
                .get(file.as_str())
                .map(|(_, sc)| format!(" · score {:.2}", sc))
                .unwrap_or_default();
            let about = description
                .as_deref()
                .map(|d| format!(": {}", one_line(d)))
                .unwrap_or_default();
            index.push_str(&format!(
                "- [{}](<{}>) — {} · {tokens} tokens{score}{about}\n",
                one_line(title),
                file,
                one_line(url)
            ));
        }
        write_atomic(&self.dir.join("index.md"), index.as_bytes())?;
        prune(
            &self.dir,
            &self.saved.iter().map(|p| p.file.clone()).collect(),
        );
        let _ = std::fs::remove_file(self.dir.join("manifest.prev.jsonl"));
        Ok(())
    }
}

/// `s` on one line for a Markdown list: control characters and line breaks as spaces,
/// brackets and other Markdown punctuation escaped, at most 200 characters.
pub fn one_line(s: &str) -> String {
    let mut out = String::new();
    for c in s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
    {
        if c.is_control() {
            out.push(' ');
        } else if matches!(
            c,
            '[' | ']' | '(' | ')' | '<' | '>' | '*' | '_' | '`' | '\\' | '!' | '#' | '|'
        ) {
            out.push('\\');
            out.push(c);
        } else {
            out.push(c);
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("pageon-crawl-out-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn names_stay_under_pages_and_are_unique() {
        let dir = tmp("names");
        let mut o = Output::open(&dir, "https://a.test", "/", "https://a.test/", false)
            .unwrap_or_else(|e| panic!("{e}"));
        let mut n = |u: &str| o.name(u);
        assert_eq!(n("https://a.test/"), "pages/index.md");
        assert_eq!(n("https://a.test/docs/"), "pages/docs/index.md");
        assert_eq!(n("https://a.test/docs/intro.html"), "pages/docs/intro.md");
        assert_eq!(
            n("https://a.test/docs/Intro"),
            "pages/docs/Intro-2.md",
            "case clash"
        );
        assert_eq!(n("https://a.test/docs/intro"), "pages/docs/intro-3.md");
        assert_eq!(
            n("https://a.test/%2e%2e/%2e%2e/etc/passwd"),
            "pages/etc/passwd.md"
        );
        assert_eq!(n("https://a.test/a/..%2f..%2fx"), "pages/a/_.._x.md");
        assert_eq!(n("https://a.test/a/%00%0a"), "pages/a/__.md");
        let q = n("https://a.test/s?q=1");
        assert!(
            q.starts_with("pages/s~")
                && q.ends_with(".md")
                && q.len() == "pages/s~12345678.md".len()
        );
        let long = n(&format!("https://a.test/{}", "x".repeat(500)));
        assert!(long.len() <= "pages/".len() + MAX_NAME + 3);
        assert_eq!(n("https://a.test/a.md/b"), "pages/a.md_/b.md");
        assert_eq!(n("https://a.test/.hidden"), "pages/hidden.md");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ownership_modes_changes_and_pruning() {
        let dir = tmp("own");
        let mut o = Output::open(&dir, "https://a.test", "/", "https://a.test/", false)
            .unwrap_or_else(|e| panic!("{e}"));
        let f = o
            .save(
                "https://a.test/x",
                "X\n[evil](javascript:1)",
                None,
                "# X",
                "h1",
                2,
            )
            .unwrap_or_else(|e| panic!("{e}"));
        let text = std::fs::read_to_string(dir.join(&f)).unwrap_or_default();
        assert!(
            text.starts_with(
                "---\nurl: \"https://a.test/x\"\ntitle: \"X\\n[evil](javascript:1)\"\n"
            )
        );
        assert!(text.contains("content: untrusted web page"));
        o.record(&Record {
            url: "https://a.test/x".into(),
            outcome: Some(Outcome::Saved),
            hash: Some("h1".into()),
            file: Some(f.clone()),
            found: "start".into(),
            ..Record::default()
        })
        .unwrap_or_else(|e| panic!("{e}"));
        o.finish(
            &serde_json::json!({"origin": "https://a.test", "prefix": "/"}),
            &[],
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let index = std::fs::read_to_string(dir.join("index.md")).unwrap_or_default();
        assert!(
            index.contains("- [X \\[evil\\]\\(javascript:1\\)](<pages/x.md>)"),
            "{index}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode =
                |p: &Path| std::fs::metadata(p).map_or(0, |m| m.permissions().mode() & 0o777);
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&dir.join("pages")), 0o700);
            assert_eq!(mode(&dir.join(&f)), 0o600);
            assert_eq!(mode(&dir.join("manifest.jsonl")), 0o600);
        }
        // Another origin's crawl is refused unless replaced; a crash leftover is pruned.
        assert!(Output::open(&dir, "https://b.test", "/", "https://b.test/", false).is_err());
        std::fs::write(dir.join("pages/leftover.md"), "x").unwrap_or_default();
        // A crawl killed after it moved the manifest aside keeps the previous crawl's pages.
        std::fs::rename(dir.join("manifest.jsonl"), dir.join("manifest.prev.jsonl"))
            .unwrap_or_default();
        std::fs::write(dir.join("manifest.jsonl"), "{\"url\":").unwrap_or_default();
        std::fs::write(dir.join("notes.txt"), "mine").unwrap_or_default();
        let o = Output::open(&dir, "https://a.test", "/", "https://a.test/", false)
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(!dir.join("pages/leftover.md").exists());
        assert!(dir.join("pages/x.md").exists(), "listed pages stay");
        assert!(
            dir.join("notes.txt").exists(),
            "nothing outside pages/ is touched"
        );
        assert_eq!(o.change("https://a.test/x", "h1"), Change::Same);
        assert_eq!(o.change("https://a.test/x", "h2"), Change::Changed);
        assert_eq!(o.change("https://a.test/y", "h1"), Change::New);
        assert!(o.was_saved("https://a.test/x"));
        drop(o);
        assert!(Output::open(&dir, "https://b.test", "/", "https://b.test/", true).is_ok());
        // A directory that holds something else is refused.
        let other = tmp("other");
        std::fs::create_dir_all(&other).unwrap_or_default();
        std::fs::write(other.join("a.txt"), "x").unwrap_or_default();
        let e = Output::open(&other, "https://a.test", "/", "https://a.test/", false).err();
        assert!(e.is_some_and(|e| e.contains("holds no crawl")));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn one_line_escapes() {
        assert_eq!(one_line("a\nb\u{7}c"), "a b c");
        assert_eq!(one_line("[x](y)"), "\\[x\\]\\(y\\)");
        assert_eq!(one_line(&"é".repeat(300)).chars().count(), 200);
    }
}
