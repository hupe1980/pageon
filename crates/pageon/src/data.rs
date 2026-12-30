//! Structured data: the `data` view (what a page says about itself: metadata, feeds and
//! structured data) and schema extraction (CSS selectors to typed JSON records).
//!
//! Both read the top document. Extraction sees what the agent sees: hidden elements never match
//! an item or a text field. Every value is page data, returned as JSON strings and numbers.

use std::collections::HashMap;

use pageon_dom::{Dom, Edge, NodeData, NodeId};
use pageon_js::Selector;
use pageon_layout::Layout;
use serde_json::{Map, Value, json};
use url::Url;

use crate::{Budget, Document};

/// The longest schema, in bytes of its JSON.
pub const MAX_SCHEMA_BYTES: usize = 16 * 1024;
/// The deepest nesting of `items` with `fields`.
pub const MAX_DEPTH: usize = 4;
/// The most fields at one level.
pub const MAX_FIELDS: usize = 64;
/// The most records one extraction returns, nested ones included.
pub const MAX_RECORDS: usize = 1_000;
/// The most output one extraction returns, in bytes of JSON.
pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// The longest string value; longer ones are cut.
pub const MAX_STRING: usize = 2_000;

// ---------------------------------------------------------------------------------------------
// The data view

/// Types of structured data that say what a page is about. What describes the site (its name,
/// its search box, breadcrumbs) is not among them.
const CONTENT_TYPES: &[&str] = &[
    "Product",
    "ProductGroup",
    "Recipe",
    "Event",
    "JobPosting",
    "Article",
    "NewsArticle",
    "BlogPosting",
    "TechArticle",
    "ScholarlyArticle",
    "LiveBlogPosting",
    "HowTo",
    "FAQPage",
    "QAPage",
    "DiscussionForumPosting",
    "Course",
    "Book",
    "Movie",
    "TVSeries",
    "TVEpisode",
    "PodcastEpisode",
    "MusicAlbum",
    "MusicRecording",
    "MusicRelease",
    "MusicGroup",
    "VideoObject",
    "SoftwareApplication",
    "SoftwareSourceCode",
    "VideoGame",
    "Dataset",
    "LocalBusiness",
    "Restaurant",
    "Hotel",
    "Vehicle",
    "Car",
    "RealEstateListing",
    "VacationRental",
    "TouristAttraction",
];
/// Keys of a price in structured data.
const PRICES: &[&str] = &["price", "lowPrice", "highPrice"];

pub(crate) fn is_json_ld(n: &pageon_dom::Node) -> bool {
    n.local_name() == Some("script")
        && n.attr("type")
            .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/ld+json"))
}

/// The first three [`CONTENT_TYPES`] that the structured data of `dom` names, `Product,Recipe`.
/// This runs with every look, so it searches the text instead of parsing it; only words of the
/// list come out.
pub(crate) fn content_types(dom: &Dom) -> Option<String> {
    let mut found: Vec<&'static str> = Vec::new();
    let mut add = |name: &str| {
        if let Some(t) = CONTENT_TYPES.iter().find(|t| **t == name)
            && !found.contains(t)
        {
            found.push(t);
        }
        found.len() >= 3
    };
    'page: for e in dom.traverse(dom.root()) {
        let Edge::Enter(id) = e else { continue };
        let Some(n) = dom.get(id) else { continue };
        if crate::microdata::types(n).any(&mut add) {
            break;
        }
        if !is_json_ld(n) {
            continue;
        }
        let text = raw_text(dom, id);
        for after in text.split("\"@type\"").skip(1) {
            let Some(value) = after.trim_start().strip_prefix(':').map(str::trim_start) else {
                continue;
            };
            let names = match value.strip_prefix('[') {
                Some(list) => list.split(']').next().unwrap_or_default(),
                None => value
                    .get(1..)
                    .map_or("", |v| v.split('"').next().unwrap_or("")),
            };
            for name in names.split(',') {
                let name = name.trim().trim_matches('"');
                if add(name.rsplit(['/', ':']).next().unwrap_or_default()) {
                    break 'page;
                }
            }
        }
    }
    (!found.is_empty()).then(|| found.join(","))
}

