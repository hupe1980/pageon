//! What an agent reads of a tab.

use super::*;

/// Page-authored text in an engine message, quoted.
pub(super) fn page_text(s: &str) -> String {
    pageon_agent::quote::quote(s)
}

/// What a text to read in parts was made from. While it is the same, so is the text.
#[derive(Debug, PartialEq)]
pub(super) struct LongKey {
    page: crate::capture::Key,
    /// With `from` 0.
    kind: crate::Dump,
    budget: Budget,
    /// Links carry the agent's refs.
    refs: bool,
    /// How many secrets are left out.
    secrets: usize,
    challenge_tokens: Vec<String>,
}

impl<'s, E: Env> Tab<'s, E> {
    fn long_key(&self, mut kind: crate::Dump, budget: Budget, refs: bool) -> LongKey {
        match &mut kind {
            crate::Dump::Markdown(o) => o.from = 0,
            crate::Dump::TextPart(from) => *from = 0,
            _ => {}
        }
        LongKey {
            page: crate::capture::Key::of(&self.doc),
            kind,
            budget,
            refs,
            secrets: self.session.secrets().len(),
            challenge_tokens: self.challenge_tokens.clone(),
        }
    }

    /// The part at `from` of the text `key` names. A text of several parts is made once.
    fn long_part(&self, key: LongKey, from: usize) -> String {
        let make = || match key.kind {
            crate::Dump::Markdown(options) => {
                let episode = key.refs.then_some(&self.episode);
                crate::markdown::whole(&self.doc, key.budget, episode, options, &|s| self.redact(s))
            }
            _ => crate::markdown::whole_text(&self.redact(self.doc.dump(crate::Dump::Text))),
        };
        let mut kept = self.long.borrow_mut();
        let whole = match kept.take() {
            Some((k, whole)) if k == key => {
                debug_assert_eq!(whole, make(), "a kept text is not the page's");
                whole
            }
            _ => make(),
        };
        let part = self.redact(whole.part(key.budget, from));
        if from > 0 || part.len() < whole.body.len() {
            *kept = Some((key, whole));
        }
        part
    }

    /// A view of the page within a budget, with secrets redacted.
    pub fn view(&self, kind: crate::Dump, budget: Budget) -> String {
        if kind == crate::Dump::Console {
            return self.console_view(budget);
        }
        if kind == crate::Dump::Layouts {
            return self.layouts_view();
        }
        if kind == crate::Dump::Errors {
            let mut messages = Vec::new();
            for (frame, doc) in crate::capture::frame_documents(&self.doc)
                .into_iter()
                .enumerate()
                .filter_map(|(i, d)| d.map(|doc| (i, doc)))
            {
                messages.extend(doc.errors().iter().map(|e| self.error_line(frame, doc, e)));
            }
            return if messages.is_empty() {
                "no script errors".into()
            } else {
                messages.join("\n")
            };
        }
        if let crate::Dump::Markdown(options) = kind {
            let seen = self.episode.last_lines().is_some();
            return self.long_part(self.long_key(kind, budget, seen), options.from);
        }
        if kind == crate::Dump::Ax {
            return self.redact(pageon_agent::ax(&self.capture(), budget));
        }
        if let crate::Dump::TextPart(from) = kind {
            return self.long_part(self.long_key(kind, budget, false), from);
        }
        self.redact(self.doc.view(kind, budget))
    }

    pub(super) fn error_line(
        &self,
        frame: usize,
        doc: &Document,
        error: &pageon_js::PageError,
    ) -> String {
        // Display quotes and clips the message. Redact while it still matches the vault.
        let mut safe = error.clone();
        safe.message = self.redact(safe.message);
        // Preserve the throwing script location when an inline handler calls a helper.
        // Look up an existing ref at display time without issuing one or mutating the episode.
        if let Some(node) = error.inline_node
            && let Some(tag) = doc.dom().get(node).and_then(|n| n.local_name())
            && safe.source.ends_with(&format!(" of {tag})"))
            && doc.dom().is_connected(node)
            && let Some(reference) = self.episode.ref_of(
                &format!("F{frame}"),
                doc.nav,
                crate::capture::backend(frame, node),
            )
        {
            safe.source.pop();
            safe.source.push_str(&format!(" {reference})"));
        }
        safe.source = self.redact(safe.source);
        safe.to_string()
    }

