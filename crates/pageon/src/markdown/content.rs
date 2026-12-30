//! What of a page is its content, for reading: where it stands, and which blocks in it are
//! something else (related articles, share boxes, comments below an article, filters).
//!
//! Each sign has a weight, and a block is left out at [`ENOUGH`]: what it is called (class, id,
//! label), what its heading says, what it is (an aside, a form, mostly links) and where it
//! stands. The weights follow how often a sign was right on 1,497 labelled pages: headings
//! like "Related" 93 %, asides 91 %, names like `sidebar` 75 % and so not enough alone.

use std::collections::{HashMap, HashSet};

use pageon_dom::{Edge, NodeData, NodeId};

use super::{BLOCKS, MOST_NESTED, Md, Sight, veiled};

/// Landmarks left out when the content is the body.
const CHROME: &[&str] = &[
    "banner",
    "navigation",
    "complementary",
    "contentinfo",
    "search",
];

/// The content of a page.
#[derive(Default)]
pub(super) struct Content {
    pub root: Option<NodeId>,
    /// Subtrees that are not read.
    pub skip: HashSet<NodeId>,
    /// Those of them that stand in the content, by what is told of them: their heading, else
    /// their kind.
    pub blocks: HashMap<NodeId, Label>,
    /// Words of a page that waits, transparent, for a script to fade it in.
    pub faded: usize,
}

/// What a left out block is called.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Label {
    Heading(String),
    Kind(&'static str),
}

/// Weight at which a block is not content.
const ENOUGH: u32 = 2;

/// What a subtree holds.
#[derive(Clone, Copy, Default)]
struct Held {
    words: usize,
    /// Of them in links and buttons.
    linked: usize,
    /// Of them in running text: blocks of at least [`PROSE`] words, most of them not linked.
    prose: usize,
    /// Where it starts and where its last running text ends, in words of the page.
    start: usize,
    end: usize,
}

/// Words of a block of running text, at least.
const PROSE: usize = 15;

/// Longest heading (bytes) a block is told by.
const HEADING: usize = 120;

/// Kinds of blocks by the words of their names. A name is compared word by word.
const NAMES: &[(&str, &[&str])] = &[
    (
        "related",
        &[
            "related",
            "recommended",
            "recommendation",
            "recommendations",
            "recommend",
            "similar",
            "readmore",
            "morefrom",
            "upsell",
            "crosssell",
            "carousel",
            "trending",
            "popular",
            "recent",
            "latest",
            "suggested",
            "also",
        ],
    ),
    (
        "share",
        &[
            "share",
            "sharing",
            "social",
            "socials",
            "sharedaddy",
            "addtoany",
            "addthis",
            "sharethis",
        ],
    ),
    (
        "newsletter",
        &[
            "newsletter",
            "subscribe",
            "subscription",
            "signup",
            "optin",
            "cta",
            "promo",
            "paywall",
        ],
    ),
    (
        "comments",
        &[
            "comments",
            "comment",
            "disqus",
            "respond",
            "commentlist",
            "replies",
        ],
    ),
    (
        "path",
        &[
            "breadcrumb",
            "breadcrumbs",
            "crumbs",
            "pagination",
            "pager",
            "prevnext",
        ],
    ),
    (
        "filters",
        &[
            "filter",
            "filters",
            "facet",
            "facets",
            "refine",
            "refinements",
            "sortby",
            "sort",
        ],
    ),
    (
        "aside",
        &[
            "sidebar",
            "aside",
            "widget",
            "widgets",
            "rail",
            "menu",
            "nav",
            "navigation",
            "navbar",
            "footer",
            "toolbar",
            "actions",
            "controls",
            "toc",
        ],
    ),
    (
        "author",
        &[
            "author",
            "bio",
            "byline",
            "profile",
            "userinfo",
            "postprofile",
            "signature",
        ],
    ),
    (
        "notice",
        &[
            "cookie",
            "cookies",
            "consent",
            "gdpr",
            "banner",
            "popup",
            "modal",
            "ad",
            "ads",
            "advert",
            "sponsored",
        ],
    ),
];