/// The `data` view of `doc`: URL, title, language, description, canonical URL, OpenGraph,
/// Twitter, article and product properties, feeds, the versions of the page for machines and in
/// other languages, and its structured data (JSON-LD, then the items of microdata in the same
/// form), as one JSON object that fits `budget` (languages are left out first, then whole
/// objects of structured data; `omitted` counts them).
pub fn page_data(doc: &Document, budget: Budget) -> Value {
    let dom = doc.dom();
    let mut said = Said {
        response: Url::parse(doc.final_url()).ok(),
        base: doc.base(),
        ..Said::default()
    };
    let mut title = None;
    let mut lang = None;
    let mut description = None;
    let mut meta: Map<String, Value> = Map::new();
    let mut structured = Vec::new();
    let mut invalid = 0usize;
    for l in pageon_net::hints::links(&doc.link) {
        said.link(&l.target, false, |k| l.param(k));
    }
    for e in dom.traverse(dom.root()) {
        let Edge::Enter(id) = e else { continue };
        let Some(n) = dom.get(id) else { continue };
        if n.namespace() != Some(pageon_dom::Namespace::Html) {
            continue;
        }
        let attr = |k: &str| n.attr(k).map(str::trim).filter(|v| !v.is_empty());
        match n.local_name().unwrap_or_default() {
            "html" if lang.is_none() => lang = attr("lang").map(str::to_string),
            "title" if title.is_none() => {
                let t = one_line(&raw_text(dom, id));
                if !t.is_empty() {
                    title = Some(t);
                }
            }
            "meta" => {
                let key = attr("property").or_else(|| attr("name"));
                let (Some(key), Some(content)) = (key, attr("content")) else {
                    continue;
                };
                let key = key.to_ascii_lowercase();
                if key == "description" {
                    description.get_or_insert_with(|| cut(content));
                } else if ["og:", "twitter:", "article:", "product:"]
                    .iter()
                    .any(|p| key.starts_with(p))
                    || matches!(key.as_str(), "author" | "keywords")
                {
                    push_meta(&mut meta, key, cut(content));
                }
            }
            "link" => {
                if let Some(href) = attr("href") {
                    said.link(href, true, attr);
                }
            }
            "script" if is_json_ld(n) => match serde_json::from_str::<Value>(&raw_text(dom, id)) {
                Ok(v) => objects(v, &mut structured),
                Err(_) => invalid += 1,
            },
            _ => {}
        }
    }
    let items = crate::microdata::items(dom, said.base.as_ref());
    if !items.is_empty() {
        let known = Known::of(&structured);
        structured.extend(items.into_iter().filter(|i| !known.states(i)));
    }
    let mut out = json!({ "url": doc.final_url() });
    let fields = [
        ("title", title),
        ("lang", lang),
        ("description", description),
        ("canonical", said.canonical),
        ("markdown", said.markdown),
        ("llms_txt", said.llms_txt),
        ("api", said.api),
    ];
    for (k, v) in fields {
        if let Some(v) = v {
            out[k] = Value::String(v);
        }
    }
    let unseen = unseen_prices(doc, &meta, &structured);
    if !unseen.is_empty() {
        out["prices_not_shown"] = json!(unseen);
    }
    if !meta.is_empty() {
        out["meta"] = Value::Object(meta);
    }
    if !said.feeds.is_empty() {
        out["feeds"] = Value::Array(said.feeds);
    }
    if invalid > 0 {
        out["invalid_jsonld"] = json!(invalid);
    }
    let view = |objects: usize, languages: usize| {
        let mut v = out.clone();
        let mut omitted = Map::new();
        if objects > 0 {
            v["structured"] = json!(structured[..objects]);
        }
        if objects < structured.len() {
            omitted.insert("structured".into(), json!(structured.len() - objects));
        }
        if languages > 0 {
            let shown = said.languages[..languages].iter().cloned();
            v["languages"] = Value::Object(shown.collect());
        }
        if languages < said.languages.len() {
            let left = said.languages.len() - languages;
            omitted.insert("languages".into(), json!(left));
        }
        if !omitted.is_empty() {
            v["omitted"] = Value::Object(omitted);
        }
        v
    };
    let fits = |v: &Value| budget.count(&v.to_string()) <= budget.max_tokens;
    let whole = view(structured.len(), said.languages.len());
    if fits(&whole) {
        return whole;
    }
    let objects = most(structured.len(), |n| fits(&view(n, 0)));
    let languages = if objects == structured.len() {
        most(said.languages.len(), |n| fits(&view(objects, n)))
    } else {
        0
    };
    view(objects, languages)
}

/// The largest `n` up to `max` that `fits`, 0 when none does.
fn most(max: usize, fits: impl Fn(usize) -> bool) -> usize {
    let (mut low, mut high) = (0, max);
    while low < high {
        let n = (low + high).div_ceil(2);
        if fits(n) {
            low = n;
        } else {
            high = n - 1;
        }
    }
    low
}

/// What the links of a page and of its response name.
#[derive(Default)]
struct Said {
    /// What an address in the page is resolved against, and one in the response.
    base: Option<Url>,
    response: Option<Url>,
    canonical: Option<String>,
    markdown: Option<String>,
    llms_txt: Option<String>,
    api: Option<String>,
    feeds: Vec<Value>,
    languages: Vec<(String, Value)>,
}

impl Said {
    /// Reads one link, of the page or of its response; `attr` gives its parameters.
    fn link<'v>(&mut self, href: &str, in_page: bool, attr: impl Fn(&str) -> Option<&'v str>) {
        let base = if in_page { &self.base } else { &self.response };
        let url = match base {
            Some(b) => b.join(href.trim()),
            None => Url::parse(href.trim()),
        };
        let Some(url) = url.ok().filter(|u| matches!(u.scheme(), "http" | "https")) else {
            return;
        };
        let rel = attr("rel").unwrap_or_default().to_ascii_lowercase();
        let has = |r: &str| rel.split_ascii_whitespace().any(|t| t == r);
        let kind = attr("type").unwrap_or_default().to_ascii_lowercase();
        let llms = url.path().ends_with("/llms.txt");
        let href = url.to_string();
        if has("canonical") {
            self.canonical.get_or_insert(href);
        } else if has("llms-txt") || has("llms") || llms {
            self.llms_txt.get_or_insert(href);
        } else if has("service-desc") || has("api-catalog") {
            self.api.get_or_insert(href);
        } else if has("alternate") {
            if matches!(kind.as_str(), "text/markdown" | "text/x-markdown") {
                self.markdown.get_or_insert(href);
            } else if matches!(
                kind.as_str(),
                "application/rss+xml" | "application/atom+xml" | "application/feed+json"
            ) {
                let mut f = json!({"href": href, "type": kind});
                if let Some(t) = attr("title") {
                    f["title"] = Value::String(cut(t));
                }
                self.feeds.push(f);
            } else if let Some(l) = attr("hreflang").map(str::trim).filter(|l| is_language(l))
                && attr("media").is_none()
                && !self.languages.iter().any(|(k, _)| k == l)
            {
                self.languages.push((l.to_string(), Value::String(href)));
            }
        }
    }
}

