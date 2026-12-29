//! Stylesheets in the CSSOM: constructed ones and `adoptedStyleSheets` (CSSOM §6.1), and the
//! sheets of `<style>` and `<link>` elements with `document.styleSheets`. Rules a script
//! inserts into a `<style>`'s sheet (CSS-in-JS libraries do) are written to the DOM
//! ([`pageon_dom::Dom::set_cssom_text`]), where layout applies them instead of its text.
//!
//! A sheet is a list of rule texts in the realm. A document or shadow root keeps
//! the array the page set or read (`ObservableArray` semantics: `push` works, the array keeps
//! its identity); after each task the realm writes each tree's adopted sheet texts into the DOM
//! ([`pageon_dom::Dom::set_adopted`]), where layout applies them after the tree's own sheets.

use std::cell::OnceCell;
use std::rc::Rc;
use std::sync::Arc;

use pageon_dom::NodeId;
use pageon_style::Declarations;

use crate::cv::{Cx, Error, Obj, R, Value};
use crate::generated::{CSSStyleSheetInit, Iface};
use crate::realm::Slot;

/// A sheet's rules and their joined text, which all trees adopting it share. Changed rules
/// make a new sheet, so the text always fits.
#[derive(Debug)]
struct Sheet {
    rules: Rc<Vec<String>>,
    /// Their length together.
    bytes: usize,
    text: OnceCell<Arc<str>>,
}

/// A change of a sheet's rules.
enum Edit {
    Insert(usize, String),
    Remove(usize),
    Replace(usize, String),
    All(Vec<String>),
}

impl Edit {
    fn apply(self, rules: &mut Vec<String>) {
        match self {
            Edit::Insert(i, r) => rules.insert(i.min(rules.len()), r),
            Edit::Remove(i) if i < rules.len() => drop(rules.remove(i)),
            Edit::Replace(i, r) if i < rules.len() => rules[i] = r,
            Edit::Remove(_) | Edit::Replace(..) => {}
            Edit::All(all) => *rules = all,
        }
    }
}

impl Sheet {
    fn new(rules: Vec<String>) -> Self {
        Self {
            bytes: rules.iter().map(String::len).sum(),
            rules: Rc::new(rules),
            text: OnceCell::new(),
        }
    }

    /// The bytes of its rules after `edit`.
    fn bytes_after(&self, edit: &Edit) -> usize {
        let len = |i: &usize| self.rules.get(*i).map_or(0, String::len);
        match edit {
            Edit::Insert(_, r) => self.bytes + r.len(),
            Edit::Remove(i) => self.bytes - len(i),
            Edit::Replace(i, r) => self.bytes - len(i) + r.len(),
            Edit::All(rules) => rules.iter().map(String::len).sum(),
        }
    }

    fn edit(&mut self, edit: Edit) {
        self.bytes = self.bytes_after(&edit);
        edit.apply(Rc::make_mut(&mut self.rules));
        self.text = OnceCell::new();
    }

    fn text(&self) -> Arc<str> {
        self.text
            .get_or_init(|| self.rules.join("\n").into())
            .clone()
    }
}

/// The realm's sheets and the trees adopting them.
#[derive(Debug, Default)]
pub struct Sheets {
    sheets: Vec<Sheet>,
    adopters: Vec<Adopter>,
    /// The document has older rules than these: [`flush`] writes them.
    stale: bool,
    /// Sheets of `<style>` and `<link>` elements, by sheet index.
    owned: std::collections::HashMap<usize, Owned>,
    by_node: std::collections::HashMap<NodeId, usize>,
    /// The `cssRules` object of each sheet object and of each rule with rules (slab ids).
    rule_lists: std::collections::HashMap<u32, u32>,
    /// The `media` object of each sheet or rule object that was asked for it.
    media_lists: std::collections::HashMap<u32, u32>,
    /// The rules last split from the text of a rule object, with that text.
    groups: std::collections::HashMap<u32, (String, Rc<Vec<String>>)>,
    /// The objects of the rule at an index of a sheet or rule object: the rule, then its
    /// `style`.
    rules: std::collections::HashMap<(u32, u32), [Option<u32>; 2]>,
}

impl Sheets {
    /// Elements whose sheet a script saw.
    pub(crate) fn nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.by_node.keys().copied()
    }
}

/// A tree with `adoptedStyleSheets`.
#[derive(Debug)]
struct Adopter {
    root: NodeId,
    array: v8::Global<v8::Array>,
    /// The sheets in it, when it was read last.
    sheets: Vec<usize>,
}

/// An element's sheet.
#[derive(Debug)]
struct Owned {
    node: NodeId,
    /// A `<link>`'s sheet: its rules are not readable here.
    link: bool,
    /// The element text the rules come from.
    text: String,
    /// A script changed the rules.
    changed: bool,
    disabled: bool,
}

impl Sheets {
    /// Bytes of rule text held.
    pub fn bytes(&self) -> usize {
        self.sheets.iter().map(|s| s.bytes).sum()
    }
}

