//! Content that a server sends late and a line of script puts in its place.
//!
//! React streams a page: what is ready late comes in `<div hidden id="S:1">` at the end, and
//! an inline `$RC("B:1","S:1")` moves it where `<template id="B:1">` stands. Read without
//! scripts such a page is empty, so a document parsed without them does these moves itself.

use std::collections::{HashMap, HashSet};

use crate::{Dom, Edge, NodeData, NodeId};

impl Dom {
    /// Does the moves that the inline scripts of a streamed page name. Whether there were any.
    pub fn place_streamed(&mut self) -> bool {
        let mut ids = HashMap::new();
        let mut moves = Vec::new();
        for e in self.traverse(self.root()) {
            let Edge::Enter(id) = e else { continue };
            match self.get(id).map(|n| &n.data) {
                Some(NodeData::Element { .. }) => {
                    if let Some(name) = self.get(id).and_then(|n| n.attr("id"))
                        && name.contains(':')
                    {
                        ids.entry(name.to_owned()).or_insert(id);
                    }
                }
                Some(NodeData::Text(t))
                    if t.contains("$R")
                        && self
                            .parent(id)
                            .and_then(|p| self.get(p))
                            .is_some_and(|p| p.is_html("script")) =>
                {
                    calls(t, &mut moves);
                }
                _ => {}
            }
        }
        // With React's runtime in a file of its own no call is in the page: the numbers agree.
        let named: HashSet<String> = moves.iter().map(|(_, part)| part.clone()).collect();
        let mut rest: Vec<_> = ids
            .keys()
            .filter(|k| !named.contains(*k))
            .filter_map(|k| Some((format!("B:{}", k.strip_prefix("S:")?), k.clone())))
            .collect();
        rest.sort();
        moves.append(&mut rest);
        let mut moved = false;
        for (place, part) in moves {
            if let (Some(&place), Some(&part)) = (ids.get(&place), ids.get(&part)) {
                moved |= self.put(place, part).is_some();
            }
        }
        moved
    }

    /// Puts the children of `part` where the template `place` stands, instead of what was
    /// shown meanwhile: all up to the comment that ends it.
    fn put(&mut self, place: NodeId, part: NodeId) -> Option<()> {
        let parent = self.parent(place)?;
        let inside = |dom: &Self, mut n: NodeId| loop {
            if n == part {
                return true;
            }
            match dom.parent(n) {
                Some(p) => n = p,
                None => return false,
            }
        };
        if !self.get(place)?.is_html("template") || inside(self, place) {
            return None;
        }
        let comment = |dom: &Self, n: NodeId| match dom.get(n).map(|n| &n.data) {
            Some(NodeData::Comment(c)) => c.clone(),
            _ => String::new(),
        };
        let waits = self
            .prev_sibling(place)
            .is_some_and(|p| comment(self, p).starts_with('$'));
        let mut end = self.next_sibling(place);
        if waits {
            let mut depth = 0;
            while let Some(n) = end {
                match comment(self, n).as_str() {
                    "/$" if depth == 0 => break,
                    "/$" => depth -= 1,
                    "$" | "$?" | "$!" | "$~" => depth += 1,
                    _ => {}
                }
                let next = self.next_sibling(n);
                self.remove(n).ok()?;
                end = next;
            }
        }
        for c in self.children(part).collect::<Vec<_>>() {
            match end {
                Some(end) => self.insert_before(parent, c, end).ok()?,
                None => self.append(parent, c).ok()?,
            }
        }
        self.remove(place).ok()?;
        self.remove(part).ok()
    }
}

/// The moves in a script: `$RC(place, part)`, `$RR(place, part, …)`, `$RS(part, place)`.
fn calls(script: &str, moves: &mut Vec<(String, String)>) {
    let mut rest = script;
    while let Some(at) = rest.find("$R") {
        rest = &rest[at + 2..];
        let Some(args) = rest
            .strip_prefix(['C', 'R', 'S'])
            .and_then(|r| r.strip_prefix("(\""))
        else {
            continue;
        };
        let segment = rest.starts_with('S');
        let mut args = args.splitn(3, "\",\"");
        if let (Some(a), Some(b)) = (args.next(), args.next()) {
            let b = b.split('"').next().unwrap_or_default();
            if a.len() < 64 && b.len() < 64 {
                let (a, b) = (a.to_owned(), b.to_owned());
                moves.push(if segment { (b, a) } else { (a, b) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{ParseOptions, parse_document};

    fn placed(html: &str) -> String {
        let mut dom = parse_document(html, ParseOptions::default());
        dom.place_streamed();
        dom.text(dom.root())
    }

    #[test]
    fn what_comes_late_stands_in_its_place() {
        let t = placed(
            "<p>Top<main><!--$?--><template id=\"B:0\"></template><p>Loading<!--$--><b>x</b><!--/$--><!--/$--></main><p>End\
             <div hidden id=\"S:0\"><p>One<template id=\"P:1\"></template></div>\
             <div hidden id=\"S:1\"><p>Two</div>\
             <script>$RC=function(a,b){};$RS(\"S:1\",\"P:1\");$RC(\"B:0\",\"S:0\")</script>",
        );
        let at = |w: &str| t.find(w).unwrap_or_else(|| panic!("{w}: {t}"));
        assert!(
            at("Top") < at("One") && at("One") < at("Two") && at("Two") < at("End"),
            "{t}"
        );
        assert!(!t.contains("Loading"), "{t}");
    }

    #[test]
    fn without_a_call_the_numbers_agree() {
        let t = placed(
            "<main><!--$?--><template id=\"B:0\"></template>Loading<!--/$--></main>\
             <div hidden id=\"S:0\">Part</div>",
        );
        assert!(t.contains("Part") && !t.contains("Loading"), "{t}");
    }

    #[test]
    fn a_call_that_names_nothing_does_nothing() {
        for script in [
            "$RC(\"B:0\",\"S:9\")",
            "$RC(\"S:0\",\"S:0\")",
            "$RC(\"",
            "$RC(\"B:0\",\"",
        ] {
            let t = placed(&format!(
                "<main><!--$?--><template id=\"B:0\"></template>Loading<!--/$--></main>\
                 <div hidden id=\"S:7\">Part</div><script>{script}</script>"
            ));
            assert!(t.contains("Loading"), "{script}: {t}");
        }
        // Into itself, by a call and by equal numbers: it stays as it is.
        for (call, script) in [("$RC", "$RC(\"B:0\",\"S:0\")"), ("none", "")] {
            let t = placed(&format!(
                "<p>Top</p><div hidden id=\"S:0\">Part<!--$?--><template id=\"B:0\"></template>Loading<!--/$--></div>\
                 <script>{script}</script>"
            ));
            for kept in ["Top", "Part", "Loading"] {
                assert_eq!(t.matches(kept).count(), 1, "{call}, {kept}: {t}");
            }
        }
    }
}
