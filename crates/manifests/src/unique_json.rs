//! Preserve duplicate-key errors while reading literal JSON manifests.

use crate::Error;
use serde::{
    Deserialize, Deserializer,
    de::{Error as DeError, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value};

pub(super) fn parse(raw: &str) -> Result<Value, Error> {
    serde_json::from_str::<Unique>(raw)
        .map(|value| value.0)
        .map_err(|_| Error::Invalid)
}

struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueVisitor)
    }
}

struct UniqueVisitor;

impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = Unique;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("one JSON value with unique object keys")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut entries = Map::new();
        while let Some((key, value)) = map.next_entry::<String, Unique>()? {
            if entries.insert(key, value.0).is_some() {
                return Err(A::Error::custom("duplicate manifest key"));
            }
        }
        Ok(Unique(Value::Object(entries)))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = sequence.next_element::<Unique>()? {
            items.push(item.0);
        }
        Ok(Unique(Value::Array(items)))
    }

    fn visit_bool<E: DeError>(self, value: bool) -> Result<Self::Value, E> {
        Ok(Unique(Value::from(value)))
    }

    fn visit_i64<E: DeError>(self, value: i64) -> Result<Self::Value, E> {
        Ok(Unique(Value::from(value)))
    }

    fn visit_u64<E: DeError>(self, value: u64) -> Result<Self::Value, E> {
        Ok(Unique(Value::from(value)))
    }

    fn visit_f64<E: DeError>(self, value: f64) -> Result<Self::Value, E> {
        Ok(Unique(Value::from(value)))
    }

    fn visit_str<E: DeError>(self, value: &str) -> Result<Self::Value, E> {
        Ok(Unique(Value::from(value)))
    }

    fn visit_unit<E: DeError>(self) -> Result<Self::Value, E> {
        Ok(Unique(Value::Null))
    }
}
