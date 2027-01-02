//! 把 `Value` 读成 `T`，读不成的写明是哪一格：`hosts[1].id: invalid type: …`。
//!
//! 和 serde_path_to_error 说的一样，它每一层另包一套，一种消息生成好几份代码，几百种消息占了这个包和 kuaid 编译的
//! 一大半。这里一种消息只生成一份：不预先记着位置，读不成时从里往外一层层补上。

use std::fmt;

use serde::de::{self, DeserializeSeed, Error as _, IntoDeserializer as _, Unexpected, Visitor};
use serde::forward_to_deserialize_any;
use serde_json::{Map, Value};

/// 读成 `T`。
pub fn read<'de, T: de::Deserialize<'de>>(value: &'de Value) -> Result<T, Fail> {
    T::deserialize(Cell(value))
}

/// 读一份 TOML：写法不对的报在第几行，内容不对的报是哪一格。直接读成 `T` 的话，它又要另生成三份代码。
pub fn from_toml<T: de::DeserializeOwned>(text: &str) -> Result<T, String> {
    let value: Value = toml::from_str(text).map_err(|err| err.to_string())?;
    read(&value).map_err(|fail| fail.to_string())
}

/// 读不成：在哪一格、为什么。
#[derive(Debug)]
pub struct Fail {
    /// 从里往外
    at: Vec<Step>,
    said: String,
}

#[derive(Debug)]
enum Step {
    Item(usize),
    Key(String),
}

impl Fail {
    fn inside(mut self, step: Step) -> Fail {
        self.at.push(step);
        self
    }
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (nth, step) in self.at.iter().rev().enumerate() {
            match step {
                Step::Item(at) => write!(f, "[{at}]")?,
                Step::Key(key) if nth == 0 => f.write_str(key)?,
                Step::Key(key) => write!(f, ".{key}")?,
            }
        }
        if !self.at.is_empty() {
            f.write_str(": ")?;
        }
        f.write_str(&self.said)
    }
}

impl std::error::Error for Fail {}

impl de::Error for Fail {
    fn custom<T: fmt::Display>(said: T) -> Fail {
        Fail {
            at: Vec::new(),
            said: said.to_string(),
        }
    }

    fn invalid_type(unexpected: Unexpected, expected: &dyn de::Expected) -> Fail {
        match unexpected {
            Unexpected::Unit => {
                Fail::custom(format_args!("invalid type: null, expected {expected}"))
            }
            other => Fail::custom(format_args!("invalid type: {other}, expected {expected}")),
        }
    }
}

/// 一格。
struct Cell<'de>(&'de Value);

fn unexpected(value: &Value) -> Unexpected<'_> {
    match value {
        Value::Null => Unexpected::Unit,
        Value::Bool(it) => Unexpected::Bool(*it),
        Value::Number(it) => match (it.as_u64(), it.as_i64()) {
            (Some(it), _) => Unexpected::Unsigned(it),
            (_, Some(it)) => Unexpected::Signed(it),
            _ => Unexpected::Float(it.as_f64().unwrap_or(f64::NAN)),
        },
        Value::String(it) => Unexpected::Str(it),
        Value::Array(_) => Unexpected::Seq,
        Value::Object(_) => Unexpected::Map,
    }
}

fn list<'de, V: Visitor<'de>>(items: &'de [Value], visitor: V) -> Result<V::Value, Fail> {
    let mut left = Items { items, at: 0 };
    let read = visitor.visit_seq(&mut left)?;
    match left.at == items.len() {
        true => Ok(read),
        false => Err(Fail::invalid_length(
            items.len(),
            &"fewer elements in array",
        )),
    }
}

fn object<'de, V: Visitor<'de>>(
    map: &'de Map<String, Value>,
    visitor: V,
) -> Result<V::Value, Fail> {
    let mut left = Fields {
        fields: map.iter(),
        open: None,
    };
    let read = visitor.visit_map(&mut left)?;
    match left.fields.len() {
        0 => Ok(read),
        _ => Err(Fail::invalid_length(map.len(), &"fewer elements in map")),
    }
}