/// Splits CSS into top-level rules (statements up to `;` or a block).
fn split(css: &str) -> Vec<String> {
    let b = css.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut start, mut depth) = (0, 0, 0usize);
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = css[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
                continue;
            }
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    out.push(css[start..=i].trim().to_string());
                    start = i + 1;
                }
            }
            b';' if depth == 0 => {
                out.push(css[start..=i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    // The end of the text closes what is open, or it would take in the rule after it.
    let rest = css[start.min(css.len())..].trim();
    if !rest.is_empty() {
        out.push(rest.to_string() + &"}".repeat(depth));
    }
    out.retain(|r| !r.is_empty());
    out
}

/// Where the block of a rule begins, outside comments, strings and brackets.
fn brace(rule: &str) -> Option<usize> {
    let b = rule.as_bytes();
    let (mut i, mut depth) = (0, 0usize);
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += rule[i + 2..].find("*/")? + 4;
                continue;
            }
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'\\' => i += 1,
            b'[' | b'(' => depth += 1,
            b']' | b')' => depth = depth.saturating_sub(1),
            b'{' if depth == 0 => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// The selectors of a rule, its declarations, and the rules nested in it.
fn parts(rule: &str) -> Option<(&str, Vec<String>, Vec<String>)> {
    let at = brace(rule)?;
    let body = rule[at + 1..].trim_end();
    let body = body.strip_suffix('}').unwrap_or(body);
    let (nested, own) = split(body).into_iter().partition(|s| s.ends_with('}'));
    Some((rule[..at].trim(), own, nested))
}

/// The declarations of a style rule.
pub(crate) fn declarations(cx: &mut Cx<'_, '_, '_>, sheet: u32, i: u32) -> R<Declarations> {
    let rules = rules_of(cx, sheet)?;
    Ok(rules
        .get(i as usize)
        .and_then(|r| parts(r))
        .map(|(_, own, _)| Declarations::parse(&own.join(" ")))
        .unwrap_or_default())
}

/// Writes one rule of a sheet: its selectors and declarations; nested rules stay.
fn rewrite(
    cx: &mut Cx<'_, '_, '_>,
    sheet: u32,
    i: u32,
    selectors: Option<&str>,
    block: Option<&Declarations>,
) -> R<()> {
    let rules = rules_of(cx, sheet)?;
    let Some((of, own, nested)) = rules.get(i as usize).and_then(|r| parts(r)) else {
        return Ok(());
    };
    let own = block.map_or_else(|| own.join(" "), Declarations::css);
    let text = whole(selectors.unwrap_or(of), &own, &nested);
    change(cx, sheet, Edit::Replace(i as usize, text)).map(drop)
}

/// The text of a rule with these parts.
fn whole(of: &str, own: &str, nested: &[String]) -> String {
    if of.starts_with('@') && own.is_empty() {
        return format!("{of} {{\n  {}\n}}", nested.join("\n  "));
    }
    format!("{of} {{ {own} {} }}", nested.join(" "))
}

/// Changes the rules of a sheet object, or those in a rule object: then the text of that rule
/// changes in what holds it, up to the sheet. `false`: the document's cap refused it.
fn change(cx: &mut Cx<'_, '_, '_>, holder: u32, to: Edit) -> R<bool> {
    let place = place(cx, holder);
    let Some((parent, i)) = place else {
        let k = sheet_of(cx, Obj::Slab(holder))?;
        return edit(cx, k, to);
    };
    let outer = rules_of(cx, parent)?;
    let Some((of, own, _)) = outer.get(i as usize).and_then(|r| parts(r)) else {
        return Ok(false);
    };
    let mut rules = rules_of(cx, holder)?;
    // The kept copy goes first, so that the change is made in place.
    cx.st().sheets.groups.remove(&holder);
    to.apply(Rc::make_mut(&mut rules));
    let text = whole(of, &own.join(" "), &rules);
    let kept = change(cx, parent, Edit::Replace(i as usize, text.clone()))?;
    if kept {
        keep_group(cx, holder, text, rules);
    }
    Ok(kept)
}

/// Most rules whose rules are kept split.
const MAX_GROUPS: usize = 32;

fn keep_group(cx: &Cx<'_, '_, '_>, holder: u32, text: String, rules: Rc<Vec<String>>) {
    let groups = &mut cx.st().sheets.groups;
    if groups.len() >= MAX_GROUPS {
        groups.clear();
    }
    groups.insert(holder, (text, rules));
}

/// What holds a rule object, and its index there; `None` for a sheet object.
fn place(cx: &Cx<'_, '_, '_>, holder: u32) -> Option<(u32, u32)> {
    match cx.st().slot(holder) {
        Some(Slot::Rule(parent, i)) => Some((*parent, *i)),
        _ => None,
    }
}

/// Replaces the declarations of a style rule.
pub(crate) fn set_declarations(
    cx: &mut Cx<'_, '_, '_>,
    sheet: u32,
    i: u32,
    to: &Declarations,
) -> R<()> {
    rewrite(cx, sheet, i, None, Some(to))
}

/// The object of the rule at `i` (`which` 0) or of its `style` (1).
fn rule_object(cx: &mut Cx<'_, '_, '_>, sheet: u32, i: u32, which: usize, iface: Iface) -> Obj {
    let key = (sheet, i);
    let known = cx.st().sheets.rules.get(&key).and_then(|o| o[which]);
    if let Some(id) = known
        && cx.st().slab.get(id as usize).map(|e| e.iface) == Some(iface)
    {
        return Obj::Slab(id);
    }
    let slot = if which == 0 {
        Slot::Rule(sheet, i)
    } else {
        Slot::RuleStyle(sheet, i)
    };
    let o = cx.alloc(iface, slot);
    if let Obj::Slab(id) = o {
        cx.st().sheets.rules.entry(key).or_default()[which] = Some(id);
    }
    o
}

/// The rule at `i` of a sheet object, or of a rule object with rules.
pub(crate) fn rule(cx: &mut Cx<'_, '_, '_>, holder: u32, i: u32) -> R<Obj> {
    let rules = rules_of(cx, holder)?;
    let text = rules
        .get(i as usize)
        .map(String::as_str)
        .unwrap_or_default();
    let keyframes = matches!(
        cx.st().slab.get(holder as usize).map(|e| e.iface),
        Some(Iface::CSSKeyframesRule)
    );
    let block = brace(text).is_some();
    let iface = match at_word(text).as_str() {
        _ if keyframes => Iface::CSSKeyframeRule,
        "" => Iface::CSSStyleRule,
        "@import" => Iface::CSSImportRule,
        "@media" => Iface::CSSMediaRule,
        "@font-face" => Iface::CSSFontFaceRule,
        "@keyframes" | "@-webkit-keyframes" => Iface::CSSKeyframesRule,
        "@supports" => Iface::CSSSupportsRule,
        "@layer" if block => Iface::CSSLayerBlockRule,
        "@layer" => Iface::CSSLayerStatementRule,
        "@container" => Iface::CSSContainerRule,
        "@property" => Iface::CSSPropertyRule,
        _ if block && !parts(text).is_some_and(|p| p.2.is_empty()) => Iface::CSSGroupingRule,
        _ => Iface::CSSRule,
    };
    Ok(rule_object(cx, holder, i, 0, iface))
}

/// The at-keyword a rule starts with, in lower case; empty for a style rule.
fn at_word(rule: &str) -> String {
    let rule = rule.trim_start();
    if !rule.starts_with('@') {
        return String::new();
    }
    let end = rule
        .find(|c: char| c.is_whitespace() || matches!(c, '{' | '(' | ';' | '"' | '\''))
        .unwrap_or(rule.len());
    rule[..end].to_ascii_lowercase()
}

/// What stands between a rule's at-keyword and its block.
fn prelude(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
    let text = css_rule::get_css_text(cx, this)?;
    let end = brace(&text).unwrap_or_else(|| text.trim_end().trim_end_matches(';').len());
    let word = at_word(&text).len();
    Ok(text.get(word..end).unwrap_or_default().trim().to_string())
}

/// Gives the rule `this` another prelude.
fn set_prelude(cx: &mut Cx<'_, '_, '_>, this: Obj, to: &str) -> R<()> {
    let (holder, i) = css_rule::at(cx, this)?;
    let word = at_word(&css_rule::get_css_text(cx, this)?);
    rewrite(cx, holder, i, Some(format!("{word} {to}").trim()), None)
}

/// The `cssRules` object of a sheet or rule object.
fn rule_list(cx: &mut Cx<'_, '_, '_>, holder: u32) -> Obj {
    if let Some(&l) = cx.st().sheets.rule_lists.get(&holder) {
        return Obj::Slab(l);
    }
    let l = cx.alloc(Iface::CSSRuleList, Slot::RuleList(holder));
    if let Obj::Slab(id) = l {
        cx.st().sheets.rule_lists.insert(holder, id);
    }
    l
}

/// `insertRule` of the interface `of`.
fn insert(cx: &mut Cx<'_, '_, '_>, holder: u32, rule: &str, index: u32, of: &str) -> R<u32> {
    let len = rules_of(cx, holder)?.len();
    let i = index as usize;
    if i > len {
        return Err(Error::dom(
            "IndexSizeError",
            format!(
                "Failed to execute 'insertRule' on '{of}': The index provided ({index}) is larger than the maximum index ({len})."
            ),
        ));
    }
    if is_import(rule.trim_start()) {
        return Err(Error::dom(
            "SyntaxError",
            format!("Failed to execute 'insertRule' on '{of}': Can't insert @import rules here."),
        ));
    }
    // One rule: a block, or a statement such as `@layer a;`.
    let mut parsed = split(rule);
    let one = parsed
        .pop()
        .filter(|r| parsed.is_empty() && (r.starts_with('@') || brace(r).is_some_and(|at| at > 0)));
    let Some(one) = one else {
        return Err(Error::dom(
            "SyntaxError",
            format!("Failed to execute 'insertRule' on '{of}': Failed to parse the rule '{rule}'."),
        ));
    };
    if change(cx, holder, Edit::Insert(i, one))? && i < len {
        shift(cx, holder, index, false);
    }
    Ok(index)
}

/// `deleteRule` of the interface `of`.
fn delete(cx: &mut Cx<'_, '_, '_>, holder: u32, index: u32, of: &str) -> R<()> {
    let len = rules_of(cx, holder)?.len();
    if index as usize >= len {
        return Err(Error::dom(
            "IndexSizeError",
            format!(
                "Failed to execute 'deleteRule' on '{of}': The index provided ({index}) is larger than the maximum index ({}).",
                len.saturating_sub(1)
            ),
        ));
    }
    change(cx, holder, Edit::Remove(index as usize))?;
    shift(cx, holder, index, true);
    Ok(())
}

/// `CSSGroupingRule`: the rules in a rule.
pub mod css_grouping_rule {
    use super::*;

    pub fn get_css_rules(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        css_rule::at(cx, this)?;
        Ok(rule_list(cx, this.slab()?))
    }

    pub fn insert_rule(cx: &mut Cx<'_, '_, '_>, this: Obj, rule: String, index: u32) -> R<u32> {
        css_rule::at(cx, this)?;
        insert(cx, this.slab()?, &rule, index, "CSSGroupingRule")
    }

    pub fn delete_rule(cx: &mut Cx<'_, '_, '_>, this: Obj, index: u32) -> R<()> {
        css_rule::at(cx, this)?;
        delete(cx, this.slab()?, index, "CSSGroupingRule")
    }
}

/// `CSSConditionRule`.
pub mod css_condition_rule {
    use super::*;

    pub fn get_condition_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        prelude(cx, this)
    }
}

/// `CSSMediaRule`.
pub mod css_media_rule {
    use super::*;

    pub fn get_media(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        Ok(media_list(cx, this.slab()?))
    }

    pub fn get_matches(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        let query = prelude(cx, this)?;
        Ok(pageon_layout::media_query(cx.st().viewport, &query).1)
    }
}

/// The `media` object of a sheet or `@media` rule object.
fn media_list(cx: &mut Cx<'_, '_, '_>, holder: u32) -> Obj {
    if let Some(&l) = cx.st().sheets.media_lists.get(&holder) {
        return Obj::Slab(l);
    }
    let l = cx.alloc(Iface::MediaList, Slot::MediaList(holder));
    if let Obj::Slab(id) = l {
        cx.st().sheets.media_lists.insert(holder, id);
    }
    l
}

/// `MediaList`: the queries of a sheet's element or of an `@media` rule.
pub mod media_list {
    use super::*;

    /// The rule object it belongs to, or the element of the sheet object.
    fn of(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Result<Obj, Option<NodeId>>> {
        let holder = match cx.st().slot(this.slab()?) {
            Some(Slot::MediaList(h)) => *h,
            _ => return Err(Error::Type("Illegal invocation".into())),
        };
        if place(cx, holder).is_some() {
            return Ok(Ok(Obj::Slab(holder)));
        }
        let k = sheet_of(cx, Obj::Slab(holder))?;
        Ok(Err(cx.st().sheets.owned.get(&k).map(|o| o.node)))
    }

    pub fn get_media_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(match of(cx, this)? {
            Ok(rule) => prelude(cx, rule)?,
            Err(node) => {
                let dom = cx.dom();
                let media = node.and_then(|n| dom.get(n)?.attr("media"));
                media.unwrap_or_default().trim().to_string()
            }
        })
    }

    pub fn set_media_text(cx: &mut Cx<'_, '_, '_>, this: Obj, to: String) -> R<()> {
        match of(cx, this)? {
            Ok(rule) => set_prelude(cx, rule, &to),
            Err(Some(node)) => {
                crate::dom::element::set_attribute(cx, Obj::Node(node), "media".into(), to)
            }
            Err(None) => Ok(()),
        }
    }

    fn queries(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<String>> {
        let text = get_media_text(cx, this)?;
        let all = text.split(',').map(|q| q.trim().to_string());
        Ok(all.filter(|q| !q.is_empty()).collect())
    }

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(u32::try_from(queries(cx, this)?.len()).unwrap_or(u32::MAX))
    }

    pub fn item(cx: &mut Cx<'_, '_, '_>, this: Obj, i: u32) -> R<Option<String>> {
        Ok(queries(cx, this)?.into_iter().nth(i as usize))
    }
}

/// `CSSLayerBlockRule`.
pub mod css_layer_block_rule {
    use super::*;

    pub fn get_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        prelude(cx, this)
    }
}

