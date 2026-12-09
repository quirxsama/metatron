use std::fmt;

use serde::{
    Deserializer,
    de::{DeserializeSeed, Error, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value};

const MAX_DEPTH: usize = 64;

pub fn parse(frame: &[u8]) -> serde_json::Result<Value> {
    let mut decoder = serde_json::Deserializer::from_slice(frame);
    let value = Tree(0).deserialize(&mut decoder)?;
    decoder.end()?;
    Ok(value)
}

/// Decode even opaque fields; no raw or skipped subtree bypasses validation.
struct Tree(usize);

impl<'de> DeserializeSeed<'de> for Tree {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, decoder: D) -> Result<Value, D::Error> {
        decoder.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Tree {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value with bounded nesting and unique keys")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Value, M::Error> {
        if self.0 >= MAX_DEPTH {
            return Err(M::Error::custom("JSON nesting limit exceeded"));
        }
        let mut object = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(M::Error::custom("duplicate JSON key"));
            }
            object.insert(key, map.next_value_seed(Tree(self.0 + 1))?);
        }
        Ok(Value::Object(object))
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Value, S::Error> {
        if self.0 >= MAX_DEPTH {
            return Err(S::Error::custom("JSON nesting limit exceeded"));
        }
        let mut array = Vec::new();
        while let Some(value) = seq.next_element_seed(Tree(self.0 + 1))? {
            array.push(value);
        }
        Ok(Value::Array(array))
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_DEPTH, parse};

    #[test]
    fn nesting_limit_is_inclusive_for_mixed_containers() {
        let nested = |depth| format!("{}null{}", r#"[{"key":"#.repeat(depth), "}]".repeat(depth));
        let limit = nested(MAX_DEPTH / 2);
        assert!(parse(limit.as_bytes()).is_ok());
        assert!(parse(format!("[{limit}]").as_bytes()).is_err());
    }
}