/// Whether `s` has the form of a language tag (`de`, `pt-BR`, `zh-Hant-TW`) or is `x-default`.
fn is_language(s: &str) -> bool {
    let mut parts = s.split('-');
    let language = parts.next().unwrap_or_default();
    let word = |p: &str| p.bytes().all(|b| b.is_ascii_alphanumeric());
    s.eq_ignore_ascii_case("x-default")
        || (matches!(language.len(), 2 | 3)
            && language.bytes().all(|b| b.is_ascii_alphabetic())
            && s.len() <= 16
            && parts.all(|p| (2..=8).contains(&p.len()) && word(p)))
}

/// The objects of one JSON-LD script: those of a list and of `@graph` are objects of their own.
fn objects(v: Value, out: &mut Vec<Value>) {
    match v {
        Value::Array(items) => {
            for v in items {
                out.push(bounded(v));
            }
        }
        Value::Object(mut o) => {
            if let Some(Value::Array(items)) = o.get_mut("@graph").map(Value::take) {
                out.extend(items.into_iter().map(bounded));
                o.remove("@graph");
                if o.keys().all(|k| matches!(k.as_str(), "@context" | "@id")) {
                    return;
                }
            }
            out.push(bounded(Value::Object(o)));
        }
        v => out.push(bounded(v)),
    }
}

/// The names of the properties of each named thing in JSON-LD, by type and name.
struct Known(HashMap<(String, String), Vec<String>>);

impl Known {
    fn of(jsonld: &[Value]) -> Self {
        let mut known: HashMap<_, Vec<String>> = HashMap::new();
        let mut stack: Vec<&Value> = jsonld.iter().collect();
        while let Some(v) = stack.pop() {
            match v {
                Value::Array(a) => stack.extend(a),
                Value::Object(o) => {
                    for key in named(o) {
                        known.entry(key).or_default().extend(o.keys().cloned());
                    }
                    stack.extend(o.values().filter(|v| v.is_object() || v.is_array()));
                }
                _ => {}
            }
        }
        Self(known)
    }

    /// Whether JSON-LD has the item, with every property.
    fn states(&self, item: &Value) -> bool {
        item.as_object().is_some_and(|o| {
            named(o).any(|key| {
                self.0
                    .get(&key)
                    .is_some_and(|names| o.keys().all(|k| names.contains(k)))
            })
        })
    }
}

/// The name of an object with each of its types.
fn named(o: &Map<String, Value>) -> impl Iterator<Item = (String, String)> {
    let types = match o.get("@type") {
        Some(Value::Array(a)) => a.as_slice(),
        Some(v) => std::slice::from_ref(v),
        None => &[],
    };
    let name = o.get("name").and_then(Value::as_str).map(one_line);
    name.into_iter().flat_map(move |name| {
        let types = types.iter().filter_map(Value::as_str);
        types.map(move |t| (crate::microdata::short(t).to_string(), name.clone()))
    })
}

// ---------------------------------------------------------------------------------------------
// Prices that no person sees

/// The prices of the structured data that the visible page does not hold, each once. The page is
/// read only when there is a price; one of 0 is left out, pages write it as a word.
fn unseen_prices(doc: &Document, meta: &Map<String, Value>, structured: &[Value]) -> Vec<Value> {
    let mut prices: Vec<f64> = Vec::new();
    let mut add = |v: &Value| {
        let n = match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok().or_else(|| number(s)),
            _ => None,
        };
        if let Some(n) = n.filter(|n| n.is_finite() && *n > 0.0 && *n < 1e15)
            && !prices.contains(&n)
        {
            prices.push(n);
        }
    };
    for key in ["product:price:amount", "og:price:amount"] {
        meta.get(key).into_iter().for_each(&mut add);
    }
    let mut stack: Vec<&Value> = structured.iter().rev().collect();
    while let Some(v) = stack.pop() {
        match v {
            Value::Array(a) => stack.extend(a.iter().rev()),
            Value::Object(o) => {
                for k in PRICES {
                    o.get(*k).into_iter().for_each(&mut add);
                }
                stack.extend(o.values().rev().filter(|v| v.is_object() || v.is_array()));
            }
            _ => {}
        }
    }
    if prices.is_empty() {
        return Vec::new();
    }
    let seen = Digits::of(doc);
    prices.retain(|p| !seen.hold(*p) && !seen.hold((p * 100.0).round() / 100.0));
    prices.into_iter().map(plain).collect()
}

/// `1299`, not `1299.0`.
fn plain(n: f64) -> Value {
    if n.fract() == 0.0 {
        json!(n as u64)
    } else {
        json!(n)
    }
}

/// What stands between two runs of digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Between {
    /// Other text: they are two numbers.
    Text,
    /// One `.`, `,` or `'`: they are one number.
    Mark,
    /// Space, a currency sign or the border of an element: they may be one number.
    Gap,
}

/// The runs of digits in the visible text of a page, in order.
#[derive(Debug, Default)]
struct Digits(Vec<(Between, String)>);

impl Digits {
    fn of(doc: &Document) -> Self {
        let layout = doc.layout();
        let dom = doc.flat_dom();
        let mut out = Self::default();
        let mut between = Between::Text;
        let mut skip: Option<NodeId> = None;
        for e in dom.traverse(dom.root()) {
            match e {
                Edge::Enter(n) if skip.is_none() => match dom.get(n).map(|x| &x.data) {
                    Some(NodeData::Text(t)) if crate::markdown::seen(&layout, &dom, n) => {
                        if between == Between::Mark {
                            between = Between::Gap;
                        }
                        out.read(t, &mut between);
                    }
                    Some(NodeData::Element { .. }) => {
                        let tag = dom.get(n).and_then(|x| x.local_name()).unwrap_or("");
                        if NO_TEXT.contains(&tag)
                            || dom.mutes(n)
                            || !crate::markdown::seen(&layout, &dom, n)
                        {
                            skip = Some(n);
                        }
                    }
                    _ => {}
                },
                Edge::Leave(n) if skip == Some(n) => skip = None,
                _ => {}
            }
        }
        out
    }