/// `CSSContainerRule`.
pub mod css_container_rule {
    use super::*;

    pub fn get_container_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let text = prelude(cx, this)?;
        let word = text.split([' ', '(']).next().unwrap_or_default();
        let word = if word == "not" { "" } else { word };
        Ok(word.to_string())
    }

    pub fn get_container_query(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let name = get_container_name(cx, this)?;
        Ok(prelude(cx, this)?[name.len()..].trim().to_string())
    }
}

/// `CSSKeyframesRule`.
pub mod css_keyframes_rule {
    use super::*;

    pub fn get_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let name = prelude(cx, this)?;
        Ok(name.trim_matches(['"', '\'']).to_string())
    }

    pub fn set_name(cx: &mut Cx<'_, '_, '_>, this: Obj, to: String) -> R<()> {
        set_prelude(cx, this, &to)
    }

    pub fn get_css_rules(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        css_grouping_rule::get_css_rules(cx, this)
    }

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(u32::try_from(rules_of(cx, this.slab()?)?.len()).unwrap_or(u32::MAX))
    }

    pub fn append_rule(cx: &mut Cx<'_, '_, '_>, this: Obj, rule: String) -> R<()> {
        let end = get_length(cx, this)?;
        // One that does not parse is left out, without an error (CSS Animations).
        if let [_] = split(&rule).as_slice() {
            insert(cx, this.slab()?, &rule, end, "CSSKeyframesRule")?;
        }
        Ok(())
    }

    /// The last rule with this key (`from` is `0%`).
    fn find(cx: &mut Cx<'_, '_, '_>, this: Obj, key: &str) -> R<Option<u32>> {
        let key = css_keyframe_rule::key(key);
        let rules = rules_of(cx, this.slab()?)?;
        let at = rules
            .iter()
            .rposition(|r| parts(r).is_some_and(|p| css_keyframe_rule::key(p.0) == key));
        Ok(at.and_then(|i| u32::try_from(i).ok()))
    }

    pub fn delete_rule(cx: &mut Cx<'_, '_, '_>, this: Obj, key: String) -> R<()> {
        match find(cx, this, &key)? {
            Some(i) => delete(cx, this.slab()?, i, "CSSKeyframesRule"),
            None => Ok(()),
        }
    }

    pub fn find_rule(cx: &mut Cx<'_, '_, '_>, this: Obj, key: String) -> R<Option<Obj>> {
        match find(cx, this, &key)? {
            Some(i) => rule(cx, this.slab()?, i).map(Some),
            None => Ok(None),
        }
    }
}

