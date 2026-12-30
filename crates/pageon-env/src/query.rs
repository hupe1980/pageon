//! Reads that are sent as a `POST`: their question is too long for an address.

use crate::Request;
use serde::Deserialize;
use serde::de::IgnoredAny;

/// Longer bodies are not looked at.
const MAX_BODY: usize = 256 * 1024;

/// Whether a `POST` only asks: GraphQL requests of `query` operations, and the search calls
/// that search services document. A page may word a request as it likes, but the server that
/// gets it answers a query, as it answers a `GET`.
pub(crate) fn is_query(req: &Request) -> bool {
    if req.method != "POST" || req.body.len() > MAX_BODY {
        return false;
    }
    let Ok(url) = url::Url::parse(&req.url) else {
        return false;
    };
    // An operation named in the address is not the one the body shows.
    if url.query_pairs().any(|(k, _)| {
        [
            "query",
            "mutation",
            "id",
            "documentid",
            "doc_id",
            "queryid",
            "extensions",
            "_method",
        ]
        .contains(&k.to_ascii_lowercase().as_str())
    }) {
        return false;
    }
    let path: Vec<&str> = url.path().split('/').skip(1).collect();
    let algolia = url
        .domain()
        .is_some_and(|h| h.ends_with(".algolia.net") || h.ends_with(".algolianet.com"));
    if algolia {
        return matches!(path[..], ["1", "indexes", _, "query" | "queries"]);
    }
    // Across origins, a page needs the server's consent to send these types.
    if !has_type(req, &["application/json", "application/x-ndjson"]) {
        return false;
    }
    match path[..] {
        // Meilisearch.
        [.., "indexes", _, "search"] | [.., "multi-search"] => true,
        // Typesense.
        [.., "multi_search"] => true,
        // Elasticsearch, OpenSearch.
        [.., "_search" | "_msearch"] => true,
        _ => has_type(req, &["application/json"]) && is_graphql_query(&req.body),
    }
}

/// Whether the request has a content type, and only one of `types`.
fn has_type(req: &Request, types: &[&str]) -> bool {
    let mut named = req
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.split(';').next().unwrap_or_default().trim())
        .peekable();
    named.peek().is_some() && named.all(|t| types.iter().any(|a| t.eq_ignore_ascii_case(a)))
}

/// One GraphQL request (GraphQL over HTTP). Another member, or one named twice, makes it
/// something else.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    query: String,
    #[serde(rename = "operationName", default)]
    _operation_name: Option<IgnoredAny>,
    #[serde(rename = "variables", default)]
    _variables: Option<IgnoredAny>,
    #[serde(default)]
    extensions: Option<Extensions>,
}

/// What a server may take in place of the query: a stored document, by its hash.
#[derive(Deserialize)]
struct Extensions {
    #[serde(rename = "persistedQuery", default)]
    persisted: Option<Persisted>,
    #[serde(flatten)]
    others: std::collections::BTreeMap<String, IgnoredAny>,
}

#[derive(Deserialize)]
struct Persisted {
    #[serde(rename = "sha256Hash")]
    hash: String,
}

impl Operation {
    /// Whether the server that looks a document up gets the one that is written here.
    fn is_what_it_says(&self) -> bool {
        let Some(e) = &self.extensions else {
            return true;
        };
        let names_another = e.others.keys().any(|k| {
            let k = k.to_ascii_lowercase();
            k.contains("persisted") || k.contains("document") || k.contains("hash")
        });
        !names_another
            && e.persisted.as_ref().is_none_or(|p| {
                let digest =
                    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, self.query.as_bytes());
                let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
                p.hash.eq_ignore_ascii_case(&hex)
            })
    }
}

fn is_graphql_query(body: &[u8]) -> bool {
    let first = body.iter().find(|b| !b.is_ascii_whitespace());
    let operations: Vec<Operation> = match first {
        Some(b'{') => serde_json::from_slice(body).map(|o| vec![o]),
        Some(b'[') => serde_json::from_slice(body),
        _ => return false,
    }
    .unwrap_or_default();
    !operations.is_empty()
        && operations
            .iter()
            .all(|o| o.is_what_it_says() && only_queries(&o.query))
}

