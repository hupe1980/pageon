//! Bound the decoded representation before constructing collections from a recording.
//! The wire limit alone permits millions of tiny array elements in a single step.
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};

use crate::replay::LoadError;

pub(crate) const DEFAULT_LIMIT: usize = 64 * 1024 * 1024;

pub(crate) fn check(bytes: &[u8], limit: usize) -> Result<(), LoadError> {
    let mut budget = Budget(Some(limit));
    let mut input = serde_json::Deserializer::from_slice(bytes);
    (&mut budget)
        .deserialize(&mut input)
        .and_then(|()| input.end())
        .map_err(|e| {
            if budget.0.is_none() {
                LoadError::Format("decoded recording exceeds import budget".into())
            } else {
                invalid(e)
            }
        })
}

pub(crate) fn invalid(e: serde_json::Error) -> LoadError {
    LoadError::Format(format!(
        "invalid data at line {}, column {}",
        e.line(),
        e.column()
    ))
}

// Conservative accounting for JSON values, vector capacity and map nodes.
// This is an import budget, not a process memory limit.
struct Budget(Option<usize>);

impl Budget {
    fn charge<E: Error>(&mut self, n: usize) -> Result<(), E> {
        self.0 = self.0.and_then(|left| left.checked_sub(n));
        self.0.map(|_| ()).ok_or_else(|| E::custom("import budget"))
    }
}

impl<'de> DeserializeSeed<'de> for &mut Budget {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, input: D) -> Result<(), D::Error> {
        self.charge(64)?;
        input.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for &mut Budget {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a recording value")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
        self.charge(512)?;
        while map.next_key_seed(&mut *self)?.is_some() {
            self.charge(96)?;
            map.next_value_seed(&mut *self)?;
        }
        Ok(())
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<(), S::Error> {
        while seq.next_element_seed(&mut *self)?.is_some() {}
        Ok(())
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<(), E> {
        self.charge(value.len())
    }
    fn visit_bool<E: Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E: Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: Error>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: Error>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_arrays_can_exceed_the_decoded_budget() {
        let input = br#"{"input":[0,0,0,0,0,0,0,0,0,0],"limit":99999999}"#;
        assert!(matches!(check(input, 1024), Err(e) if e.to_string().contains("budget")));
        assert!(check(input, 4096).is_ok());
        assert!(check(br#"{"a":"escaped\""} {}"#, 4096).is_err());
    }
}