/// `CSSKeyframeRule`.
pub mod css_keyframe_rule {
    use super::*;

    /// A key as `keyText` gives it: percentages.
    pub(super) fn key(text: &str) -> String {
        let one = |k: &str| match k.trim().to_ascii_lowercase().as_str() {
            "from" => "0%".to_string(),
            "to" => "100%".to_string(),
            k => k.to_string(),
        };
        text.split(',').map(one).collect::<Vec<_>>().join(", ")
    }

    pub fn get_key_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let text = css_rule::get_css_text(cx, this)?;
        Ok(parts(&text).map(|p| key(p.0)).unwrap_or_default())
    }

    pub fn set_key_text(cx: &mut Cx<'_, '_, '_>, this: Obj, to: String) -> R<()> {
        let (holder, i) = css_rule::at(cx, this)?;
        rewrite(cx, holder, i, Some(&to), None)
    }

    pub fn get_style(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        css_style_rule::get_style(cx, this)
    }
}

/// `CSSFontFaceRule`.
pub mod css_font_face_rule {
    use super::*;

    pub fn get_style(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        css_style_rule::get_style(cx, this)
    }
}

/// `CSSImportRule`.
pub mod css_import_rule {
    use super::*;

    pub fn get_href(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let text = prelude(cx, this)?;
        let url = match text.get(..4) {
            Some(f) if f.eq_ignore_ascii_case("url(") => text[4..].split(')').next(),
            _ => text.split_whitespace().next(),
        };
        Ok(url
            .unwrap_or_default()
            .trim()
            .trim_matches(['"', '\''])
            .to_string())
    }
}