/// The same by the start of a heading.
const HEADINGS: &[(&str, &[&str])] = &[
    (
        "related",
        &[
            "related",
            "recommended",
            "you may also",
            "you might also",
            "more from",
            "read more",
            "read next",
            "keep reading",
            "recent posts",
            "latest",
            "popular",
            "similar",
            "trending",
            "more articles",
            "more stories",
            "more like",
            "further reading",
            "explore more",
            "customers also",
            "people also",
            "frequently bought",
            "recently viewed",
            "up next",
            "ähnliche",
            "weitere",
            "das könnte",
            "articles similaires",
            "à lire",
            "vous aimerez",
            "artículos relacionados",
            "también te",
            "también te puede",
            "potrebbe interessarti",
        ],
    ),
    (
        "share",
        &["share", "follow us", "teilen", "partager", "compartir"],
    ),
    (
        "newsletter",
        &[
            "subscribe",
            "newsletter",
            "sign up",
            "join our",
            "stay up to date",
            "stay in the loop",
            "get the latest",
            "get our",
            "ready for more",
            "abonnieren",
        ],
    ),
    (
        "comments",
        &[
            "comments",
            "leave a reply",
            "leave a comment",
            "discussion about",
            "join the conversation",
            "post a comment",
            "kommentare",
            "commentaires",
            "comentarios",
        ],
    ),
    (
        "path",
        &[
            "table of contents",
            "contents",
            "on this page",
            "in this article",
            "jump to",
        ],
    ),
    (
        "filters",
        &["filter", "sort by", "refine", "shop by", "narrow"],
    ),
    (
        "author",
        &["about the author", "written by", "about author"],
    ),
    (
        "notice",
        &["we value your privacy", "cookie", "advertisement"],
    ),
];

