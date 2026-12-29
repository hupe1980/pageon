//! Storage state in Playwright's `storageState` format: cookies, and `localStorage` and the
//! databases of IndexedDB per origin. A person's logged-in browser state carries over to
//! pageon, and back.

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::{Cookie, Net, Storage};

/// Cookies, `localStorage` and databases, as Playwright's `context.storageState()` writes them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StorageState {
    /// Cookies.
    #[serde(default)]
    pub cookies: Vec<Cookie>,
    /// `localStorage` by origin.
    #[serde(default)]
    pub origins: Vec<OriginState>,
    /// The identity profile the state was saved under (`agent`, `chrome:macos`, …). Sites bind
    /// challenge clearances to the browser that earned them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// What the session has and the format cannot hold, in words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
}

/// One origin's `localStorage` and databases.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginState {
    /// `https://example.com`.
    pub origin: String,
    /// Items in insertion order.
    #[serde(default)]
    pub local_storage: Vec<Item>,
    /// Its databases.
    #[serde(default, rename = "indexedDB", skip_serializing_if = "Vec::is_empty")]
    pub indexed_db: Vec<DatabaseState>,
}

/// A database of IndexedDB.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DatabaseState {
    /// Its name.
    pub name: String,
    /// Its version.
    pub version: u64,
    /// Its object stores.
    #[serde(default)]
    pub stores: Vec<StoreState>,
}

/// An object store.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreState {
    /// Its name.
    pub name: String,
    /// Its records, by key.
    #[serde(default)]
    pub records: Vec<RecordState>,
    /// Its indexes.
    #[serde(default)]
    pub indexes: Vec<IndexState>,
    /// It makes keys.
    #[serde(default)]
    pub auto_increment: bool,
    /// Where a value has its key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
    /// The same, for a key of several parts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path_array: Option<Vec<String>>,
}

/// JSON as it was written: a page may depend on the order of members.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raw(String);

impl Raw {
    /// JSON text; `None` if it is none.
    pub fn new(json: String) -> Option<Self> {
        let raw = RawValue::from_string(json).ok()?;
        Some(Self(raw.get().to_string()))
    }

    /// The text.
    pub fn text(&self) -> &str {
        &self.0
    }
}

impl Serialize for Raw {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let raw: &RawValue = serde_json::from_str(&self.0).map_err(serde::ser::Error::custom)?;
        raw.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Raw {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Box::<RawValue>::deserialize(d).map(|r| Self(r.get().to_string()))
    }
}

/// A record: its key, unless the value has it, and its value; as they are, or encoded as
/// Playwright does when JSON does not say it all.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordState {
    /// The key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<Raw>,
    /// The key, encoded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_encoded: Option<Raw>,
    /// The value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Raw>,
    /// The value, encoded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_encoded: Option<Raw>,
}

/// An index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexState {
    /// Its name.
    pub name: String,
    /// Where a value has its key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
    /// The same, for a key of several parts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path_array: Option<Vec<String>>,
    /// An array has several keys.
    #[serde(default)]
    pub multi_entry: bool,
    /// Every key is there once.
    #[serde(default)]
    pub unique: bool,
}

/// A storage item.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Key.
    pub name: String,
    /// Value.
    pub value: String,
}

impl Net {
    /// The session's cookies (valid at `now`) and `localStorage`, origins sorted. What frames of
    /// other sites stored is left out: the format has no place for it. Databases are the
    /// engine's to add: their values are its.
    pub fn storage_state(&self, now: u64) -> StorageState {
        let mut origins: Vec<OriginState> = self
            .local
            .iter()
            .filter(|(key, s)| !s.is_empty() && !key.contains('^'))
            .map(|(origin, s)| OriginState {
                origin: origin.clone(),
                local_storage: s
                    .keys()
                    .map(|k| Item {
                        name: k.to_string(),
                        value: s.get(k).unwrap_or_default().to_string(),
                    })
                    .collect(),
                indexed_db: Vec::new(),
            })
            .collect();
        origins.sort_by(|a, b| a.origin.cmp(&b.origin));
        StorageState {
            cookies: self.cookies(now),
            origins,
            ..StorageState::default()
        }
    }

    /// Adds the cookies and `localStorage` of a state (replacing equal cookies and keys).
    pub fn set_storage_state(&mut self, state: &StorageState) {
        self.add_cookies(&state.cookies);
        for o in &state.origins {
            let area: &mut Storage = self.local_storage(&o.origin);
            for item in &o.local_storage {
                let _ = area.set(&item.name, &item.value);
            }
        }
    }
}

impl StorageState {
    /// Reads a state: a Playwright `storageState` object, or a bare cookie array.
    pub fn from_json(text: &str) -> Result<Self, String> {
        from_json(text)
    }
}

/// Reads a state: a Playwright `storageState` object, or a bare cookie array.
pub fn from_json(text: &str) -> Result<StorageState, String> {
    if text.trim_start().starts_with('[') {
        return crate::cookie::from_json(text).map(|cookies| StorageState {
            cookies,
            ..StorageState::default()
        });
    }
    serde_json::from_str(text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playwright_state_round_trips() {
        let text = r#"{"cookies":[{"name":"sid","value":"1","domain":"a.test","path":"/","expires":-1,"httpOnly":true,"secure":true,"sameSite":"Lax"}],
            "origins":[{"origin":"https://a.test","localStorage":[{"name":"k","value":"v"}]}]}"#;
        let state = from_json(text).unwrap_or_else(|e| panic!("{e}"));
        let mut net = Net::default();
        net.set_storage_state(&state);
        let back = net.storage_state(0);
        assert_eq!(back.origins, state.origins);
        assert_eq!(back.cookies.len(), 1);
        let json = serde_json::to_string(&back).unwrap_or_default();
        assert!(
            json.contains("\"localStorage\":[{\"name\":\"k\",\"value\":\"v\"}]"),
            "{json}"
        );
        assert_eq!(from_json(&json).map(|s| s.cookies.len()), Ok(1));
    }
}
