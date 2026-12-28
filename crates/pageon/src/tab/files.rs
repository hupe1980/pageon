//! Uploads: staged files, and downloads that go back.

use super::*;

impl<'s, E: Env> Tab<'s, E> {
    /// `upload REF NAMES`: a file input is filled directly (it may be hidden, as file inputs
    /// behind styled buttons are); anything else is clicked as a person does and the file
    /// chooser it opens is filled. Files come from the broker (staged, bound to origins) or
    /// from this tab's downloads (to their own origin).
    pub(super) fn upload(
        &mut self,
        r: &str,
        names: &[String],
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        let (frame, node) = self.locate(r)?;
        let live = self.live(frame)?;
        let direct = live.engine.borrow().file_input(live.realm, node);
        let errors = self.frame_errors(frame);
        // A drop zone (an element that listens for `drop`): the files are dropped on it.
        if direct.is_none() && live.engine.borrow_mut().drop_zone(live.realm, node) {
            self.scroll_into_view(frame, node, out)?;
            return self.put_files(frame, node, true, r, names, errors, out, true);
        }
        let (target, multiple) = match direct {
            Some(m) => (node, m),
            None => {
                let (_, node, point) = self.aim(r, &Action::Click(r.to_string()), out)?;
                let mut engine = live.engine.borrow_mut();
                engine.click(live.realm, node, point);
                let chooser =
                    engine
                        .take_chooser(live.realm)
                        .ok_or_else(|| ActionError::NotActionable {
                            target: r.to_string(),
                            reason: Reason::NotFileInput,
                        })?;
                let m = engine.file_input(live.realm, chooser).unwrap_or(false);
                (chooser, m)
            }
        };
        self.put_files(frame, target, multiple, r, names, errors, out, false)
    }

    /// Puts files into a file input (`node` in `frame`) whose element the protocol named
    /// (CDP `DOM.setFileInputFiles`, BiDi `input.setFiles`): staged names or paths only.
    pub(crate) fn upload_node(
        &mut self,
        frame: usize,
        node: NodeId,
        names: &[String],
    ) -> Result<Outcome, ActionError> {
        let live = self.live(frame)?;
        let multiple = live
            .engine
            .borrow()
            .file_input(live.realm, node)
            .ok_or_else(|| {
                ActionError::Unsupported(
                    "setting files on an element that is not a file input".into(),
                )
            })?;
        let errors = self.frame_errors(frame);
        let mut out = Outcome::default();
        self.put_files(
            frame,
            node,
            multiple,
            "the element",
            names,
            errors,
            &mut out,
            false,
        )?;
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn put_files(
        &mut self,
        frame: usize,
        target: NodeId,
        multiple: bool,
        r: &str,
        names: &[String],
        errors: usize,
        out: &mut Outcome,
        drop: bool,
    ) -> Result<(), ActionError> {
        let live = self.live(frame)?;
        if names.len() > 1 && !multiple {
            return Err(ActionError::NotActionable {
                target: r.to_string(),
                reason: Reason::OneFile,
            });
        }
        let origin = self.frame_origin(frame);
        let mut files = Vec::new();
        for name in names {
            let (fname, ty, bytes) = if name.starts_with("download:") {
                let d = self
                    .downloads
                    .iter()
                    .find(|d| d.handle == *name)
                    .ok_or_else(|| ActionError::File(format!("no {name} in this tab")))?;
                let from = url::Url::parse(&d.url)
                    .map(|u| u.origin().ascii_serialization())
                    .unwrap_or_default();
                if from != origin {
                    return Err(ActionError::File(format!(
                        "{name} came from {from} and cannot be uploaded to {origin}"
                    )));
                }
                (d.filename.clone(), d.content_type.clone(), d.bytes.clone())
            } else {
                let f = self
                    .session
                    .env()
                    .file(name, &origin)
                    .map_err(|e| ActionError::File(e.to_string()))?;
                (f.name, f.content_type, f.bytes)
            };
            let now = self.session.now_ms() as i64;
            files.push((fname, ty, bytes, now));
        }
        if drop {
            let d = live
                .engine
                .borrow_mut()
                .drop_files(live.realm, target, files);
            out.drag = Some(d);
        } else {
            live.engine
                .borrow_mut()
                .set_files(live.realm, target, files);
        }
        self.after(frame, &live, errors, out)
    }
}