    /// What asked for styles and layouts in the page's documents, and what each ask cost.
    pub(super) fn layouts_view(&self) -> String {
        let mut all: Vec<(&'static str, pageon_js::LayoutCause)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for doc in crate::capture::frame_documents(&self.doc)
            .into_iter()
            .flatten()
        {
            if let Some(live) = &doc.live
                && seen.insert(Rc::as_ptr(&live.engine))
            {
                for (name, c) in live.engine.borrow().layout_causes() {
                    match all.iter_mut().find(|(n, _)| *n == name) {
                        Some((_, a)) => a.add(&c),
                        None => all.push((name, c)),
                    }
                }
            }
        }
        all.sort_by_key(|(n, c)| (std::cmp::Reverse((c.computed(), c.asks)), *n));
        let mut total = pageon_js::LayoutCause::default();
        for (_, c) in &all {
            total.add(c);
        }
        all.push(("total", total));
        let mut out = format!(
            "{:<30} {:>8} {:>8} {:>6} {:>7} {:>8} {:>5} {:>6} {:>5} {:>5} {:>9}\n",
            "cause",
            "asks",
            "hits",
            "kept",
            "layouts",
            "restyles",
            "f:new",
            "sheets",
            "top",
            "log",
            "styled"
        );
        for (name, c) in all {
            out.push_str(&format!(
                "{:<30} {:>8} {:>8} {:>6} {:>7} {:>8} {:>5} {:>6} {:>5} {:>5} {:>9}\n",
                name,
                c.asks,
                c.hits,
                c.kept,
                c.layouts,
                c.restyles,
                c.full[0],
                c.full[1],
                c.full[2],
                c.full[3],
                c.styled
            ));
        }
        out.truncate(out.trim_end().len());
        out
    }

    /// A snapshot. Reading it never advances the toolset or action cursor.
    pub(super) fn console_view(&self, budget: Budget) -> String {
        use pageon_agent::quote::quote;
        let mut lines = Vec::new();
        let mut total = 0u64;
        let mut counts = std::collections::BTreeMap::new();
        let mut seen = std::collections::HashSet::new();
        // Traverse in frame order. Same-origin documents can share a console.
        for (frame, doc) in crate::capture::frame_documents(&self.doc)
            .into_iter()
            .enumerate()
            .filter_map(|(i, d)| d.map(|doc| (i, doc)))
        {
            if let Some(live) = &doc.live
                && seen.insert(Rc::as_ptr(&live.engine))
            {
                let (messages, logged) = live.engine.borrow().console_since(0);
                total += logged;
                lines.extend(messages);
            }
            total += doc.errors().len() as u64;
            lines.extend(
                doc.errors()
                    .iter()
                    .map(|e| ("exception".into(), self.error_line(frame, doc, e))),
            );
        }
        for (level, _) in &lines {
            *counts.entry(level.as_str()).or_insert(0usize) += 1;
        }
        let levels = counts
            .iter()
            .map(|(level, n)| format!(" {level}={n}"))
            .collect::<String>();
        let header = |shown: usize| {
            format!(
                "console (page data){levels} dropped={}",
                total.saturating_sub(shown as u64)
            )
        };
        let mut remaining = budget.max_tokens.saturating_sub(budget.count(&header(0)));
        let mut selected = Vec::new();
        for (level, raw) in lines.into_iter().rev().take(1000) {
            let text = self.redact(raw);
            let line = format!("\n{level} {}", quote(&cut_chars(&text, 500)));
            let Some(rest) = remaining.checked_sub(budget.count(&line)) else {
                break;
            };
            remaining = rest;
            selected.push(line);
        }
        let mut output = header(selected.len());
        for line in selected.iter().rev() {
            output.push_str(line);
        }
        // A tiny budget can be smaller than even the summary.
        if budget.count(&output) > budget.max_tokens {
            output = format!("console dropped={total}");
            if budget.count(&output) > budget.max_tokens {
                output.clear();
            }
        }
        output
    }

    /// What the page shows an agent, for the agent-readiness audit
    /// ([`crate::audit::Report`]), with secrets redacted.
    pub fn audit(&mut self) -> crate::audit::PageFacts {
        crate::audit::facts(self)
    }

    /// What a crawl reads from the page: its Markdown view, links to follow, canonical link,
    /// usage preferences, cache use and description, with secrets redacted, and what `read`
    /// asks for.
    pub fn crawl_facts(&self, read: &crate::crawl::CrawlRead) -> crate::crawl::CrawlFacts {
        crate::crawl::facts::read(self, read)
    }

    /// The HTTP status of the page.
    pub fn status(&self) -> u16 {
        self.doc.status()
    }

    /// The page's status line (see [`Document::status_line`]), with secrets redacted.
    pub fn status_line(&self) -> String {
        self.redact(self.doc.status_line())
    }

    /// The complete agent view (refs kept), as on the first observation.
    pub fn observe_full(&mut self) -> String {
        self.episode.reset_view();
        self.tools_seen = None;
        self.observe()
    }

    /// The agent view (`ax`), with refs that stay stable across actions: complete the first
    /// time and after navigation, then a diff. The outcomes of actions since the last
    /// observation come first.
    pub fn observe(&mut self) -> String {
        self.catch_up();
        self.go_on();
        self.observed += 1;
        self.waited = None;
        let capture = self.capture();
        let mut text = self.episode.observe(&capture);
        // Declared tools rank above elements: all of them on a new page, then what changed.
        let nav = self.doc.nav;
        let tools = self.tool_lines();
        let before = self.tools_seen.take().filter(|(n, _)| *n == nav);
        let news = tools::tool_news(before.as_ref().map(|(_, t)| t.as_slice()), &tools);
        self.tools_seen = Some((nav, tools));
        if !news.is_empty() {
            text = format!("{}\n{text}", news.join("\n"));
        }
        // A refusal comes first: the agent learns why before reading the page.
        if let Some(r) = &self.doc.refusal {
            text = format!("refused: {r}\n  {}\n{text}", r.guidance());
        }
        self.redact(text)
    }

    /// BrowserGym's observation objects of the page: the AX tree and DOM snapshot in
    /// CDP's formats with the agent's refs as `bid`s, the extra element properties, the focused
    /// bid, and `pageon_ax` (the full view). Refs are the ones [`Tab::act`] accepts; the agent's
    /// next diff is unaffected; secrets are redacted. Nothing is written into the page.
    pub fn browsergym(&mut self) -> serde_json::Value {
        let capture = self.capture();
        let mut v = pageon_agent::browsergym(&mut self.episode, &capture);
        v["pageon_ax"] = serde_json::json!(self.episode.full_view(&capture));
        if self.session.secrets().is_empty() {
            return v;
        }
        serde_json::from_str(&self.redact(v.to_string())).unwrap_or(v)
    }

    /// A read with the agent's refs (see [`crate::Read`]), redacted; a ref the episode no
    /// longer knows is a stale or unknown ref.
    pub fn read(&mut self, read: &crate::Read) -> Result<String, ActionError> {
        match read {
            crate::Read::Named { .. } => self.catch_up(),
            // Part of an action.
            crate::Read::Line(_) => {}
            _ => self.go_on(),
        }
        let capture = self.capture();
        let text = match read {
            crate::Read::Page {
                filter,
                depth,
                root,
                budget,
            } => {
                let root = match root {
                    Some(r) => Some(self.by_name(&capture, r, &[])?),
                    None => None,
                };
                self.episode
                    .read(&capture, *filter, *depth, root.as_deref(), *budget)
                    .map_err(|e| {
                        let r = root.clone().unwrap_or_default();
                        match e {
                            RefError::Unknown => ActionError::UnknownRef(r),
                            RefError::Ambiguous { .. } => {
                                ActionError::AmbiguousRef(r, String::new())
                            }
                            _ => ActionError::StaleRef(r),
                        }
                    })?
            }
            crate::Read::FindUnder {
                query,
                limit,
                under,
            } => self
                .episode
                .find_under(&capture, query, *limit, under)
                .map_err(ActionError::Section)?,
            crate::Read::Find { query, limit } => {
                let mut found = tools::tools_with(&self.tool_lines(), query, *limit);
                found.push(self.episode.find(&capture, query, *limit));
                found.join("\n")
            }
            crate::Read::Line(r) => {
                let line = self
                    .episode
                    .elements(&capture)
                    .into_iter()
                    .find(|e| &e.reference == r)
                    .map(|e| e.line);
                match line {
                    Some(l) => l,
                    None => {
                        self.locate(r)?;
                        return Err(ActionError::StaleRef(r.clone()));
                    }
                }
            }
            crate::Read::Named { target, roles } => self.by_name(&capture, target, roles)?,
            crate::Read::At(x, y) => self.describe_at(*x, *y),
            crate::Read::Markdown { budget, options } => {
                let key = self.long_key(crate::Dump::Markdown(*options), *budget, true);
                if !matches!(&*self.long.borrow(), Some((k, _)) if *k == key) {
                    // Reconcile inserted and removed links without advancing the observation.
                    self.episode.elements(&capture);
                }
                self.long_part(key, options.from)
            }
            crate::Read::Data { budget } => {
                let v = crate::data::page_data(&self.doc, *budget);
                self.redact_value(v).to_string()
            }
            crate::Read::Extract { schema } => {
                let schema = crate::data::Schema::parse(schema).map_err(ActionError::Schema)?;
                // Reconcile refs first, as the agent view would, so new controls get theirs.
                self.episode.elements(&capture);
                let nav = self.doc.nav;
                let episode = &self.episode;
                let refs = |id| episode.ref_of("F0", nav, crate::capture::backend(0, id));
                let r = crate::data::extract(&self.doc, &schema, &refs);
                self.redact_value(r.to_json()).to_string()
            }
        };
        Ok(self.redact(text))
    }

    /// The page's first `<script type="application/ld+json">`, as compact JSON (the answer of a
    /// form tool whose submission loaded a page).
    pub(super) fn json_ld(&self) -> Option<String> {
        let dom = self.doc.dom();
        let script = dom.traverse(dom.root()).find_map(|e| match e {
            pageon_dom::Edge::Enter(n) => dom
                .get(n)
                .filter(|x| {
                    x.is_html("script")
                        && x.attr("type")
                            .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/ld+json"))
                })
                .map(|_| n),
            pageon_dom::Edge::Leave(_) => None,
        })?;
        let text: String = dom
            .children(script)
            .filter_map(|c| match dom.get(c).map(|x| &x.data) {
                Some(pageon_dom::NodeData::Text(t)) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        let v: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
        let s = v.to_string();
        const MAX: usize = 32 * 1024;
        Some(if s.len() > MAX {
            let mut cut = MAX;
            while !s.is_char_boundary(cut) {
                cut -= 1;
            }
            format!("{}… (cut at 32 KB)", &s[..cut])
        } else {
            s
        })
    }
}

impl<E: Env> crate::taking_part::Shown for Tab<'_, E> {
    fn at(&mut self) -> Option<(String, String)> {
        Some((self.url().to_owned(), self.title()))
    }

    fn text(&mut self) -> String {
        let kind = crate::Dump::Markdown(crate::MarkdownOptions::default());
        self.view(kind, Budget::o200k(crate::taking_part::TOKENS))
    }

    fn line(&mut self, reference: &str) -> Option<String> {
        self.read(&crate::Read::Line(reference.to_owned())).ok()
    }
}
