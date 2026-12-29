//! A file that follows the state of a session, so that a sign-in outlives a session that is
//! stopped hard.

use std::path::PathBuf;

use crate::StorageState;

/// The state of a session, by its mark ([`crate::Sandbox::storage_state_since`]).
type Since = (u64, Option<StorageState>);

/// Where the state of a session is written, for its owner alone: after each step that changed
/// it, as a whole file in the place of the old one.
#[derive(Debug, Clone)]
pub struct StateFile {
    path: PathBuf,
    profile: Option<String>,
    mark: Option<u64>,
    told: Vec<String>,
}

impl StateFile {
    /// A file at `path`; `profile` is the identity the state is earned under.
    pub fn new(path: impl Into<PathBuf>, profile: Option<String>) -> Self {
        Self {
            path: path.into(),
            profile,
            mark: None,
            told: Vec::new(),
        }
    }

    /// Writes the state that `since` gives when it is not the one with the mark of the last
    /// write. Returns what is new of all that the file leaves out.
    pub fn follow(
        &mut self,
        since: impl FnOnce(Option<u64>) -> Result<Since, String>,
    ) -> Result<Vec<String>, String> {
        let (mark, state) = since(self.mark)?;
        let Some(mut state) = state else {
            return Ok(Vec::new());
        };
        state.profile.clone_from(&self.profile);
        let text = serde_json::to_string_pretty(&state).unwrap_or_default() + "\n";
        pageon_env::write_private(&self.path, text.as_bytes())
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        self.mark = Some(mark);
        let mut new = state.left_out;
        new.retain(|l| !self.told.contains(l));
        self.told.extend(new.iter().cloned());
        Ok(new)
    }

    /// The same, told on standard error: for a server, whose output is its protocol.
    pub fn follow_or_warn(&mut self, since: impl FnOnce(Option<u64>) -> Result<Since, String>) {
        match self.follow(since) {
            Ok(left_out) => {
                for l in left_out {
                    eprintln!("warning: the saved state leaves out {l}");
                }
            }
            Err(e) => eprintln!("warning: the state could not be saved: {e}"),
        }
    }
}