/// `CSSPropertyRule`.
pub mod css_property_rule {
    use super::*;

    /// A descriptor of the rule's block.
    fn descriptor(cx: &mut Cx<'_, '_, '_>, this: Obj, name: &str) -> R<Option<String>> {
        let text = css_rule::get_css_text(cx, this)?;
        let own = parts(&text).map(|p| p.1).unwrap_or_default();
        Ok(own.iter().find_map(|d| {
            let (n, v) = d.split_once(':')?;
            let v = v.trim().trim_end_matches(';').trim_end();
            (n.trim().eq_ignore_ascii_case(name)).then(|| v.to_string())
        }))
    }

    pub fn get_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        prelude(cx, this)
    }

    pub fn get_syntax(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let v = descriptor(cx, this, "syntax")?.unwrap_or_default();
        Ok(v.trim_matches(['"', '\'']).to_string())
    }

    pub fn get_inherits(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        Ok(descriptor(cx, this, "inherits")?.as_deref() == Some("true"))
    }

    pub fn get_initial_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        descriptor(cx, this, "initial-value")
    }
}

/// `CSSStyleRule`.
pub mod css_style_rule {
    use super::*;

    pub fn get_selector_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let (s, i) = css_rule::at(cx, this)?;
        let rules = rules_of(cx, s)?;
        let text = rules.get(i as usize).and_then(|r| parts(r)).map(|p| p.0);
        let text = text.unwrap_or_default();
        Ok(pageon_style::selector_text(text).unwrap_or_else(|| text.to_owned()))
    }

    /// Selectors that do not parse change nothing (CSSOM).
    pub fn set_selector_text(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let (s, i) = css_rule::at(cx, this)?;
        match pageon_style::selector_text(&v) {
            Some(text) => rewrite(cx, s, i, Some(&text), None),
            None => Ok(()),
        }
    }

    pub fn get_style(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let (s, i) = css_rule::at(cx, this)?;
        Ok(rule_object(cx, s, i, 1, Iface::CSSStyleProperties))
    }
}

fn is_import(rule: &str) -> bool {
    rule.get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("@import"))
}

