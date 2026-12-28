//! Actions tried on a fork of the content process.

use super::*;

/// What a lookahead found: the actions ran on a fork of the content process, which
/// then ended; the tab itself is unchanged, nothing was recorded, and no write was sent (reads
/// were, and the summary counts them).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Lookahead {
    /// One per action that ran, in order.
    pub outcomes: Vec<crate::Outcome>,
    /// The first action that failed (the rest did not run).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<crate::ActionError>,
    /// The agent view after the actions: the diff against what the agent last saw. Absent when
    /// the branch was stopped at a held request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<String>,
    /// The request the branch was stopped at: never sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
    /// The branch ran past its deadline (10 s) and was stopped.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
    /// The branch needed input the broker could not supply.
    #[serde(default)]
    pub unavailable: bool,
    /// The embedding operator allowed live reads.
    #[serde(default)]
    pub live_reads: bool,
    /// Wall time (ms).
    pub ms: u64,
}

/// A lookahead branch in progress.
pub(super) struct Branch {
    pub(super) fixture: Option<pageon_env::Replay>,
    pub(super) unavailable: bool,
    pub(super) outcomes: Vec<crate::Outcome>,
    pub(super) pending: Option<Pending>,
    /// Cutoff for work, before the bounded wait for stop acknowledgement.
    pub(super) until: std::time::Instant,
    pub(super) timed_out: bool,
}

impl Branch {
    #[allow(clippy::disallowed_methods)] // Wall time, independent of the page clock.
    pub(super) fn expired(&self) -> bool {
        Instant::now() >= self.until
    }
}

/// How long a lookahead branch may run (wall time).
pub(super) const BRANCH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// A request a lookahead held back (`POST https://shop.test/orders`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Pending {
    /// Method.
    pub method: String,
    /// URL.
    pub url: String,
}

impl fmt::Display for Lookahead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.display_for(crate::Surface::Rust).fmt(f)
    }
}

impl Lookahead {
    pub(crate) fn display_for(&self, surface: crate::Surface) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| {
            if self.live_reads {
                let sent = self
                    .outcomes
                    .iter()
                    .flat_map(|o| &o.requests)
                    .filter(|r| {
                        !r.from_cache && !matches!(r.outcome, pageon_net::Outcome::Blocked(_))
                    })
                    .count();
                write!(
                    f,
                    "lookahead (the page is unchanged; writes were held, {sent} read(s) sent)"
                )?;
            } else {
                f.write_str(
                    "lookahead (the page is unchanged; writes were held, offline prediction)",
                )?;
            }
            if self.unavailable {
                f.write_str(
                    "
preview unavailable: the branch needed an unavailable resource",
                )?;
            }
            // The observation starts with the actions' outcome lines; without one, list them.
            if self.observation.is_none() {
                for o in &self.outcomes {
                    write!(f, "\n{o}")?;
                }
            }
            if let Some(e) = &self.error {
                write!(f, "\nerror: {e}\n  {}", e.guidance_for(surface))?;
            }
            if let Some(p) = &self.pending {
                write!(
                    f,
                    "\npending: {} {} (held; do the action for real to send it)",
                    p.method, p.url
                )?;
            }
            if self.timed_out {
                f.write_str("\ntimed out: the lookahead ran past 10 s and was stopped")?;
            }
            if let Some(o) = &self.observation {
                write!(f, "\n{o}")?;
            }
            Ok(())
        })
    }
}

impl<E: Env> Sandbox<E> {
    /// Allow read requests during lookahead under the session policy. Even a GET
    /// can have external effects. By default previews use only local data.
    pub fn allow_live_lookahead(&mut self, allow: bool) {
        self.live_preview = allow;
    }

    /// Looks ahead on tab `id`: the content process forks, the copy runs `actions`
    /// and is observed, then ends. The tab is unchanged; nothing is recorded; a request that
    /// may change something is held (never sent) and the lookahead stops there, as `pending`.
    pub fn lookahead_tab(
        &mut self,
        id: u32,
        actions: Vec<Action>,
    ) -> Result<Lookahead, SandboxError> {
        if !self.options.lookahead {
            return Err(SandboxError::Protocol(
                "this sandbox was started without lookahead (SandboxOptions::lookahead): its \
                 content process may not fork"
                    .into(),
            ));
        }
        if self.env.recorder().is_some_and(|r| r.replaying()) {
            return Err(SandboxError::Protocol(
                "a lookahead cannot run while the session is being re-run (a reset or replay)"
                    .into(),
            ));
        }
        #[allow(clippy::disallowed_methods)] // the lookahead's own duration, never page-visible
        let start = std::time::Instant::now();
        if let Some(r) = self.env.recorder() {
            r.pause(true);
        }
        let parent_jar = self.jar.clone();
        self.branch = Some(Branch {
            unavailable: false,
            fixture: if self.live_preview {
                None
            } else {
                self.env.preview()
            },
            outcomes: Vec::new(),
            pending: None,
            until: start + BRANCH_DEADLINE,
            timed_out: false,
        });
        let r: Result<Option<Lookahead>, SandboxError> =
            self.call(Op::Lookahead { tab: id, actions });
        self.jar = parent_jar;
        let (ran, pending, timed_out, unavailable) = self
            .branch
            .take()
            .map(|b| (b.outcomes, b.pending, b.timed_out, b.unavailable))
            .unwrap_or_default();
        if let Some(rec) = self.env.recorder() {
            rec.pause(false);
        }
        let mut la = r?.unwrap_or(Lookahead {
            outcomes: ran,
            ..Lookahead::default()
        });
        la.unavailable = unavailable;
        la.live_reads = self.live_preview;
        if pending.is_some() || timed_out || unavailable {
            la.observation = None;
        }
        la.pending = pending;
        la.timed_out = timed_out;
        la.ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(la)
    }
}
