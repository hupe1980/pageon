//! Destination classification for operator-supplied rule packs.

use std::collections::HashMap;
use std::fmt;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Deserializer, de};
use url::{Host, Url};

const MAX_BYTES: usize = 1 << 20;
const MAX_RULES: usize = 4096;

/// A validated v1 pack for inspecting URLs. Classification alone has no effect
/// on browser traffic and never grants access to a destination.
pub struct RequestRules(HashMap<String, HostRules>, String);

#[derive(Default)]
struct HostRules {
    all: Option<usize>,
    paths: HashMap<String, usize>,
}

impl fmt::Debug for RequestRules {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestRules")
            .field("hosts", &self.0.len())
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pack {
    version: u8,
    rules: Vec<Object<Rule>>,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    host: String,
    #[serde(default, deserialize_with = "present_path")]
    path: Option<String>,
}

// Omission means all paths. An explicit null must never broaden a rule.
fn present_path<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

// Serde also accepts positional arrays for structs. Require named JSON fields.
struct Object<T>(T);
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Fields<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> de::Visitor<'de> for Fields<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<M: de::MapAccess<'de>>(self, m: M) -> Result<Self::Value, M::Error> {
                T::deserialize(de::value::MapAccessDeserializer::new(m)).map(Object)
            }
        }
        d.deserialize_map(Fields(std::marker::PhantomData))
    }
}

fn valid_host(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
        && matches!(Host::parse(host), Ok(Host::Domain(name)) if name == host)
}

fn valid_path(path: &str) -> bool {
    path.len() <= 1024
        && path.starts_with('/')
        && !path.contains(['?', '#'])
        && Url::parse(&format!("https://example.invalid{path}")).is_ok_and(|url| url.path() == path)
}

impl RequestRules {
    /// Load one regular file, reading at most one byte past the 1 MiB ceiling.
    /// The caller selects the file. It is never watched or reloaded.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, &'static str> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_NOFOLLOW);
        }
        let file = options
            .open(path)
            .map_err(|_| "cannot open request rules")?;
        if !file.metadata().is_ok_and(|m| m.is_file()) {
            return Err("request rules require a regular file");
        }
        let mut data = Vec::new();
        file.take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|_| "cannot read request rules")?;
        Self::parse(&data)
    }

    /// Validate the complete JSON pack before returning any matches.
    pub fn parse(data: &[u8]) -> Result<Self, &'static str> {
        if data.len() > MAX_BYTES {
            return Err("request rules exceed 1 MiB");
        }
        let Object(pack): Object<Pack> =
            serde_json::from_slice(data).map_err(|_| "invalid request rules JSON")?;
        if pack.version != 1 {
            return Err("expected request rules version 1");
        }
        if pack.rules.len() > MAX_RULES {
            return Err("more than 4096 request rules");
        }
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        digest.update([pack.version]);
        let mut hosts = HashMap::<String, HostRules>::new();
        for (index, Object(rule)) in pack.rules.into_iter().enumerate() {
            if !valid_host(&rule.host) {
                return Err("expected a canonical ASCII DNS name");
            }
            digest.update(serde_json::to_vec(&rule).map_err(|_| "invalid request rule")?);
            let host = hosts.entry(rule.host).or_default();
            let previous = match rule.path {
                None => host.all.replace(index),
                Some(path) if valid_path(&path) => host.paths.insert(path, index),
                Some(_) => {
                    return Err("expected an absolute serialized path of at most 1024 bytes");
                }
            };
            if previous.is_some() {
                return Err("duplicate request rule");
            }
        }
        use base64::Engine as _;
        Ok(Self(
            hosts,
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest.finalize()),
        ))
    }

    /// Stable identity of the validated rules in index order for session reuse.
    pub fn fingerprint(&self) -> &str {
        &self.1
    }

    /// Find a zero-based rule index for an already parsed HTTP(S) or WS(S)
    /// destination. The exact serialized path takes precedence over a host rule.
    pub fn match_index(&self, url: &Url) -> Option<usize> {
        if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
            return None;
        }
        let name = url.domain()?;
        let host = self.0.get(name.strip_suffix('.').unwrap_or(name))?;
        host.paths.get(url.path()).copied().or(host.all)
    }
}

/// Live rule behavior, selected by the operator before starting a session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum RulesMode {
    /// Count matches without changing any decision.
    #[default]
    Report,
    /// Refuse matches before approval or dispatch.
    Block,
}

pub(crate) struct SessionRules {
    pack: std::rc::Rc<RequestRules>,
    mode: RulesMode,
    hits: std::cell::RefCell<HashMap<usize, u64>>,
}

impl SessionRules {
    pub(crate) fn new(pack: std::rc::Rc<RequestRules>, mode: RulesMode) -> Self {
        Self {
            pack,
            mode,
            hits: Default::default(),
        }
    }

    pub(crate) fn check(&self, url: &Url) -> Option<String> {
        let index = self.pack.match_index(url)?;
        let mut hits = self.hits.borrow_mut();
        let count = hits.entry(index).or_default();
        *count = count.saturating_add(1);
        (self.mode == RulesMode::Block).then(|| format!("request_rule_blocked {index}"))
    }

    pub(crate) fn summary(&self) -> serde_json::Value {
        use serde_json::json;
        let hits = self.hits.borrow();
        let mut top: Vec<_> = hits
            .iter()
            .map(|(&i, &n)| (std::cmp::Reverse(n), i))
            .collect();
        let matched = hits.values().copied().fold(0u64, u64::saturating_add);
        top.sort_unstable();
        let top: Vec<_> = top
            .into_iter()
            .take(8)
            .map(|(std::cmp::Reverse(count), index)| json!({"index":index,"count":count}))
            .collect();
        let blocked = if self.mode == RulesMode::Block {
            matched
        } else {
            0
        };
        json!({"mode": self.mode,"matched":matched,"blocked":blocked,"top":top})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_are_bounded_and_ties_keep_pack_order() {
        let rules: Vec<_> = (0..12)
            .map(|i| serde_json::json!({"host":"private.example","path":format!("/{i}")}))
            .collect();
        let pack = RequestRules::parse(
            serde_json::json!({"version":1,"rules":rules})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        let session = SessionRules::new(std::rc::Rc::new(pack), RulesMode::Report);
        for i in (0..12).rev().chain([9, 9, 10]) {
            assert!(
                session
                    .check(&Url::parse(&format!("https://private.example/{i}")).unwrap())
                    .is_none()
            );
        }
        let value = session.summary();
        assert_eq!(value["matched"], 15);
        assert_eq!(value["blocked"], 0);
        assert!(!value.to_string().contains("private"));
        let ids: Vec<_> = value["top"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["index"].as_u64().unwrap())
            .collect();
        assert_eq!(ids, [9, 10, 0, 1, 2, 3, 4, 5]);
    }
}