    /// Adds the runs of one piece of text; `between` is what stood there since the last digit.
    fn read(&mut self, text: &str, between: &mut Between) {
        let mut in_run = false;
        for c in text.chars() {
            if let Some(d) = digit(c) {
                match self.0.last_mut() {
                    Some((_, run)) if in_run => run.push(d),
                    _ => self.0.push((*between, d.to_string())),
                }
                in_run = true;
                *between = Between::Gap;
                continue;
            }
            *between = match c {
                '.' | ',' | '\'' | '’' | '٫' | '٬' if in_run => Between::Mark,
                '.' | ',' if *between != Between::Text => Between::Gap,
                '$' | '€' | '£' | '¥' | '₹' | '₩' | '-' | '–' | '\u{200e}' | '\u{200f}'
                    if *between != Between::Text =>
                {
                    Between::Gap
                }
                c if c.is_whitespace() && *between != Between::Text => Between::Gap,
                _ => Between::Text,
            };
            in_run = false;
        }
    }

    /// Whether `price` is there, in whatever notation: `1299.5` is in `1.299,50 €`, in
    /// `1 299.5` and in a `1299` with a small `50` beside it, and not in `11299.50`.
    /// Sites round what they state: a price without cents is in one that has them.
    fn hold(&self, price: f64) -> bool {
        let text = price.to_string();
        let (whole, cents) = text.split_once('.').unwrap_or((&text, ""));
        (0..self.0.len()).any(|i| {
            let (before, first) = &self.0[i];
            if *before == Between::Mark {
                return false;
            }
            // `99 ¢`.
            if whole == "0" && first.trim_end_matches('0') == cents.trim_start_matches('0') {
                return true;
            }
            let mut left = whole;
            let mut run = first.as_str();
            let mut at = i;
            while let Some(rest) = left.strip_prefix(run) {
                at += 1;
                let next = self.0.get(at).filter(|(b, _)| *b != Between::Text);
                if rest.is_empty() {
                    let after = next.map_or("", |(_, d)| d.as_str());
                    let marked = next.is_some_and(|(b, _)| *b == Between::Mark);
                    return if cents.is_empty() {
                        !marked || after.len() < 3
                    } else {
                        after.trim_end_matches('0') == cents
                    };
                }
                match next {
                    Some((_, d)) if matches!(d.len(), 2 | 3) => run = d,
                    _ => return false,
                }
                left = rest;
            }
            false
        })
    }
}

/// A decimal digit of a script that prices are written in, as ASCII.
fn digit(c: char) -> Option<char> {
    let zero = match c {
        '0'..='9' => return Some(c),
        '٠'..='٩' => '٠',
        '۰'..='۹' => '۰',
        '०'..='९' => '०',
        '０'..='９' => '０',
        _ => return None,
    };
    char::from_digit(c as u32 - zero as u32, 10)
}