fn sheet_of(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<usize> {
    let i = match cx.st().slot(this.slab()?) {
        Some(Slot::Sheet(i)) => *i as usize,
        _ => return Err(Error::Type("Illegal invocation".into())),
    };
    refresh(cx, i);
    Ok(i)
}

/// A `<link>`'s rules: not readable (Chrome refuses them across origins; pageon keeps a
/// link's CSS outside the page).
fn readable(cx: &Cx<'_, '_, '_>, sheet: usize, what: &str) -> R<()> {
    if cx.st().sheets.owned.get(&sheet).is_some_and(|o| o.link) {
        return Err(Error::dom(
            "SecurityError",
            format!("Failed to {what}: Cannot access rules"),
        ));
    }
    Ok(())
}

/// The text of a `<style>`.
fn style_text(cx: &Cx<'_, '_, '_>, node: NodeId) -> String {
    let dom = cx.dom();
    dom.children(node)
        .filter_map(|c| match dom.get(c).map(|n| &n.data) {
            Some(pageon_dom::NodeData::Text(t)) => Some(t.to_string()),
            _ => None,
        })
        .collect()
}

/// Brings an element's sheet up to date with its text: rules a script inserted hold until
/// the text changes, which starts the sheet over (as a new sheet in browsers).
fn refresh(cx: &mut Cx<'_, '_, '_>, sheet: usize) {
    let Some((node, link, text, changed)) = cx
        .st()
        .sheets
        .owned
        .get(&sheet)
        .map(|o| (o.node, o.link, o.text.clone(), o.changed))
    else {
        return;
    };
    if link {
        return;
    }
    let now = style_text(cx, node);
    let dropped = changed && !cx.st().sheets.stale && cx.dom().cssom_text(node).is_none();
    if now == text && !dropped {
        return;
    }
    let rules = split(&now);
    {
        let mut st = cx.st();
        st.sheets.sheets[sheet] = Sheet::new(rules);
        if let Some(o) = st.sheets.owned.get_mut(&sheet) {
            o.text = now;
            o.changed = false;
        }
    }
    cx.st().sheets.stale = true;
}

/// Writes what scripts changed of the sheets to the document. The next style or layout read
/// does it, so a thousand `insertRule` calls write the text once.
pub(crate) fn flush(realm: &crate::realm::Realm) {
    let (Ok(mut st), Ok(mut dom)) = (realm.st.try_borrow_mut(), realm.dom.try_borrow_mut()) else {
        return;
    };
    let st = &mut *st;
    if !std::mem::take(&mut st.sheets.stale) {
        return;
    }
    let sheets = &st.sheets;
    let mut wrote = false;
    for (i, o) in sheets.owned.iter().filter(|(_, o)| !o.link) {
        // While its own text applies, there is none.
        let css = if o.disabled {
            Some("".into())
        } else {
            o.changed.then(|| sheets.sheets[*i].text())
        };
        if dom.cssom_text(o.node) != css.as_deref() {
            dom.set_cssom_text(o.node, css.map(|c| c.to_string()));
            wrote = true;
        }
    }
    for a in &sheets.adopters {
        let texts: Vec<Arc<str>> = a
            .sheets
            .iter()
            .filter_map(|&k| sheets.sheets.get(k))
            .map(Sheet::text)
            .collect();
        // The same text by address is the same: nothing is read while no sheet changes.
        if dom.adopted(a.root) != texts.as_slice() {
            dom.set_adopted(a.root, texts);
            wrote = true;
        }
    }
    if wrote {
        st.mutations += 1;
    }
}

/// The sheet of a connected `<style>`, or of a `<link rel=stylesheet href>`; `None` otherwise.
pub(crate) fn sheet_for(cx: &mut Cx<'_, '_, '_>, node: NodeId) -> R<Option<Obj>> {
    let (style, link) = {
        let dom = cx.dom();
        let Some(n) = dom.get(node) else {
            return Ok(None);
        };
        let link = n.is_html("link")
            && n.attr("href").is_some()
            && n.attr("rel").is_some_and(|r| {
                r.split_ascii_whitespace()
                    .any(|t| t.eq_ignore_ascii_case("stylesheet"))
            });
        (n.is_html("style"), link)
    };
    if !(style || link) || !cx.dom().is_connected(node) {
        return Ok(None);
    }
    let found = cx.st().sheets.by_node.get(&node).copied();
    let i = match found {
        Some(i) => i,
        None => {
            let text = if style {
                style_text(cx, node)
            } else {
                String::new()
            };
            let mut st = cx.st();
            st.sheets.sheets.push(Sheet::new(split(&text)));
            let i = st.sheets.sheets.len() - 1;
            st.sheets.owned.insert(
                i,
                Owned {
                    node,
                    link,
                    text,
                    changed: false,
                    disabled: false,
                },
            );
            st.sheets.by_node.insert(node, i);
            i
        }
    };
    refresh(cx, i);
    let slot = Slot::Sheet(u32::try_from(i).unwrap_or(u32::MAX));
    Ok(Some(super::same(
        cx,
        node,
        "sheet",
        Iface::CSSStyleSheet,
        slot,
    )))
}

/// The sheets of a tree's `<style>` and `<link rel=stylesheet>` elements, in tree order.
fn tree_sheets(cx: &mut Cx<'_, '_, '_>, root: NodeId) -> R<Vec<Obj>> {
    let nodes: Vec<NodeId> = {
        let dom = cx.dom();
        dom.traverse(root)
            .filter_map(|e| match e {
                pageon_dom::Edge::Enter(id)
                    if dom
                        .get(id)
                        .is_some_and(|n| n.is_html("style") || n.is_html("link")) =>
                {
                    Some(id)
                }
                _ => None,
            })
            .collect()
    };
    let mut out = Vec::new();
    for n in nodes {
        if let Some(s) = sheet_for(cx, n)? {
            out.push(s);
        }
    }
    Ok(out)
}

/// `document.styleSheets` (or a shadow root's).
pub(crate) fn get_style_sheets(cx: &mut Cx<'_, '_, '_>, root: NodeId) -> R<Obj> {
    Ok(super::same(
        cx,
        root,
        "styleSheets",
        Iface::StyleSheetList,
        Slot::SheetList(root),
    ))
}

/// The rules of a sheet object, or of a rule object with rules, brought up to date.
fn rules_of(cx: &mut Cx<'_, '_, '_>, holder: u32) -> R<Rc<Vec<String>>> {
    let Some((parent, i)) = place(cx, holder) else {
        let i = sheet_of(cx, Obj::Slab(holder))?;
        readable(cx, i, "read the 'cssRules' property from 'CSSStyleSheet'")?;
        return Ok(cx.st().sheets.sheets[i].rules.clone());
    };
    let outer = rules_of(cx, parent)?;
    let Some(text) = outer.get(i as usize) else {
        return Ok(Rc::default());
    };
    if let Some((of, rules)) = cx.st().sheets.groups.get(&holder)
        && of == text
    {
        return Ok(rules.clone());
    }
    let rules = Rc::new(parts(text).map(|p| p.2).unwrap_or_default());
    keep_group(cx, holder, text.clone(), rules.clone());
    Ok(rules)
}

/// Changes a sheet's rules, within the per-document cap.
fn edit(cx: &mut Cx<'_, '_, '_>, sheet: usize, change: Edit) -> R<bool> {
    let (old, new) = {
        let st = cx.st();
        let s = &st.sheets.sheets[sheet];
        (s.bytes, s.bytes_after(&change))
    };
    if crate::dom::internals::side_bytes(cx) - old + new > crate::dom::internals::MAX_SIDE_BYTES {
        crate::dom::internals::refuse(
            cx,
            "sheets",
            "CSSStyleSheet: the document's stylesheets and form values exceed 16 MiB; the rules are not kept".into(),
        );
        return Ok(false);
    }
    cx.st().sheets.sheets[sheet].edit(change);
    let text = cx
        .st()
        .sheets
        .owned
        .get(&sheet)
        .map(|o| o.node)
        .map(|n| style_text(cx, n));
    if let Some(text) = text
        && let Some(o) = cx.st().sheets.owned.get_mut(&sheet)
    {
        o.text = text;
        o.changed = true;
    }
    read_adopted(cx);
    cx.st().sheets.stale = true;
    Ok(true)
}

/// Rules moved from the index `at` on, by one: the objects scripts hold of them move along,
/// and the one of a removed rule has none.
fn shift(cx: &Cx<'_, '_, '_>, sheet: u32, at: u32, removed: bool) {
    let mut st = cx.st();
    let moved: Vec<(u32, [Option<u32>; 2])> = {
        let rules = &mut st.sheets.rules;
        let keys: Vec<(u32, u32)> = rules
            .keys()
            .filter(|k| k.0 == sheet && k.1 >= at)
            .copied()
            .collect();
        keys.into_iter()
            .filter_map(|k| Some((k.1, rules.remove(&k)?)))
            .collect()
    };
    for (i, objects) in moved {
        let to = match removed {
            true if i == at => NONE,
            true => i - 1,
            false => i + 1,
        };
        for id in objects.into_iter().flatten() {
            if let Some(Slot::Rule(_, i) | Slot::RuleStyle(_, i)) = st.slot_mut(id) {
                *i = to;
            }
        }
        if to != NONE {
            st.sheets.rules.insert((sheet, to), objects);
        }
    }
}

/// The index of a rule that is in no sheet any more.
const NONE: u32 = u32::MAX;

/// Brings the document's sheets up to date (after each task and when trees adopt others).
pub(crate) fn sync(cx: &mut Cx<'_, '_, '_>) {
    let changed: Vec<usize> = cx
        .st()
        .sheets
        .owned
        .iter()
        .filter(|(_, o)| o.changed || o.disabled)
        .map(|(i, _)| *i)
        .collect();
    for i in changed {
        refresh(cx, i);
    }
    read_adopted(cx);
    flush(&cx.realm);
}

/// Reads the trees' `adoptedStyleSheets`, which scripts change in place.
fn read_adopted(cx: &mut Cx<'_, '_, '_>) {
    let arrays: Vec<v8::Global<v8::Array>> = {
        let st = cx.st();
        st.sheets.adopters.iter().map(|a| a.array.clone()).collect()
    };
    for (n, arr) in arrays.into_iter().enumerate() {
        let arr = v8::Local::new(cx.scope, &arr);
        let mut ids: Vec<usize> = Vec::new();
        for i in 0..arr.length() {
            let Some(v) = arr.get_index(cx.scope, i) else {
                continue;
            };
            if let Ok(Obj::Slab(s)) = crate::cv::obj(cx, v, Iface::CSSStyleSheet)
                && let Some(Slot::Sheet(k)) = cx.st().slot(s)
            {
                let k = *k as usize;
                // A sheet adopted twice applies once, at its later position.
                ids.retain(|&x| x != k);
                ids.push(k);
            }
        }
        let mut st = cx.st();
        if let Some(a) = st.sheets.adopters.get_mut(n)
            && a.sheets != ids
        {
            a.sheets = ids;
            st.sheets.stale = true;
        }
    }
}

/// `DocumentOrShadowRoot.adoptedStyleSheets`.
pub(crate) fn get_adopted(cx: &mut Cx<'_, '_, '_>, root: NodeId) -> R<Value> {
    let found = cx
        .st()
        .sheets
        .adopters
        .iter()
        .find(|a| a.root == root)
        .map(|a| a.array.clone());
    let arr = match found {
        Some(a) => a,
        None => {
            let a = v8::Array::new(cx.scope, 0);
            let g = v8::Global::new(cx.scope, a);
            cx.st().sheets.adopters.push(Adopter {
                root,
                array: g.clone(),
                sheets: Vec::new(),
            });
            g
        }
    };
    let local: v8::Local<v8::Value> = v8::Local::new(cx.scope, &arr).into();
    Ok(v8::Global::new(cx.scope, local))
}

pub(crate) fn set_adopted(cx: &mut Cx<'_, '_, '_>, root: NodeId, sheets: Vec<Obj>) -> R<()> {
    let items: Vec<v8::Local<v8::Value>> = sheets.into_iter().map(|s| cx.wrap(s).into()).collect();
    let arr = v8::Array::new_with_elements(cx.scope, &items);
    let g = v8::Global::new(cx.scope, arr);
    {
        let mut st = cx.st();
        st.sheets.adopters.retain(|a| a.root != root);
        st.sheets.adopters.push(Adopter {
            root,
            array: g,
            sheets: Vec::new(),
        });
        // Also when it adopts none now.
        st.sheets.stale = true;
    }
    sync(cx);
    Ok(())
}

/// `CSSStyleSheet` (constructed sheets only).
pub mod css_style_sheet {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, _options: CSSStyleSheetInit) -> R<Obj> {
        let i = {
            let mut st = cx.st();
            st.sheets.sheets.push(Sheet::new(Vec::new()));
            u32::try_from(st.sheets.sheets.len() - 1).unwrap_or(u32::MAX)
        };
        Ok(cx.alloc(Iface::CSSStyleSheet, Slot::Sheet(i)))
    }

    pub fn get_css_rules(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let me = this.slab()?;
        let i = sheet_of(cx, this)?;
        readable(cx, i, "read the 'cssRules' property from 'CSSStyleSheet'")?;
        Ok(rule_list(cx, me))
    }

    pub fn get_rules(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        get_css_rules(cx, this)
    }

    pub fn get_owner_rule(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Option<Obj>> {
        Ok(None)
    }

    pub fn replace_sync(cx: &mut Cx<'_, '_, '_>, this: Obj, text: String) -> R<()> {
        let sheet = sheet_of(cx, this)?;
        if cx.st().sheets.owned.contains_key(&sheet) {
            return Err(Error::dom(
                "NotAllowedError",
                "Failed to execute 'replaceSync' on 'CSSStyleSheet': Can't call replaceSync on non-constructed CSSStyleSheets.",
            ));
        }
        // A constructed sheet has no imports.
        let mut rules = split(&text);
        rules.retain(|r| !is_import(r));
        edit(cx, sheet, Edit::All(rules)).map(drop)
    }

    pub fn replace(cx: &mut Cx<'_, '_, '_>, this: Obj, text: String) -> R<Value> {
        replace_sync(cx, this, text)?;
        let resolver = v8::PromiseResolver::new(cx.scope)
            .ok_or_else(|| Error::Type("replace: no promise".into()))?;
        let w: v8::Local<v8::Value> = cx.wrap(this).into();
        resolver.resolve(cx.scope, w);
        let p: v8::Local<v8::Value> = resolver.get_promise(cx.scope).into();
        Ok(v8::Global::new(cx.scope, p))
    }

    pub fn insert_rule(cx: &mut Cx<'_, '_, '_>, this: Obj, rule: String, index: u32) -> R<u32> {
        let sheet = sheet_of(cx, this)?;
        readable(cx, sheet, "execute 'insertRule' on 'CSSStyleSheet'")?;
        insert(cx, this.slab()?, &rule, index, "CSSStyleSheet")
    }

    pub fn delete_rule(cx: &mut Cx<'_, '_, '_>, this: Obj, index: u32) -> R<()> {
        let sheet = sheet_of(cx, this)?;
        readable(cx, sheet, "execute 'deleteRule' on 'CSSStyleSheet'")?;
        delete(cx, this.slab()?, index, "CSSStyleSheet")
    }
}

/// `StyleSheet`.
pub mod style_sheet {
    use super::*;

    fn owner(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<(NodeId, bool)>> {
        let i = sheet_of(cx, this)?;
        Ok(cx.st().sheets.owned.get(&i).map(|o| (o.node, o.link)))
    }

    pub fn get_type_(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok("text/css".into())
    }

    pub fn get_href(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        match owner(cx, this)? {
            Some((n, true)) => crate::dom::html_link_element::get_href(cx, Obj::Node(n)).map(Some),
            _ => Ok(None),
        }
    }

    pub fn get_owner_node(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        Ok(owner(cx, this)?.map(|(n, _)| {
            let w = cx.wrap(Obj::Node(n));
            cx.keep(w.into())
        }))
    }

    pub fn get_media(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        Ok(media_list(cx, this.slab()?))
    }

    pub fn get_title(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        Ok(match owner(cx, this)? {
            Some((n, _)) => cx
                .dom()
                .get(n)
                .and_then(|e| e.attr("title"))
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            None => None,
        })
    }

    pub fn get_disabled(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        let i = sheet_of(cx, this)?;
        Ok(cx.st().sheets.owned.get(&i).is_some_and(|o| o.disabled))
    }

    pub fn set_disabled(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        let i = sheet_of(cx, this)?;
        if let Some(o) = cx.st().sheets.owned.get_mut(&i) {
            o.disabled = v;
        }
        cx.st().sheets.stale = true;
        Ok(())
    }
}

/// `LinkStyle`: `style.sheet`, `link.sheet`.
pub mod link_style {
    use super::*;

    pub fn get_sheet(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        sheet_for(cx, this.node()?)
    }
}

/// `StyleSheetList`.
pub mod style_sheet_list {
    use super::*;

    fn root(cx: &Cx<'_, '_, '_>, this: Obj) -> R<NodeId> {
        match cx.st().slot(this.slab()?) {
            Some(Slot::SheetList(r)) => Ok(*r),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        let r = root(cx, this)?;
        Ok(u32::try_from(tree_sheets(cx, r)?.len()).unwrap_or(u32::MAX))
    }

    pub fn item(cx: &mut Cx<'_, '_, '_>, this: Obj, i: u32) -> R<Option<Obj>> {
        let r = root(cx, this)?;
        Ok(tree_sheets(cx, r)?.get(i as usize).copied())
    }
}

/// `CSSRuleList`.
pub mod css_rule_list {
    use super::*;

    fn sheet(cx: &Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        match cx.st().slot(this.slab()?) {
            Some(Slot::RuleList(s)) => Ok(*s),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        let s = sheet(cx, this)?;
        Ok(u32::try_from(rules_of(cx, s)?.len()).unwrap_or(u32::MAX))
    }

    pub fn item(cx: &mut Cx<'_, '_, '_>, this: Obj, i: u32) -> R<Option<Obj>> {
        let s = sheet(cx, this)?;
        if i as usize >= rules_of(cx, s)?.len() {
            return Ok(None);
        }
        super::rule(cx, s, i).map(Some)
    }
}

/// `CSSRule`: its text, kind and sheet.
pub mod css_rule {
    use super::*;

    pub(super) fn at(cx: &Cx<'_, '_, '_>, this: Obj) -> R<(u32, u32)> {
        match cx.st().slot(this.slab()?) {
            Some(Slot::Rule(s, i)) => Ok((*s, *i)),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_css_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let (s, i) = at(cx, this)?;
        Ok(rules_of(cx, s)?
            .get(i as usize)
            .cloned()
            .unwrap_or_default())
    }

    /// Setting `cssText` does nothing (CSSOM).
    pub fn set_css_text(_cx: &mut Cx<'_, '_, '_>, _this: Obj, _v: String) -> R<()> {
        Ok(())
    }

    pub fn get_type_(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u16> {
        if cx.st().slab.get(this.slab()? as usize).map(|e| e.iface) == Some(Iface::CSSKeyframeRule)
        {
            return Ok(8);
        }
        Ok(kind(&get_css_text(cx, this)?))
    }

    /// The number of a kind of rule (`STYLE_RULE` is 1).
    fn kind(rule: &str) -> u16 {
        match at_word(rule).as_str() {
            "" => 1,
            "@import" => 3,
            "@media" => 4,
            "@font-face" => 5,
            "@page" => 6,
            "@keyframes" | "@-webkit-keyframes" => 7,
            "@namespace" => 10,
            "@supports" => 12,
            _ => 0,
        }
    }

    pub fn get_parent_style_sheet(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let mut at = Some(at(cx, this)?);
        let mut sheet = None;
        while let Some((holder, i)) = at {
            if i == NONE {
                return Ok(None);
            }
            sheet = Some(Obj::Slab(holder));
            at = place(cx, holder);
        }
        Ok(sheet)
    }

    pub fn get_parent_rule(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let (holder, i) = at(cx, this)?;
        let nested = i != NONE && place(cx, holder).is_some();
        Ok(nested.then_some(Obj::Slab(holder)))
    }
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn splits_top_level_rules() {
        assert_eq!(
            split("@import url(x.css); p { color: red } @media (x) { a { b: c } } /* } */ q{}"),
            vec![
                "@import url(x.css);",
                "p { color: red }",
                "@media (x) { a { b: c } }",
                "/* } */ q{}"
            ]
        );
        assert_eq!(
            split("a { content: '}' } b{}"),
            vec!["a { content: '}' }", "b{}"]
        );
    }
}
