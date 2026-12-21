//! Decode a submitted document without losing duplicate keys at any depth.
//! A normal serde_json::Value keeps just the last occurrence.
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::fmt;

pub(super) struct Document(pub Value);
struct Strict;

impl<'de> Deserialize<'de> for Document {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        decoder.deserialize_any(Strict)
    }
}
impl<'de> Visitor<'de> for Strict {
    type Value = Document;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a brief document")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Document, M::Error> {
        let mut fields = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if fields.contains_key(&key) {
                return Err(M::Error::custom(format!(
                    "The JSON brief repeats the field '{key}'."
                )));
            }
            fields.insert(key, map.next_value::<Document>()?.0);
        }
        Ok(Document(Value::Object(fields)))
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Document, S::Error> {
        let mut values = Vec::new();
        while let Some(item) = seq.next_element::<Document>()? {
            values.push(item.0)
        }
        Ok(Document(Value::Array(values)))
    }
    fn visit_str<E: Error>(self, s: &str) -> Result<Document, E> {
        Ok(Document(s.into()))
    }
    fn visit_u64<E: Error>(self, n: u64) -> Result<Document, E> {
        Ok(Document(n.into()))
    }
    fn visit_i64<E: Error>(self, n: i64) -> Result<Document, E> {
        Ok(Document(n.into()))
    }
    fn visit_f64<E: Error>(self, n: f64) -> Result<Document, E> {
        Ok(Document(n.into()))
    }
    fn visit_bool<E: Error>(self, b: bool) -> Result<Document, E> {
        Ok(Document(b.into()))
    }
    fn visit_unit<E: Error>(self) -> Result<Document, E> {
        Ok(Document(Value::Null))
    }
}