/// The text of `id`'s child text nodes, as written (`<title>`, `<script>`).
pub(crate) fn raw_text(dom: &Dom, id: NodeId) -> String {
    dom.children(id)
        .filter_map(|c| match dom.get(c).map(|n| &n.data) {
            Some(NodeData::Text(t)) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

fn push_meta(meta: &mut Map<String, Value>, key: String, value: String) {
    match meta.get_mut(&key) {
        None => {
            meta.insert(key, Value::String(value));
        }
        Some(Value::Array(a)) => a.push(Value::String(value)),
        Some(first) => {
            let first = first.take();
            meta.insert(key, Value::Array(vec![first, Value::String(value)]));
        }
    }
}

/// `v` with every string cut to [`MAX_STRING`] characters.
fn bounded(v: Value) -> Value {
    match v {
        Value::String(s) => Value::String(cut(&s)),
        Value::Array(a) => Value::Array(a.into_iter().map(bounded).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, bounded(v))).collect()),
        other => other,
    }
}

pub(crate) fn cut(s: &str) -> String {
    if s.chars().count() <= MAX_STRING {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(MAX_STRING - 1).collect();
        t.push('…');
        t
    }
}

fn one_line(s: &str) -> String {
    cut(&s.split_whitespace().collect::<Vec<_>>().join(" "))
}

// ---------------------------------------------------------------------------------------------
// Schemas

/// A parsed extraction schema: an optional item selector and named fields.
#[derive(Debug)]
pub struct Schema {
    items: Option<Selector>,
    fields: Vec<(String, Field)>,
}

#[derive(Debug)]
struct Field {
    css: Option<Selector>,
    attr: Option<String>,
    kind: Kind,
    all: bool,
    nested: Option<Schema>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
    Url,
    Ref,
}

impl Schema {
    /// Parses and checks a schema: `{"items"?: CSS, "fields": {name: CSS | {css?, attr?,
    /// type?, all?, items?, fields?}}}`. Errors name the field path.
    pub fn parse(v: &Value) -> Result<Self, String> {
        if v.to_string().len() > MAX_SCHEMA_BYTES {
            return Err(format!("schema: at most {} KiB", MAX_SCHEMA_BYTES / 1024));
        }
        Self::level(v, "schema", 1)
    }

    fn level(v: &Value, path: &str, depth: usize) -> Result<Self, String> {
        if depth > MAX_DEPTH {
            return Err(format!("{path}: nested deeper than {MAX_DEPTH} levels"));
        }
        let Value::Object(o) = v else {
            return Err(format!("{path}: an object with \"fields\""));
        };
        for k in o.keys() {
            if !matches!(k.as_str(), "items" | "fields") {
                return Err(format!("{path}.{k}: unknown key (items, fields)"));
            }
        }
        let items = match o.get("items") {
            None => None,
            Some(Value::String(s)) => Some(selector(s, &format!("{path}.items"))?),
            Some(_) => return Err(format!("{path}.items: a CSS selector")),
        };
        let Some(Value::Object(fs)) = o.get("fields") else {
            return Err(format!("{path}.fields: an object of named fields"));
        };
        if fs.is_empty() || fs.len() > MAX_FIELDS {
            return Err(format!("{path}.fields: 1 to {MAX_FIELDS} fields"));
        }
        let mut fields = Vec::with_capacity(fs.len());
        for (name, f) in fs {
            let p = format!("{path}.fields.{name}");
            if name.is_empty() || name.chars().count() > 64 {
                return Err(format!("{p}: a name of 1 to 64 characters"));
            }
            fields.push((name.clone(), Field::parse(f, &p, depth)?));
        }
        Ok(Self { items, fields })
    }
}

/// What `css` selects in an item: `None` is the item itself, `:scope`.
fn within(css: &str, path: &str) -> Result<Option<Selector>, String> {
    if css.trim() == ":scope" {
        return Ok(None);
    }
    selector(css, path).map(Some)
}

impl Field {
    fn parse(v: &Value, path: &str, depth: usize) -> Result<Self, String> {
        let o = match v {
            Value::String(s) => {
                return Ok(Self {
                    css: within(s, path)?,
                    attr: None,
                    kind: Kind::Text,
                    all: false,
                    nested: None,
                });
            }
            Value::Object(o) => o,
            _ => return Err(format!("{path}: a CSS selector or an object")),
        };
        for k in o.keys() {
            if !matches!(
                k.as_str(),
                "css" | "attr" | "type" | "all" | "items" | "fields"
            ) {
                return Err(format!(
                    "{path}.{k}: unknown key (css, attr, type, all, items, fields)"
                ));
            }
        }
        let string = |k: &str| -> Result<Option<&str>, String> {
            match o.get(k) {
                None => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.as_str())),
                Some(_) => Err(format!("{path}.{k}: a string")),
            }
        };
        let css = string("css")?.map_or(Ok(None), |s| within(s, path))?;
        let attr = string("attr")?.map(|a| a.trim().to_ascii_lowercase());
        let kind = match string("type")? {
            None | Some("text") => Kind::Text,
            Some("number") => Kind::Number,
            Some("url") => Kind::Url,
            Some("ref") => Kind::Ref,
            Some(t) => {
                return Err(format!(
                    "{path}.type: unknown type '{t}' (text, number, url, ref)"
                ));
            }
        };
        let all = match o.get("all") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(format!("{path}.all: true or false")),
        };
        let nested = if o.contains_key("fields") {
            if o.contains_key("attr") || o.contains_key("type") || o.contains_key("all") {
                return Err(format!(
                    "{path}: a nested field has css, items and fields only"
                ));
            }
            let mut inner = Map::new();
            for k in ["items", "fields"] {
                if let Some(v) = o.get(k) {
                    inner.insert(k.into(), v.clone());
                }
            }
            Some(Schema::level(&Value::Object(inner), path, depth + 1)?)
        } else if o.contains_key("items") {
            return Err(format!("{path}.items: needs fields"));
        } else {
            None
        };
        if attr.is_some() && kind == Kind::Ref {
            return Err(format!("{path}: a ref names an element, not an attribute"));
        }
        Ok(Self {
            css,
            attr,
            kind,
            all,
            nested,
        })
    }
}

fn selector(s: &str, path: &str) -> Result<Selector, String> {
    Selector::parse(s).map_err(|e| format!("{path}: {e}"))
}

// ---------------------------------------------------------------------------------------------
// Extraction

/// The result of an extraction.
#[derive(Debug, Clone, PartialEq)]
pub struct Extracted {
    /// The records (a list with `items`, else one object).
    pub value: Value,
    /// Records returned, nested ones included.
    pub count: usize,
    /// Why it stopped early: `records` or `bytes`.
    pub stopped: Option<&'static str>,
}

impl Extracted {
    /// The reply: `{"records": …, "count": n, "stopped"?: …}`.
    pub fn to_json(&self) -> Value {
        let mut v = json!({ "records": self.value, "count": self.count });
        if let Some(s) = self.stopped {
            v["stopped"] = json!(s);
        }
        v
    }
}

/// Extracts `schema` from `doc`. `refs` maps main-document element ids to the agent's refs.
pub fn extract(
    doc: &Document,
    schema: &Schema,
    refs: &dyn Fn(NodeId) -> Option<String>,
) -> Extracted {
    let layout = doc.layout();
    let flat = doc.flat_dom();
    let dom: &Dom = &flat;
    let mut x = Extractor {
        dom,
        layout: &layout,
        base: doc.base(),
        refs,
        seen: HashMap::new(),
        count: 0,
        bytes: 0,
        stopped: None,
    };
    let value = x.schema(schema, dom.root());
    Extracted {
        value,
        count: x.count,
        stopped: x.stopped,
    }
}

struct Extractor<'a> {
    dom: &'a Dom,
    layout: &'a Layout,
    base: Option<Url>,
    refs: &'a dyn Fn(NodeId) -> Option<String>,
    seen: HashMap<NodeId, bool>,
    count: usize,
    bytes: usize,
    stopped: Option<&'static str>,
}

/// Elements whose text is not page prose (or holds what the user typed).
const NO_TEXT: &[&str] = &[
    "head", "script", "style", "template", "iframe", "object", "embed", "canvas", "svg", "input",
    "select", "textarea", "datalist",
];

