//! Frames: every iframe of a page target is a CDP frame, in one process (as Chrome
//! with site isolation off). Ids are deterministic; each new page document detaches the old
//! child frames and attaches the new ones. Within a document a frame keeps its id: what an
//! action did to the frames is told as Chrome tells it.

use pageon_env::Env;
use serde_json::{Value as Json, json};

use super::{Session, hex};

/// A frame of a page target, by pageon's frame index (capture order; 0 is the main frame).
#[derive(Debug, Clone)]
pub(super) struct FrameInfo {
    pub(super) id: String,
    pub(super) parent: Option<usize>,
    pub(super) loader: String,
    pub(super) url: String,
    pub(super) name: String,
    pub(super) loaded: bool,
    /// Its window, and which load put its document there.
    shows: (crate::tab::Window, u32),
}

impl<E: Env> Session<'_, E> {
    /// Rebuilds the frame list from the target's current document (child frames get new ids).
    pub(super) fn rebuild_frames(&mut self, ti: usize) {
        let metas = self.targets[ti].tab.frames_meta();
        let mut frames = Vec::with_capacity(metas.len());
        for (i, m) in metas.into_iter().enumerate() {
            let (id, loader) = if i == 0 {
                (self.targets[ti].id.clone(), self.targets[ti].loader.clone())
            } else {
                let n = self.next_id();
                (hex(0xF7_0000, n), hex(0x10_AD00, n))
            };
            frames.push(FrameInfo {
                id,
                parent: m.parent,
                loader,
                url: m.url,
                name: m.name,
                loaded: m.loaded,
                shows: m.shows,
            });
        }
        self.targets[ti].frames = frames;
    }

    /// Follows the child frames within a document: new ones, those that are gone, and those
    /// that show another document now.
    pub(super) fn sync_frames(&mut self, ti: usize) {
        let metas = self.targets[ti].tab.frames_meta();
        let old = &self.targets[ti].frames;
        if metas.len() == old.len() && metas.iter().zip(old).all(|(m, f)| m.shows == f.shows) {
            return;
        }
        let old = std::mem::take(&mut self.targets[ti].frames);
        let place = |window| metas.iter().position(|m| m.shows.0 == window);
        // Where each old frame is now, and whether it shows the document it showed.
        let moved: Vec<Option<(usize, bool)>> = old
            .iter()
            .map(|f| place(f.shows.0).map(|i| (i, metas[i].shows == f.shows)))
            .collect();
        let gone: Vec<String> = old
            .iter()
            .zip(&moved)
            .filter(|(_, m)| m.is_none())
            .map(|(f, _)| f.id.clone())
            .collect();
        let mut added = vec![true; metas.len()];
        let mut changed = vec![true; metas.len()];
        for &(i, same) in moved.iter().flatten() {
            added[i] = false;
            changed[i] = !same;
        }
        let mut frames = Vec::with_capacity(metas.len());
        for (i, m) in metas.iter().enumerate() {
            let before = old.iter().find(|f| f.shows.0 == m.shows.0);
            let id = match before {
                Some(f) => f.id.clone(),
                None => hex(0xF7_0000, self.next_id()),
            };
            let loader = match before {
                Some(f) if !changed[i] => f.loader.clone(),
                _ => hex(0x10_AD00, self.next_id()),
            };
            frames.push(FrameInfo {
                id,
                parent: m.parent,
                loader,
                url: m.url.clone(),
                name: m.name.clone(),
                loaded: m.loaded,
                shows: m.shows,
            });
        }
        let kept = |frame: usize| moved[frame].filter(|&(_, same)| same).map(|(i, _)| i);
        let t = &mut self.targets[ti];
        t.frames = frames;
        // What belonged to a document that is gone goes with it; the rest moves along.
        let (stay, ended): (Vec<_>, Vec<_>) =
            (t.contexts.drain(..)).partition(|c| kept(c.frame).is_some());
        t.contexts = stay;
        for c in &mut t.contexts {
            c.frame = kept(c.frame).unwrap_or_default();
        }
        t.objects
            .retain(|_, (ctx, _)| ended.iter().all(|c| c.id != *ctx));
        t.nodes = std::mem::take(&mut t.nodes)
            .into_iter()
            .filter_map(|((f, n), b)| Some(((kept(f)?, n), b)))
            .collect();
        t.backends = std::mem::take(&mut t.backends)
            .into_iter()
            .filter_map(|(b, (f, n))| Some((b, (kept(f)?, n))))
            .collect();
        if t.runtime {
            for c in ended {
                self.target_event(
                    ti,
                    "Runtime.executionContextDestroyed",
                    json!({"executionContextId": c.id, "executionContextUniqueId": c.unique}),
                );
            }
        }
        if self.targets[ti].page {
            for id in gone.iter().rev() {
                let ev = json!({"frameId": id, "reason": "remove"});
                self.target_event(ti, "Page.frameDetached", ev);
            }
        }
        let new: Vec<usize> = (1..changed.len()).filter(|&i| changed[i]).collect();
        for &fi in &new {
            if added[fi] {
                self.attached(ti, fi);
            }
            if self.targets[ti].page {
                let ev = json!({"frameId": self.targets[ti].frames[fi].id});
                self.target_event(ti, "Page.frameStartedLoading", ev);
            }
            self.lifecycle_in(ti, fi, "init");
            self.navigated(ti, fi);
        }
        self.add_contexts(ti, &new);
        self.announce_contexts_of(ti, &new);
        for &fi in &new {
            for name in [
                "commit",
                "DOMContentLoaded",
                "load",
                "networkAlmostIdle",
                "networkIdle",
            ] {
                self.lifecycle_in(ti, fi, name);
            }
            if self.targets[ti].page {
                let ev = json!({"frameId": self.targets[ti].frames[fi].id});
                self.target_event(ti, "Page.frameStoppedLoading", ev);
            }
        }
    }

    /// A CDP `Page.Frame`.
    pub(super) fn frame_json(&self, ti: usize, fi: usize) -> Json {
        let t = &self.targets[ti];
        let Some(f) = t.frames.get(fi) else {
            return json!({});
        };
        let mut j = json!({
            "id": f.id,
            "loaderId": f.loader,
            "url": f.url,
            "domainAndRegistry": "",
            "securityOrigin": crate::frames::origin_of(&f.url),
            "mimeType": "text/html",
            "adFrameStatus": {"adFrameType": "none"},
            "secureContextType": if f.url.starts_with("https:") { "Secure" } else { "InsecureScheme" },
            "crossOriginIsolatedContextType": "NotIsolated",
            "gatedAPIFeatures": [],
        });
        if let Some(p) = f.parent {
            j["parentId"] = json!(t.frames[p].id);
            j["name"] = json!(f.name);
        }
        j
    }

    /// `Page.getFrameTree`'s tree from frame `fi` down.
    pub(super) fn frame_tree(&self, ti: usize, fi: usize) -> Json {
        let children: Vec<Json> = (0..self.targets[ti].frames.len())
            .filter(|&c| self.targets[ti].frames[c].parent == Some(fi))
            .map(|c| self.frame_tree(ti, c))
            .collect();
        let mut j = json!({"frame": self.frame_json(ti, fi)});
        if !children.is_empty() {
            j["childFrames"] = json!(children);
        }
        j
    }

    /// The frame index of a CDP frame id.
    pub(super) fn frame_index(&self, ti: usize, id: &str) -> Option<usize> {
        self.targets[ti].frames.iter().position(|f| f.id == id)
    }

    /// The frame index of an execution context.
    pub(super) fn ctx_frame(&self, ti: usize, ctx: i64) -> Option<usize> {
        self.targets[ti]
            .contexts
            .iter()
            .find(|c| c.id == ctx)
            .map(|c| c.frame)
    }

    /// `Page.frameDetached` for every child frame of the current list, deepest first.
    pub(super) fn detach_frames(&mut self, ti: usize) {
        if !self.targets[ti].page {
            return;
        }
        let ids: Vec<String> = self.targets[ti]
            .frames
            .iter()
            .skip(1)
            .map(|f| f.id.clone())
            .collect();
        for id in ids.into_iter().rev() {
            self.target_event(
                ti,
                "Page.frameDetached",
                json!({"frameId": id, "reason": "remove"}),
            );
        }
    }

    /// `Page.frameAttached` and `Page.frameNavigated` for every child frame, top-down.
    pub(super) fn attach_frames(&mut self, ti: usize) {
        for fi in 1..self.targets[ti].frames.len() {
            self.attached(ti, fi);
            self.navigated(ti, fi);
        }
    }

    fn attached(&mut self, ti: usize, fi: usize) {
        if !self.targets[ti].page {
            return;
        }
        let t = &self.targets[ti];
        let f = &t.frames[fi];
        let parent = f.parent.map(|p| t.frames[p].id.clone());
        let ev = json!({"frameId": f.id, "parentFrameId": parent});
        self.target_event(ti, "Page.frameAttached", ev);
    }

    fn navigated(&mut self, ti: usize, fi: usize) {
        if self.targets[ti].page {
            let ev = json!({"frame": self.frame_json(ti, fi), "type": "Navigation"});
            self.target_event(ti, "Page.frameNavigated", ev);
        }
    }
}
