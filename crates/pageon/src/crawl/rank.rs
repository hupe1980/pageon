//! Relevance for a query crawl: Okapi BM25 over short texts (a link's text, its `llms.txt`
//! description and its URL's words) to choose the next URL, and over the saved pages' Markdown
//! to order the index.
//!
//! Words are lower-cased runs of letters and digits of at least two characters; a trailing
//! plural `s` is dropped from words longer than three characters. Only the query's words are
//! counted, so a text costs one pass and the statistics one counter per query word.

use url::Url;

/// The longest query, in characters.
pub const MAX_QUERY_CHARS: usize = 200;
/// The most distinct words a query may have.
pub const MAX_QUERY_WORDS: usize = 16;

const K1: f64 = 1.2;
const B: f64 = 0.75;

/// The words of `text`.
pub fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(|w| {
            let mut w = w.to_lowercase();
            if w.chars().count() > 3 && w.ends_with('s') && !w.ends_with("ss") {
                w.pop();
            }
            w
        })
}

/// The words a URL contributes: its path (the host is the same for most of a crawl).
pub fn url_text(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_string(), |u| u.path().replace('%', " "))
}

/// A query: its distinct words, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    terms: Vec<String>,
}

/// One text's counts: occurrences of each query word, and its length in words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    /// Occurrences per query word.
    pub tf: Vec<u32>,
    /// Words in the text.
    pub len: u32,
}

impl Query {
    /// Parses `q`, refusing one that is too long or has no word.
    pub fn parse(q: &str) -> Result<Self, String> {
        if q.chars().count() > MAX_QUERY_CHARS {
            return Err(format!(
                "--query: at most {MAX_QUERY_CHARS} characters, e.g. \"rate limits\""
            ));
        }
        let mut terms: Vec<String> = Vec::new();
        for w in words(q) {
            if !terms.contains(&w) {
                terms.push(w);
            }
        }
        if terms.is_empty() {
            return Err(
                "--query: give at least one word of two or more letters or digits, e.g. \"rate limits\""
                    .into(),
            );
        }
        if terms.len() > MAX_QUERY_WORDS {
            return Err(format!("--query: at most {MAX_QUERY_WORDS} distinct words"));
        }
        Ok(Self { terms })
    }

    /// The query's words.
    pub fn terms(&self) -> &[String] {
        &self.terms
    }

    /// The counts of `text`.
    pub fn counts(&self, text: &str) -> Counts {
        let mut c = Counts {
            tf: vec![0; self.terms.len()],
            len: 0,
        };
        for w in words(text) {
            c.len = c.len.saturating_add(1);
            if let Some(i) = self.terms.iter().position(|t| *t == w) {
                c.tf[i] = c.tf[i].saturating_add(1);
            }
        }
        c
    }
}

/// Collection statistics: how many texts, their total length, and in how many each query word
/// occurs. Texts are added and removed as the frontier changes.
#[derive(Debug, Clone, Default)]
pub struct Stats {
    n: u64,
    total: u64,
    df: Vec<u64>,
}

impl Stats {
    /// Adds a text.
    pub fn add(&mut self, c: &Counts) {
        self.n += 1;
        self.total += u64::from(c.len);
        self.df.resize(c.tf.len().max(self.df.len()), 0);
        for (d, &t) in self.df.iter_mut().zip(&c.tf) {
            *d += u64::from(t > 0);
        }
    }

    /// Removes a text added before.
    pub fn remove(&mut self, c: &Counts) {
        self.n = self.n.saturating_sub(1);
        self.total = self.total.saturating_sub(u64::from(c.len));
        for (d, &t) in self.df.iter_mut().zip(&c.tf) {
            *d = d.saturating_sub(u64::from(t > 0));
        }
    }

    /// The BM25 score of a text with counts `c` in this collection.
    pub fn score(&self, c: &Counts) -> f64 {
        if self.n == 0 {
            return 0.0;
        }
        let n = self.n as f64;
        let avg = (self.total as f64 / n).max(1.0);
        let norm = K1 * (1.0 - B + B * f64::from(c.len) / avg);
        c.tf.iter()
            .zip(&self.df)
            .filter(|(t, _)| **t > 0)
            .map(|(&t, &df)| {
                let df = df as f64;
                let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
                let t = f64::from(t);
                idf * t * (K1 + 1.0) / (t + norm)
            })
            .sum()
    }
}

/// `x` rounded to two decimals, for records.
pub fn round(x: f64) -> f64 {
    // Not `-0`.
    (x * 100.0).round() / 100.0 + 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_queries() {
        let w: Vec<String> = words("Rate-limits & API keys: a b 2fa Straße pass").collect();
        assert_eq!(w, ["rate", "limit", "api", "key", "2fa", "straße", "pass"]);
        let q = Query::parse("Rate limits, rate LIMITS").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(q.terms(), ["rate", "limit"]);
        assert!(Query::parse("a ! ?").is_err());
        assert!(Query::parse(&"x".repeat(201)).is_err());
        let many: String = (0..17).map(|i| format!("w{i} ")).collect();
        assert!(Query::parse(&many).is_err());
        assert_eq!(
            url_text("https://a.test/docs/rate-limits?x=1"),
            "/docs/rate-limits"
        );
    }

    #[test]
    fn bm25_prefers_rare_matching_words_in_short_texts() {
        let q = Query::parse("rate limits").unwrap_or_else(|e| panic!("{e}"));
        let texts = [
            "Rate limits /docs/rate-limits",
            "Home /",
            "Pricing /pricing",
            "Limits and quotas for every plan, explained at length with many more words /docs/quotas",
            "Blog /blog",
        ];
        let counts: Vec<Counts> = texts.iter().map(|t| q.counts(t)).collect();
        let mut s = Stats::default();
        counts.iter().for_each(|c| s.add(c));
        let scores: Vec<f64> = counts.iter().map(|c| s.score(c)).collect();
        assert!(scores[0] > scores[3] && scores[3] > 0.0, "{scores:?}");
        assert_eq!(scores[1], 0.0);
        // Removing texts keeps the statistics consistent.
        s.remove(&counts[4]);
        s.add(&counts[4]);
        assert!((s.score(&counts[0]) - scores[0]).abs() < 1e-12);
        assert_eq!(round(1.23456), 1.23);
        assert!(round(-0.001).is_sign_positive());
    }
}
