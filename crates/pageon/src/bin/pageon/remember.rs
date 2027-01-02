//! `--remember NAME` and `pageon forget`: what sites left with the browser (sign-ins, the
//! clearance a person earned), kept from one session to the next under a name.

use std::fs::File;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Mutex;

use pageon::StorageState;

/// The names this process holds: a name belongs to one session at a time.
static HELD: Mutex<Vec<(String, File)>> = Mutex::new(Vec::new());

/// Parses `--remember`: a name, never a path.
pub fn name(s: &str) -> Result<String, String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if s.is_empty() || s.len() > 64 || !s.chars().all(plain) {
        return Err("use letters, digits, '-' and '_' (at most 64)".into());
    }
    Ok(s.to_string())
}

/// `$XDG_DATA_HOME/pageon/remembered`, else below `~/.local/share`.
fn folder() -> Result<PathBuf, String> {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".local/share")))
        .map(|d| d.join("pageon/remembered"))
        .ok_or_else(|| "there is no home folder to remember in: set XDG_DATA_HOME".into())
}

/// The file of a name.
pub fn file(name: &str) -> Option<PathBuf> {
    Some(folder().ok()?.join(format!("{name}.json")))
}

/// Takes `name` for this process until it ends.
fn hold(name: &str) -> Result<(), String> {
    let mut held = HELD.lock().map_err(|e| e.to_string())?;
    if held.iter().any(|(n, _)| n == name) {
        return Ok(());
    }
    let dir = folder()?;
    let failed = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut make = std::fs::DirBuilder::new();
    make.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    make.create(&dir).map_err(failed)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(format!("{name}.lock")))
        .map_err(failed)?;
    lock.try_lock().map_err(|_| {
        format!("another session uses {name:?}: end it, or remember under another name")
    })?;
    held.push((name.to_string(), lock));
    Ok(())
}

/// What `name` holds, if it was used before, taken for this process. It belongs to the identity
/// (`agent`, `chrome`) it was made under: sites bind a clearance to the browser that earned it.
pub fn start(name: &str, profile: &str) -> Result<Option<StorageState>, String> {
    hold(name)?;
    let path = folder()?.join(format!("{name}.json"));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let state = StorageState::from_json(&text).map_err(|e| {
        format!(
            "{} cannot be read ({e}): pageon forget {name} begins anew",
            path.display()
        )
    })?;
    if let Some(then) = state.profile.as_ref().filter(|p| *p != profile) {
        let options = match then.split_once(':') {
            Some(("chrome", platform)) => format!("--profile chrome --platform {platform}"),
            _ => "--profile agent".into(),
        };
        return Err(format!(
            "{name:?} was made as {then}, and this session is {profile}: use {options}, or another name"
        ));
    }
    Ok(Some(state))
}

/// `pageon forget [NAME]`.
pub fn forget(name: Option<&str>) -> ExitCode {
    match name.map_or_else(list, remove) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn remove(name: &str) -> Result<String, String> {
    let path = folder()?.join(format!("{name}.json"));
    if !path.exists() {
        return Err(format!(
            "nothing is remembered as {name:?}: pageon forget lists the names"
        ));
    }
    hold(name)?;
    std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let _ = std::fs::remove_file(path.with_extension("lock"));
    Ok(format!("forgot {name}"))
}

/// One line a name: who it was made as, and the sites that left something.
fn list() -> Result<String, String> {
    let mut lines = Vec::new();
    for entry in std::fs::read_dir(folder()?).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let state = std::fs::read_to_string(&path).unwrap_or_default();
        let Ok(state) = StorageState::from_json(&state) else {
            lines.push(format!("{name}  cannot be read"));
            continue;
        };
        let mut sites: Vec<String> = (state.cookies.iter())
            .map(|c| c.domain.trim_start_matches('.').to_string())
            .chain(state.origins.iter().filter_map(|o| {
                let url = url::Url::parse(&o.origin).ok()?;
                url.host_str().map(str::to_string)
            }))
            .collect();
        sites.sort();
        sites.dedup();
        let more = sites.len().saturating_sub(5);
        sites.truncate(5);
        let more = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        lines.push(format!(
            "{name}  {}  {}{more}",
            state.profile.as_deref().unwrap_or("agent"),
            sites.join(", ")
        ));
    }
    lines.sort();
    if lines.is_empty() {
        lines.push(
            "nothing is remembered: --remember NAME keeps sign-ins for later sessions".into(),
        );
    }
    Ok(lines.join("\n"))
}