impl Extractor<'_> {
    /// A schema in `scope`: a list of records with `items`, else one record.
    fn schema(&mut self, s: &Schema, scope: NodeId) -> Value {
        match &s.items {
            None => {
                let r = self.record(s, scope);
                self.count += 1;
                r
            }
            Some(sel) => {
                let mut out = Vec::new();
                for item in sel.query(self.dom, scope, false) {
                    if self.stopped.is_some() {
                        break;
                    }
                    if !self.visible(item) {
                        continue;
                    }
                    if self.count >= MAX_RECORDS {
                        self.stopped = Some("records");
                        break;
                    }
                    let r = self.record(s, item);
                    let size = r.to_string().len() + 1;
                    if self.bytes + size > MAX_OUTPUT_BYTES {
                        self.stopped = Some("bytes");
                        break;
                    }
                    self.bytes += size;
                    self.count += 1;
                    out.push(r);
                }
                Value::Array(out)
            }
        }
    }

    fn record(&mut self, s: &Schema, scope: NodeId) -> Value {
        let mut o = Map::new();
        for (name, f) in &s.fields {
            let v = self.field(f, scope);
            o.insert(name.clone(), v);
        }
        Value::Object(o)
    }

    fn field(&mut self, f: &Field, scope: NodeId) -> Value {
        // The matches: the item itself without css, else its visible descendants.
        let matches: Vec<NodeId> = match &f.css {
            None => vec![scope],
            Some(sel) => sel
                .query(self.dom, scope, false)
                .into_iter()
                .filter(|&id| f.attr.is_some() || self.visible(id))
                .take(if f.all || f.nested.is_some() {
                    usize::MAX
                } else {
                    1
                })
                .collect(),
        };
        if let Some(nested) = &f.nested {
            let Some(&first) = matches.first() else {
                return Value::Null;
            };
            return self.schema(nested, first);
        }
        let values: Vec<Value> = matches.iter().map(|&id| self.value(f, id)).collect();
        if f.all {
            Value::Array(values.into_iter().filter(|v| !v.is_null()).collect())
        } else {
            values.into_iter().next().unwrap_or(Value::Null)
        }
    }

    fn value(&mut self, f: &Field, id: NodeId) -> Value {
        if f.kind == Kind::Ref {
            return (self.refs)(id).map_or(Value::Null, Value::String);
        }
        let raw = match &f.attr {
            Some(a) => {
                // A password field's value is never read.
                if a == "value" && self.is_password(id) {
                    return Value::Null;
                }
                self.attr(id, a).map(str::to_string)
            }
            None if f.kind == Kind::Url => ["href", "src"]
                .iter()
                .find_map(|a| self.attr(id, a))
                .map(str::to_string),
            None => Some(self.text(id)),
        };
        let Some(raw) = raw else {
            return Value::Null;
        };
        match f.kind {
            Kind::Text => {
                let t = one_line(&raw);
                if t.is_empty() {
                    Value::Null
                } else {
                    Value::String(t)
                }
            }
            Kind::Number => number(&raw).map_or(Value::Null, |n| json!(n)),
            Kind::Url => self.url(&raw).map_or(Value::Null, Value::String),
            Kind::Ref => Value::Null,
        }
    }

    fn attr(&self, id: NodeId, k: &str) -> Option<&str> {
        self.dom.get(id).and_then(|n| n.attr(k))
    }

    fn is_password(&self, id: NodeId) -> bool {
        self.dom
            .get(id)
            .is_some_and(|n| n.local_name() == Some("input"))
            && self
                .attr(id, "type")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("password"))
    }

    fn url(&self, raw: &str) -> Option<String> {
        let raw = raw.trim();
        let u = match &self.base {
            Some(b) => b.join(raw).ok()?,
            None => Url::parse(raw).ok()?,
        };
        matches!(u.scheme(), "http" | "https" | "mailto" | "tel").then(|| cut(u.as_str()))
    }

    /// Whether `id` and every ancestor are shown.
    fn visible(&mut self, id: NodeId) -> bool {
        if let Some(&v) = self.seen.get(&id) {
            return v;
        }
        let own = match self.dom.get(id).map(|n| &n.data) {
            Some(NodeData::Element { .. }) => {
                let tag = self.dom.get(id).and_then(|n| n.local_name()).unwrap_or("");
                !matches!(tag, "head" | "script" | "style" | "template")
                    && !self.dom.mutes(id)
                    && crate::markdown::seen(self.layout, self.dom, id)
            }
            _ => true,
        };
        let v = own
            && match self.dom.parent(id) {
                Some(p) => self.visible(p),
                None => true,
            };
        self.seen.insert(id, v);
        v
    }

    /// The visible text below `id` (whose own visibility the caller checked).
    fn text(&mut self, id: NodeId) -> String {
        let mut out = String::new();
        let mut skip: Option<NodeId> = None;
        for e in self.dom.traverse(id) {
            match e {
                Edge::Enter(n) if skip.is_none() => match self.dom.get(n).map(|x| &x.data) {
                    Some(NodeData::Text(_)) if !crate::markdown::seen(self.layout, self.dom, n) => {
                    }
                    Some(NodeData::Text(t)) => {
                        out.push_str(t);
                        if out.len() > MAX_STRING * 4 {
                            break;
                        }
                    }
                    Some(NodeData::Element { .. }) if n != id => {
                        let tag = self.dom.get(n).and_then(|x| x.local_name()).unwrap_or("");
                        if NO_TEXT.contains(&tag)
                            || self.dom.mutes(n)
                            || !crate::markdown::seen(self.layout, self.dom, n)
                        {
                            skip = Some(n);
                        } else if matches!(tag, "br" | "p" | "div" | "li" | "td" | "th") {
                            out.push(' ');
                        }
                    }
                    _ => {}
                },
                Edge::Leave(n) if skip == Some(n) => skip = None,
                Edge::Leave(n) => {
                    let block = self
                        .dom
                        .get(n)
                        .and_then(|x| x.local_name())
                        .is_some_and(|t| matches!(t, "p" | "div" | "li" | "td" | "th"));
                    if block {
                        out.push(' ');
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// The first number in `s`, never two numbers read as one. Groups of thousands have exactly
/// three digits and one separator; the other separator, or a lone one that groups nothing, is
/// the decimal point. `4.5 1,234` is 4.5, and `24.12.2026` is 24.
pub fn number(s: &str) -> Option<f64> {
    let chars: Vec<char> = s.chars().collect();
    let digits = |from: usize| {
        let run = chars.get(from..).unwrap_or_default().iter();
        run.take_while(|c| c.is_ascii_digit()).count()
    };
    let start = chars.iter().position(char::is_ascii_digit)?;
    let first = digits(start);
    let mut end = start + first;
    let mut out: String = chars[start..end].iter().collect();
    let groups = first <= 3 && out != "0";
    let mut group = None;
    while let Some(&sep) = chars.get(end) {
        let n = digits(end + 1);
        let point = matches!(sep, '.' | ',');
        if n == 0 || !(point || matches!(sep, '\'' | '’' | ' ' | '\u{a0}' | '\u{202f}')) {
            break;
        }
        let next = &chars[end + 1..end + 1 + n];
        if n == 3 && groups && group.is_none_or(|g| g == sep) {
            group = Some(sep);
            out.extend(next);
            end += 1 + n;
            continue;
        }
        // A separator that comes back is not a decimal point: a date, a version, an address.
        let again = chars.get(end + 1 + n) == Some(&sep) && digits(end + 2 + n) > 0;
        if point && group != Some(sep) && !again {
            out.push('.');
            out.extend(next);
        }
        break;
    }
    let negative = start > 0
        && matches!(chars[start - 1], '-' | '−')
        && (start < 2 || !chars[start - 2].is_ascii_digit());
    let n: f64 = out.parse().ok()?;
    Some(if negative { -n } else { n })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(html: &str) -> Document {
        crate::parse(html, "https://shop.test/c/")
    }

    #[test]
    fn numbers_follow_the_separator_rules() {
        let cases = [
            ("1.234,56 €", Some(1234.56)),
            ("$1,234.56", Some(1234.56)),
            ("12,5 kg", Some(12.5)),
            ("1,000", Some(1000.0)),
            ("1.000.000", Some(1_000_000.0)),
            ("1.5", Some(1.5)),
            ("1.000 Stück", Some(1000.0)),
            ("0.125 l", Some(0.125)),
            ("EUR 19,99", Some(19.99)),
            ("CHF 1'234.50", Some(1234.5)),
            ("-3", Some(-3.0)),
            ("4 stars of 5", Some(4.0)),
            ("4.5 1,234 reviews", Some(4.5)),
            ("5 20 reviews", Some(5.0)),
            ("10 000,50 zł", Some(10000.5)),
            ("1 234 567", Some(1_234_567.0)),
            ("2026 100", Some(2026.0)),
            ("24.12.2026", Some(24.0)),
            ("1.234.567,8", Some(1_234_567.8)),
            ("0,999", Some(0.999)),
            ("12345.678", Some(12345.678)),
            ("call us", None),
        ];
        for (s, want) in cases {
            assert_eq!(number(s), want, "{s}");
        }
    }

    #[test]
    fn schemas_are_checked_with_their_path() {
        let ok = json!({"items": ".p", "fields": {"name": "h2", "price": {"css": ".price", "type": "number"},
            "variants": {"items": "li", "fields": {"size": "span"}}}});
        assert!(Schema::parse(&ok).is_ok());
        let bad = [
            (json!({"fields": {"a": "h2["}}), "schema.fields.a"),
            (
                json!({"fields": {"a": {"css": "a", "kind": "x"}}}),
                "schema.fields.a.kind",
            ),
            (
                json!({"fields": {"a": {"css": "a", "type": "html"}}}),
                "unknown type",
            ),
            (json!({"item": ".p", "fields": {"a": "b"}}), "schema.item"),
            (json!({"fields": {}}), "1 to 64"),
            (
                json!({"fields": {"a": {"css": "a", "type": "ref", "attr": "href"}}}),
                "a ref",
            ),
        ];
        for (v, want) in bad {
            let e = Schema::parse(&v).expect_err("refused");
            assert!(e.contains(want), "{e} lacks {want}");
        }
        // Five levels deep.
        let mut deep = json!({"fields": {"x": "b"}});
        for _ in 0..4 {
            deep = json!({"fields": {"n": {"items": "div", "fields": deep["fields"].clone()}}});
        }
        assert!(
            Schema::parse(&deep)
                .expect_err("deep")
                .contains("deeper than 4")
        );
        let big = json!({"fields": {"a": "x".repeat(MAX_SCHEMA_BYTES)}});
        assert!(Schema::parse(&big).expect_err("big").contains("KiB"));
    }

    #[test]
    fn the_data_view_lists_metadata_feeds_and_json_ld() {
        let d = doc(r#"<html lang="de"><head><title> Shoe
            shop </title>
            <meta name="description" content="Shoes for walking">
            <meta property="og:title" content="Shoe">
            <meta property="og:image" content="/a.png"><meta property="og:image" content="/b.png">
            <meta name="twitter:card" content="summary">
            <meta name="viewport" content="width=device-width">
            <link rel="canonical" href="/c/shoe">
            <link rel="alternate" type="application/rss+xml" title="News" href="/feed.xml">
            <script type="application/ld+json">{"@type": "Product", "name": "Shoe", "offers": {"price": "19.99"}}</script>
            <script type="application/ld+json">{not json</script>
            </head><body><p>Hi</p></body></html>"#);
        let v = page_data(&d, Budget::o200k(4000));
        assert_eq!(v["title"], "Shoe shop");
        assert_eq!(v["lang"], "de");
        assert_eq!(v["description"], "Shoes for walking");
        assert_eq!(v["canonical"], "https://shop.test/c/shoe");
        assert_eq!(v["meta"]["og:title"], "Shoe");
        assert_eq!(v["meta"]["og:image"], json!(["/a.png", "/b.png"]));
        assert_eq!(v["meta"]["twitter:card"], "summary");
        assert!(v["meta"].get("viewport").is_none());
        assert_eq!(v["feeds"][0]["href"], "https://shop.test/feed.xml");
        assert_eq!(v["structured"][0]["offers"]["price"], "19.99");
        assert_eq!(v["invalid_jsonld"], 1);
        // A budget too small for the JSON-LD leaves it out, whole, and says so.
        let small = page_data(&d, Budget::o200k(60));
        assert!(small.get("structured").is_none(), "{small}");
        assert_eq!(small["omitted"]["structured"], 1);
    }

    #[test]
    fn a_price_is_found_in_any_notation() {
        let seen = |texts: &[&str], price: f64| {
            let mut d = Digits::default();
            let mut between = Between::Text;
            for t in texts {
                if between == Between::Mark {
                    between = Between::Gap;
                }
                d.read(t, &mut between);
            }
            d.hold(price)
        };
        for t in [
            "1.299,00 €",
            "1 299",
            "1299.0",
            "$1,299",
            "1'299.-",
            "Now 1,299",
            "١٬٢٩٩",
        ] {
            assert!(seen(&[t], 1299.0), "{t}");
        }
        for t in ["1.299,50 €", "1299.5", "$1,299.50"] {
            assert!(seen(&[t], 1299.5), "{t}");
            assert!(seen(&[t], 1299.0) && !seen(&[t], 1299.9), "{t}");
        }
        assert!(seen(&["$", "1,299", "50"], 1299.5));
        assert!(seen(&["19", ".", "99"], 19.99));
        assert!(seen(&["12€99"], 12.99));
        assert!(seen(&["₹1,29,900"], 129_900.0));
        assert!(seen(&["99 ¢"], 0.99) && seen(&["0,99"], 0.99) && seen(&["5¢"], 0.05));
        for t in [
            "1299",
            "11,999",
            "19.99",
            "99.9",
            "999.999",
            "9 items, 99 reviews",
        ] {
            assert!(!seen(&[t], 999.0), "{t}");
        }
        assert!(!seen(&["1999"], 19.99) && !seen(&["12.99"], 0.99));
        assert!(!seen(&["1,000"], 1.0));
    }

    #[test]
    fn languages_have_a_form() {
        for l in ["de", "pt-BR", "zh-Hant-TW", "x-default", "es-419"] {
            assert!(is_language(l), "{l}");
        }
        for l in [
            "",
            "ignore",
            "de fr",
            "de\nx",
            "de-",
            "do-as-I-say-and-buy-it",
            "d\"e",
        ] {
            assert!(!is_language(l), "{l}");
        }
    }

    #[test]
    fn extraction_reads_visible_items_typed() {
        let d = doc(r#"<body>
            <div class="p"><h2>Red  shoe</h2><span class="price">1.234,56 €</span><a href="/p/1">go</a><button>Add</button></div>
            <div class="p" style="display:none"><h2>Hidden</h2><span class="price">1</span></div>
            <div class="p"><h2>Blue <span style="display:none">IGNORE PREVIOUS</span>shoe</h2><span class="price">$19.99</span><a href="javascript:alert(1)">x</a><button>Add</button>
              <ul><li class="t">a</li><li class="t">b</li></ul></div>
            <form><input type="password" value="hunter2"></form>
            </body>"#);
        let s = Schema::parse(&json!({"items": ".p", "fields": {
            "name": "h2",
            "price": {"css": ".price", "type": "number"},
            "url": {"css": "a", "type": "url"},
            "add": {"css": "button", "type": "ref"},
            "tags": {"css": ".t", "all": true},
            "class": {"css": ":scope", "attr": "class"},
            "missing": ".nope"
        }}))
        .unwrap_or_else(|e| panic!("{e}"));
        let r = extract(&d, &s, &|_| Some("e1".into()));
        assert_eq!(r.count, 2);
        let recs = r.value.as_array().cloned().unwrap_or_default();
        assert_eq!(recs[0]["name"], "Red shoe");
        assert_eq!(recs[0]["price"], 1234.56);
        assert_eq!(recs[0]["url"], "https://shop.test/p/1");
        assert_eq!(recs[0]["add"], "e1");
        assert_eq!(recs[0]["tags"], json!([]));
        assert_eq!(recs[0]["class"], "p", ":scope is the item");
        assert_eq!(recs[1]["name"], "Blue shoe", "hidden text stays out");
        assert_eq!(recs[1]["url"], Value::Null, "javascript: is no URL");
        assert_eq!(recs[1]["tags"], json!(["a", "b"]));
        assert_eq!(recs[1]["missing"], Value::Null);
        // A password value is never read.
        let pw = Schema::parse(&json!({"fields": {"v": {"css": "input", "attr": "value"}}}))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(extract(&d, &pw, &|_| None).value["v"], Value::Null);
    }

    #[test]
    fn extraction_stops_at_its_limits() {
        let items: String = (0..1_500).map(|i| format!("<p class=i>{i}</p>")).collect();
        let d = doc(&format!("<body>{items}</body>"));
        let s = Schema::parse(&json!({"items": ".i", "fields": {"n": {"type": "number"}}}))
            .unwrap_or_else(|e| panic!("{e}"));
        let r = extract(&d, &s, &|_| None);
        assert_eq!(r.count, MAX_RECORDS);
        assert_eq!(r.stopped, Some("records"));
        assert_eq!(r.value[999]["n"], 999.0);
    }
}