impl<'de> de::Deserializer<'de> for Cell<'de> {
    type Error = Fail;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Fail> {
        match self.0 {
            Value::Null => visitor.visit_unit(),
            Value::Bool(it) => visitor.visit_bool(*it),
            Value::Number(it) => match (it.as_u64(), it.as_i64()) {
                (Some(it), _) => visitor.visit_u64(it),
                (_, Some(it)) => visitor.visit_i64(it),
                _ => visitor.visit_f64(it.as_f64().unwrap_or(f64::NAN)),
            },
            Value::String(it) => visitor.visit_borrowed_str(it),
            Value::Array(items) => list(items, visitor),
            Value::Object(map) => object(map, visitor),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Fail> {
        match self.0 {
            Value::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Fail> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Fail> {
        let (name, value) = match self.0 {
            Value::String(name) => (name, None),
            Value::Object(map) => match (map.len(), map.iter().next()) {
                (1, Some((name, value))) => (name, Some(value)),
                _ => {
                    let wanted = &"map with a single key";
                    return Err(Fail::invalid_value(Unexpected::Map, wanted));
                }
            },
            other => return Err(Fail::invalid_type(unexpected(other), &"string or map")),
        };
        visitor.visit_enum(Variant { name, value })
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Fail> {
        visitor.visit_unit()
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf unit
        unit_struct seq tuple tuple_struct map struct identifier
    }
}

struct Items<'de> {
    items: &'de [Value],
    at: usize,
}

impl<'de> de::SeqAccess<'de> for Items<'de> {
    type Error = Fail;

    fn next_element_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Fail> {
        let Some(item) = self.items.get(self.at) else {
            return Ok(None);
        };
        let at = self.at;
        self.at += 1;
        let read = seed.deserialize(Cell(item));
        read.map(Some).map_err(|fail| fail.inside(Step::Item(at)))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.items.len() - self.at)
    }
}

struct Fields<'de> {
    fields: serde_json::map::Iter<'de>,
    /// 读过键、还没读值的那一个
    open: Option<(&'de String, &'de Value)>,
}

impl<'de> de::MapAccess<'de> for Fields<'de> {
    type Error = Fail;

    fn next_key_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Fail> {
        let Some((key, value)) = self.fields.next() else {
            return Ok(None);
        };
        self.open = Some((key, value));
        let read = seed.deserialize(Name(key));
        (read.map(Some)).map_err(|fail| fail.inside(Step::Key(key.clone())))
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, Fail> {
        let Some((key, value)) = self.open.take() else {
            return Err(Fail::custom("value is missing"));
        };
        let read = seed.deserialize(Cell(value));
        read.map_err(|fail| fail.inside(Step::Key(key.clone())))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.fields.len())
    }
}

/// 键：都是字，要数字的从字里读。
struct Name<'de>(&'de str);

macro_rules! number {
    ($($method:ident)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Fail> {
            if let Ok(it) = self.0.parse::<u64>() {
                visitor.visit_u64(it)
            } else if let Ok(it) = self.0.parse::<i64>() {
                visitor.visit_i64(it)
            } else if let Ok(it) = self.0.parse::<f64>() {
                visitor.visit_f64(it)
            } else {
                Err(Fail::custom("invalid value: expected key to be a number in quotes"))
            }
        }
    )*};
}

impl<'de> de::Deserializer<'de> for Name<'de> {
    type Error = Fail;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Fail> {
        visitor.visit_borrowed_str(self.0)
    }

    number! {
        deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64
        deserialize_f32 deserialize_f64
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Fail> {
        match self.0 {
            "true" => visitor.visit_bool(true),
            "false" => visitor.visit_bool(false),
            other => Err(Fail::invalid_type(Unexpected::Str(other), &visitor)),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Fail> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Fail> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Fail> {
        visitor.visit_enum(self.0.into_deserializer())
    }

    forward_to_deserialize_any! {
        char str string bytes byte_buf unit unit_struct seq tuple tuple_struct map struct identifier
        ignored_any
    }
}

/// 写成 `"名字"` 或 `{"名字": …}` 的一种。
struct Variant<'de> {
    name: &'de String,
    value: Option<&'de Value>,
}

impl<'de> de::EnumAccess<'de> for Variant<'de> {
    type Error = Fail;
    type Variant = Self;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, Self), Fail> {
        Ok((seed.deserialize(Name(self.name))?, self))
    }
}

impl<'de> Variant<'de> {
    /// 里面读不成的，位置带上名字。
    fn open<T>(
        self,
        wanted: &str,
        read: impl FnOnce(&'de Value) -> Option<Result<T, Fail>>,
    ) -> Result<T, Fail> {
        let kind = match self.value {
            Some(value) => match read(value) {
                Some(read) => {
                    return read.map_err(|fail| fail.inside(Step::Key(self.name.clone())));
                }
                None => unexpected(value),
            },
            None => Unexpected::UnitVariant,
        };
        Err(Fail::invalid_type(kind, &wanted).inside(Step::Key(self.name.clone())))
    }
}

impl<'de> de::VariantAccess<'de> for Variant<'de> {
    type Error = Fail;

    fn unit_variant(self) -> Result<(), Fail> {
        match self.value {
            Some(_) => self.open("unit", |value| {
                Some(de::Deserialize::deserialize(Cell(value)))
            }),
            None => Ok(()),
        }
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<S::Value, Fail> {
        self.open("newtype variant", |value| {
            Some(seed.deserialize(Cell(value)))
        })
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, Fail> {
        self.open("tuple variant", |value| match value {
            Value::Array(items) if items.is_empty() => Some(visitor.visit_unit()),
            Value::Array(items) => Some(list(items, visitor)),
            _ => None,
        })
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Fail> {
        self.open("struct variant", |value| match value {
            Value::Object(map) => Some(object(map, visitor)),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests;