/// Whether a GraphQL document defines queries and fragments only. The server picks an
/// operation by its name, so one that writes makes the whole document a write.
fn only_queries(document: &str) -> bool {
    let b = document.as_bytes();
    let (mut i, mut depth, mut inside, mut queries) = (0, 0usize, false, 0);
    while i < b.len() {
        match b[i] {
            b'#' => {
                while i < b.len() && !matches!(b[i], b'\n' | b'\r') {
                    i += 1;
                }
                continue;
            }
            b'"' => {
                let Some(end) = string_end(b, i) else {
                    return false;
                };
                i = end;
                continue;
            }
            b'{' if !inside => {
                (inside, depth) = (true, 1);
                queries += 1;
            }
            b'{' | b'(' | b'[' => depth += 1,
            close @ (b'}' | b')' | b']') => {
                let Some(outer) = depth.checked_sub(1) else {
                    return false;
                };
                depth = outer;
                // The selection set ends the definition.
                inside = depth > 0 || close != b'}';
            }
            c if c == b'_' || c.is_ascii_alphabetic() => {
                let start = i;
                while i < b.len() && (b[i] == b'_' || b[i].is_ascii_alphanumeric()) {
                    i += 1;
                }
                if !inside {
                    match &b[start..i] {
                        b"query" => queries += 1,
                        b"fragment" => {}
                        _ => return false,
                    }
                    inside = true;
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    !inside && queries > 0
}

/// The index after the string or block string that starts at `i`.
fn string_end(b: &[u8], i: usize) -> Option<usize> {
    let block = b[i..].starts_with(b"\"\"\"");
    let mut i = i + if block { 3 } else { 1 };
    while i < b.len() {
        match b[i] {
            b'\\' if block && b[i + 1..].starts_with(b"\"\"\"") => i += 4,
            b'\\' if !block => i += 2,
            b'"' if !block => return Some(i + 1),
            b'"' if b[i..].starts_with(b"\"\"\"") => return Some(i + 3),
            b'\n' | b'\r' if !block => return None,
            _ => i += 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(url: &str, content_type: &str, body: &str) -> Request {
        let mut req = Request::get(url);
        req.method = "POST".into();
        req.headers
            .push(("Content-Type".into(), content_type.into()));
        req.body = body.into();
        req
    }

    fn graphql(document: &str) -> Request {
        let body =
            serde_json::json!({"operationName": null, "variables": {"q": "x"}, "query": document});
        post(
            "https://shop.test/graphql",
            "application/json; charset=utf-8",
            &body.to_string(),
        )
    }

    #[test]
    fn a_graphql_document_of_queries_is_a_read() {
        for document in [
            "{ me { name } }",
            "query { me }",
            "query Find($q: String = \"mutation\", $f: Filter = {a: [1]}) @live(if: {a: 1}) { find(q: $q) { ...F } }\nfragment F on Item { name }",
            "# mutation M { pay }\nquery Q { mutation: find(note: \"\"\"} mutation { \\\"\"\" }\"\"\") { id } }",
            "fragment mutation on Item { name } query A { a } query B { b }",
            "query A{a}query B{b}",
        ] {
            assert!(!graphql(document).is_write(), "{document}");
        }
        let batch = r#"[{"query":"{a}"},{"query":"query{b}","extensions":{"v":1}}]"#;
        assert!(!post("https://shop.test/api", "application/json", batch).is_write());
    }

    #[test]
    fn a_stored_document_counts_only_if_it_is_the_one_shown() {
        let hash = "0c5b1f5a2e2f0c0f3a1c6e6f7d1f0b8b0ed7d6a7a1b7c5d7e4a3b2c1d0e9f8a7";
        let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, b"{a}");
        let own: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        for (extensions, write) in [
            (
                serde_json::json!({"persistedQuery": {"version": 1, "sha256Hash": own}}),
                false,
            ),
            (
                serde_json::json!({"persistedQuery": {"version": 1, "sha256Hash": hash}}),
                true,
            ),
            (serde_json::json!({"persistedQuery": {"version": 1}}), true),
            (serde_json::json!({"documentId": "pay"}), true),
            (serde_json::json!({"trace": true}), false),
        ] {
            let body = serde_json::json!({"query": "{a}", "extensions": extensions}).to_string();
            let req = post("https://shop.test/graphql", "application/json", &body);
            assert_eq!(req.is_write(), write, "{body}");
        }
    }

    #[test]
    fn anything_else_is_a_write() {
        for document in [
            "",
            "# nothing",
            "mutation { pay }",
            "subscription { paid }",
            "query A { a } mutation B { pay }",
            "{ a }mutation B { pay }",
            "query A { a(s: \"{\") } mutation B { pay }",
            "query A { a(s: \"\\\"\") } mutation B { pay }",
            "query A { a } # x\rmutation B { pay }",
            "query A($a: I = {b: 1}) { a } mutation B { pay }",
            "query A { a",
            "query A { a(s: \"open) }",
            "query A",
            "fragment F on Item { name }",
            "} mutation { pay }",
            "type Query { a: Int }",
        ] {
            assert!(graphql(document).is_write(), "{document}");
        }
        for body in [
            r#"{"query":"{a}","amount":100}"#,
            r#"{"query":"{a}","query":"mutation{pay}"}"#,
            r#"[{"query":"{a}"},{"query":"mutation{pay}"}]"#,
            r#"{"operationName":"Find","extensions":{"persistedQuery":{"sha256Hash":"ab"}}}"#,
            r#"{"query":"music"}"#,
            "[]",
            "query=%7Ba%7D",
        ] {
            let req = post("https://shop.test/graphql", "application/json", body);
            assert!(req.is_write(), "{body}");
        }
        let ask = r#"{"query":"{a}"}"#;
        for address in [
            "https://shop.test/graphql?query=mutation%7Bpay%7D",
            "https://shop.test/graphql?Query=x",
            "https://shop.test/orders/5?_method=DELETE",
        ] {
            assert!(
                post(address, "application/json", ask).is_write(),
                "{address}"
            );
        }
        // Naming the operation of the body for a log is common.
        let named = "https://shop.test/graphql?operationName=Find";
        assert!(!post(named, "application/json", ask).is_write());
        for content_type in ["text/plain", "", "text/plain;a=application/json"] {
            assert!(post("https://shop.test/graphql", content_type, ask).is_write());
        }
        let mut twice = graphql("{a}");
        twice
            .headers
            .push(("content-type".into(), "text/plain".into()));
        assert!(twice.is_write(), "two types");
        let mut other = graphql("{a}");
        other.method = "PUT".into();
        assert!(other.is_write());
        let mut asks = graphql("{a}");
        asks.headers
            .push(("X-HTTP-Method-Override".into(), "DELETE".into()));
        assert!(asks.is_write());
        let long = format!("{{a}}#{}", "x".repeat(MAX_BODY));
        assert!(graphql(&long).is_write());
    }

    #[test]
    fn the_documented_calls_of_search_services_are_reads() {
        let form = "application/x-www-form-urlencoded";
        let json = "application/json";
        for (url, content_type, write) in [
            (
                "https://a-dsn.algolia.net/1/indexes/*/queries?x=1",
                form,
                false,
            ),
            (
                "https://a-1.algolianet.com/1/indexes/Item/query",
                form,
                false,
            ),
            ("https://a.algolia.net/1/indexes/Item", json, true),
            (
                "https://a.algolia.net/1/indexes/Item/deleteByQuery",
                json,
                true,
            ),
            (
                "https://algolia.net.shop.test/1/indexes/Item/query",
                form,
                true,
            ),
            ("https://search.test/indexes/docs/search", json, false),
            (
                "https://search.test/indexes/docs/search",
                "text/plain",
                true,
            ),
            ("https://search.test/indexes/docs/documents", json, true),
            ("https://search.test/multi-search", json, false),
            ("https://search.test/multi_search?q=a", json, false),
            ("https://es.test/items/_search", json, false),
            ("https://es.test/_msearch", "application/x-ndjson", false),
            ("https://es.test/items/_delete_by_query", json, true),
            ("https://shop.test/api/search", json, true),
        ] {
            assert_eq!(post(url, content_type, "{}").is_write(), write, "{url}");
        }
    }
}