fn kind(table: &'static [(&str, &[&str])], hit: impl Fn(&str) -> bool) -> Option<&'static str> {
    table
        .iter()
        .find(|(_, ws)| ws.iter().any(|w| hit(w)))
        .map(|&(k, _)| k)
}

/// The words of a class or id: `relatedPosts__list` is `related`, `posts`, `list`.
fn name_words(name: &str, mut f: impl FnMut(&str)) {
    let mut word = String::new();
    let mut lower = false;
    for c in name.chars().chain(std::iter::once(' ')) {
        if (!c.is_alphanumeric() || (c.is_uppercase() && lower)) && !word.is_empty() {
            f(&word);
            word.clear();
        }
        if c.is_alphanumeric() {
            word.extend(c.to_lowercase());
        }
        lower = c.is_lowercase();
    }
}

/// The kind that an element is called.
fn called(md: &Md<'_>, id: NodeId) -> Option<&'static str> {
    let mut found = None;
    for a in ["class", "id", "data-testid", "aria-label"] {
        name_words(md.attr(id, a).unwrap_or(""), |w| {
            found = found.or_else(|| kind(NAMES, |n| n == w));
        });
    }
    found
}

struct Find<'m, 'a> {
    md: &'m Md<'a>,
    held: HashMap<NodeId, Held>,
    skip: HashSet<NodeId>,
    /// Words read so far.
    at: usize,
    /// All of the page.
    all: Held,
    /// Comments stand below a text; with little else on the page they are the content.
    below: bool,
}

impl Find<'_, '_> {
    /// Counts what is read under `id`.
    fn count(&mut self, id: NodeId, linked: bool, depth: usize) -> Held {
        let mut h = Held {
            start: self.at,
            ..Held::default()
        };
        if depth > MOST_NESTED {
            return h;
        }
        // Text and inline elements next to each other are one run.
        let (mut run, mut run_linked) = (0, 0);
        let md = self.md;
        let children: Vec<_> = md.dom.children(id).collect();
        for c in children {
            match md.dom.get(c).map(|n| &n.data) {
                Some(NodeData::Text(_)) if md.sight != Sight::Faded && veiled(md.layout, id) => {}
                Some(NodeData::Text(t)) => {
                    let n = md.ink(c, t).split_whitespace().count();
                    self.at += n;
                    run += n;
                    run_linked += if linked { n } else { 0 };
                }
                Some(NodeData::Element { .. }) => {
                    let tag = md.tag(c);
                    if self.skip.contains(&c) || md.skipped(c) || !(md.shown(c) || md.through(c)) {
                        continue;
                    }
                    let s = self.count(c, linked || matches!(tag, "a" | "button"), depth + 1);
                    h.words += s.words;
                    h.linked += s.linked;
                    if BLOCKS.contains(&tag) || s.prose > 0 {
                        h.prose += s.prose;
                        h.end = h.end.max(s.end);
                    } else {
                        run += s.words;
                        run_linked += s.linked;
                        h.words -= s.words;
                        h.linked -= s.linked;
                    }
                }
                _ => {}
            }
        }
        h.words += run;
        h.linked += run_linked;
        if run >= PROSE && run_linked * 2 < run {
            h.prose += run;
            h.end = self.at;
        }
        self.held.insert(id, h);
        h
    }

    fn of(&self, id: NodeId) -> Held {
        self.held.get(&id).copied().unwrap_or_default()
    }

    /// Whether most links in `id` lead into this page (a table of contents), and whether they
    /// lead to services that share it.
    fn targets(&self, id: NodeId) -> (bool, bool) {
        let h = self.of(id);
        if h.linked * 2 < h.words || h.words > 400 {
            return (false, false);
        }
        let (mut n, mut inside, mut shares) = (0, 0, 0);
        for e in self.md.dom.traverse(id) {
            let Edge::Enter(a) = e else { continue };
            if self.md.tag(a) != "a" {
                continue;
            }
            let Some(to) = self.md.attr(a, "href") else {
                continue;
            };
            n += 1;
            inside += usize::from(to.len() > 1 && to.starts_with('#'));
            shares += usize::from(
                [
                    "/sharer",
                    "/share",
                    "/intent/",
                    "mailto:?",
                    "/submit?",
                    "wa.me/?",
                    "/pin/create",
                ]
                .iter()
                .any(|s| to.contains(s)),
            );
        }
        (n >= 3 && inside * 5 >= n * 4, n >= 2 && shares * 3 >= n * 2)
    }

    /// The first heading in `id` near its start, as text.
    fn heading(&self, id: NodeId) -> Option<String> {
        let dom = self.md.dom;
        let mut before = 0;
        for e in dom.traverse(id) {
            let Edge::Enter(n) = e else { continue };
            match dom.get(n).map(|n| &n.data) {
                Some(NodeData::Text(t)) => before += t.split_whitespace().count(),
                Some(NodeData::Element { .. }) => {
                    let tag = self.md.tag(n);
                    if matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
                        || self.md.attr(n, "role") == Some("heading")
                    {
                        let t = dom.text(n);
                        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
                        return (!t.is_empty() && t.len() < HEADING).then_some(t);
                    }
                }
                _ => {}
            }
            if before > 6 {
                return None;
            }
        }
        None
    }

    /// What `id` is when it is not content.
    fn other(&self, id: NodeId) -> Option<(&'static str, Label)> {
        let (md, all, h) = (self.md, self.all, self.of(id));
        let tag = md.tag(id);
        if matches!(
            tag,
            "h1" | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "p"
                | "pre"
                | "code"
                | "table"
                | "td"
                | "tr"
                | "tbody"
        ) {
            return None;
        }
        let name = called(md, id);
        let heading = self.heading(id);
        let said = heading.as_deref().and_then(|t| {
            let t = t.to_lowercase();
            kind(HEADINGS, |n| t.starts_with(n))
        });
        // A page of links and cards has no text that others could be related to.
        let text = all.prose * 2 > all.words && all.prose >= 150;
        let mut weight = match name {
            Some("share") => 2,
            Some("comments") => 2 * u32::from(self.below),
            Some("related") => u32::from(text),
            Some(_) => 1,
            None => 0,
        };
        weight += match said {
            Some("path" | "filters") => 1,
            Some("comments") => 2 * u32::from(self.below),
            Some("related") => 2 * u32::from(text),
            Some(_) => 2,
            None => 0,
        };
        weight += match (tag, md.tree.node(id).map_or("", |n| n.role)) {
            ("aside" | "footer", _)
            | (_, "dialog" | "alertdialog" | "navigation" | "contentinfo" | "search") => 2,
            ("form", _) | (_, "complementary" | "form") => 1,
            _ => 0,
        };
        let (inside, shares) = self.targets(id);
        weight += 2 * u32::from(inside || shares);
        if weight > 0 {
            weight += u32::from(h.linked * 2 > h.words);
            // Behind the last running text that is not its own.
            let behind = h.start >= all.end.saturating_sub(h.prose) && h.start * 2 > all.words;
            weight += u32::from(all.prose >= 100 && behind);
        }
        if weight < ENOUGH {
            return None;
        }
        let what = match said.or(name) {
            _ if shares => "share",
            _ if inside => "contents",
            what => what.unwrap_or("other text"),
        };
        // Its heading when that says what it is; the first one in it may be a card's.
        let label = heading.filter(|_| said.is_some());
        Some((what, label.map_or(Label::Kind(what), Label::Heading)))
    }

    /// Running text (words) in the parts that are called comments.
    fn comments(&self, id: NodeId, depth: usize) -> usize {
        let parts = self.md.dom.children(id);
        parts
            .filter(|&c| self.of(c).prose > 0 && depth < MOST_NESTED)
            .map(|c| match called(self.md, c) {
                Some("comments") => self.of(c).prose,
                _ => self.comments(c, depth + 1),
            })
            .sum()
    }

    /// Takes out what is not content, from the outside in.
    fn take_out(&mut self, id: NodeId, blocks: &mut HashMap<NodeId, Label>, depth: usize) {
        if depth > MOST_NESTED {
            return;
        }
        for c in self.md.dom.children(id).collect::<Vec<_>>() {
            let h = self.of(c);
            if h.words == 0 || self.skip.contains(&c) {
                continue;
            }
            // What holds most of the text is the content, whatever it is called.
            let most = h.prose * 10 > self.all.prose * 4 && h.words * 10 > self.all.words * 3;
            match self.other(c) {
                Some((what, label)) if !most || what == "comments" => {
                    blocks.insert(c, label);
                    self.skip.insert(c);
                }
                _ => self.take_out(c, blocks, depth + 1),
            }
        }
    }
}

/// Finds the content of the page and how it has to be looked at.
pub(super) fn find(md: &mut Md<'_>) -> Content {
    let Some((root, mut held)) = look(md) else {
        return Content::default();
    };
    // Without scripts most of a page may wait, transparent, to be faded in.
    let mut faded = 0;
    let mut root = root;
    if !md.dom.scripting() {
        let (words, before) = (held.all.words, md.sight);
        md.sight = Sight::Faded;
        match look(md) {
            Some((r, h)) if h.all.words > words * 3 && h.all.prose > 0 => {
                faded = h.all.words;
                (root, held) = (r, h);
            }
            _ => md.sight = before,
        }
    }
    let mut f = Find {
        md,
        held: held.of,
        skip: held.skip,
        at: 0,
        all: held.all,
        below: false,
    };
    let said = f.comments(root, 0);
    let rest = f.all.prose.saturating_sub(said);
    f.below = rest >= 250 || rest >= 60 && said < rest;
    let mut blocks = HashMap::new();
    f.take_out(root, &mut blocks, 0);
    let gone: usize = blocks.keys().map(|&b| f.of(b).words).sum();
    let left = f.all.words.saturating_sub(gone);
    if left * 20 < f.all.words || left < 30 {
        f.skip.retain(|b| !blocks.contains_key(b));
        blocks.clear();
    }
    Content {
        root: Some(root),
        skip: f.skip,
        blocks,
        faded,
    }
}

/// What the elements of a page hold.
struct Counted {
    of: HashMap<NodeId, Held>,
    skip: HashSet<NodeId>,
    all: Held,
}

fn look(md: &Md<'_>) -> Option<(NodeId, Counted)> {
    let (root, skip) = place(md);
    let mut f = Find {
        md,
        held: HashMap::new(),
        skip,
        at: 0,
        all: Held::default(),
        below: false,
    };
    let all = f.count(root?, false, 0);
    let (of, skip) = (f.held, f.skip);
    Some((root?, Counted { of, skip, all }))
}

/// The main-content root, and subtrees to leave out.
fn place(md: &Md<'_>) -> (Option<NodeId>, HashSet<NodeId>) {
    let (dom, tree) = (md.dom, md.tree);
    let rendered = |n: &pageon_ax::AxNode| {
        n.ignored
            .is_none_or(|i| i == pageon_ax::Ignored::Presentational)
    };
    let by_role = |role: &str| {
        tree.nodes()
            .iter()
            .filter(|n| n.role == role && rendered(n))
            .map(|n| n.dom)
            .collect::<Vec<_>>()
    };
    let body = dom.traverse(dom.root()).find_map(|e| match e {
        Edge::Enter(id) if dom.get(id).is_some_and(|n| n.is_html("body")) => Some(id),
        _ => None,
    });
    let skip: HashSet<_> = tree
        .nodes()
        .iter()
        .filter(|n| CHROME.contains(&n.role))
        .map(|n| n.dom)
        .collect();
    let root = body.unwrap_or(dom.root());
    // `<main>`, unless it holds next to nothing of the page.
    if let Some(&main) = by_role("main").first()
        && md.weight(main, &HashSet::new()) * 10 >= md.weight(root, &skip)
    {
        return (Some(main), HashSet::new());
    }
    // The page's one article, unless most of the text is elsewhere: a home page may mark only
    // its lead story.
    if let [article] = by_role("article")[..]
        && md.weight(article, &skip) * 4 >= md.weight(root, &skip)
    {
        return (Some(article), HashSet::new());
    }
    (Some(root), skip)
}
