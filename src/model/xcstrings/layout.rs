use std::borrow::Cow;
use std::fmt;

use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

/// Original property order and explicit nulls, without a duplicate catalog tree.
#[derive(Debug, Clone, Default)]
pub struct ObjectLayout {
    fields: Vec<(Cow<'static, str>, bool)>,
}

impl ObjectLayout {
    pub(super) fn record(&mut self, name: Cow<'static, str>, null: bool) {
        // The two most frequent objects are {stringUnit} and {state, value}.
        // Avoid the default four-element allocation on every localization.
        if self.fields.is_empty() {
            self.fields.reserve_exact(2);
        }
        self.fields.push((name, null));
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        self.fields.iter().map(|(name, _)| name.as_ref())
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        self.fields.iter().any(|(key, _)| key == name)
    }

    pub(super) fn is_null(&self, name: &str) -> bool {
        self.fields.iter().any(|(key, null)| key == name && *null)
    }

    /// Forget explicit presence/null when deliberately removing a known field.
    pub fn forget(&mut self, name: &str) {
        self.fields.retain(|(key, _)| key != name);
    }
}

/// IndexMap normally replaces duplicate keys. Reject them before consuming
/// the value, including in maps keyed by device category.
pub(super) struct UniqueMap<K, V>(pub super::OrderedMap<K, V>);

impl<'de, K, V> Deserialize<'de> for UniqueMap<K, V>
where
    K: Deserialize<'de> + Eq + std::hash::Hash,
    V: Deserialize<'de>,
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapVisitor<K, V>(std::marker::PhantomData<(K, V)>);
        impl<'de, K, V> Visitor<'de> for MapVisitor<K, V>
        where
            K: Deserialize<'de> + Eq + std::hash::Hash,
            V: Deserialize<'de>,
        {
            type Value = UniqueMap<K, V>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map with unique members")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = super::OrderedMap::new();
                while let Some(name) = map.next_key::<String>()? {
                    let key =
                        K::deserialize(serde::de::value::StrDeserializer::<A::Error>::new(&name))?;
                    if entries.contains_key(&key) {
                        return Err(duplicate(&name));
                    }
                    entries.insert(key, map.next_value()?);
                }
                Ok(UniqueMap(entries))
            }
        }
        deserializer.deserialize_map(MapVisitor(std::marker::PhantomData))
    }
}

pub(super) fn duplicate<E: serde::de::Error>(name: &str) -> E {
    E::custom(format!("duplicate JSON member '{name}'"))
}

/// Key under which serde_json's `arbitrary_precision` hands a number to a visitor
/// as its original text (`TOKEN` in serde_json's `number.rs`). serde_json's own
/// `Value` recognizes the same key.
const NUMBER_TOKEN: &str = "$serde_json::private::Number";

fn number<E: serde::de::Error>(text: &str) -> Result<UniqueValue, E> {
    text.parse()
        .map(|number| UniqueValue(Value::Number(number)))
        .map_err(E::custom)
}

/// Reject duplicate members at every physical level, including future metadata.
/// Only unknown metadata needs a generic tree when parsing a catalog.
pub(crate) struct UniqueValue(pub Value);

impl<'de> Deserialize<'de> for UniqueValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UniqueVisitor;
        impl<'de> Visitor<'de> for UniqueVisitor {
            type Value = UniqueValue;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON value with unique object members")
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::Bool(v)))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(UniqueValue(v.into()))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(UniqueValue(v.into()))
            }
            fn visit_u128<E: serde::de::Error>(self, v: u128) -> Result<Self::Value, E> {
                number(&v.to_string())
            }
            fn visit_i128<E: serde::de::Error>(self, v: i128) -> Result<Self::Value, E> {
                number(&v.to_string())
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Self::Value, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| UniqueValue(Value::Number(n)))
                    .ok_or_else(|| E::custom("non-finite JSON number"))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::String(v.to_owned())))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::String(v)))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::Null))
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                self.visit_unit()
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut values = Vec::with_capacity(seq.size_hint().unwrap_or(0));
                while let Some(UniqueValue(value)) = seq.next_element()? {
                    values.push(value);
                }
                Ok(UniqueValue(Value::Array(values)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut values = Map::new();
                while let Some(name) = map.next_key::<String>()? {
                    if values.is_empty() && name == NUMBER_TOKEN {
                        return number(&map.next_value::<String>()?);
                    }
                    if values.contains_key(&name) {
                        return Err(serde::de::Error::custom(format!(
                            "duplicate JSON member '{name}'"
                        )));
                    }
                    let UniqueValue(value) = map.next_value()?;
                    values.insert(name, value);
                }
                Ok(UniqueValue(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(UniqueVisitor)
    }
}

macro_rules! catalog_object {
    ($name:ident { $($(#[$field_meta:meta])* $field:ident : $ty:ty = $default:expr => $wire:literal, $mode:ident;)* }) => {
        #[derive(Debug, Clone, schemars::JsonSchema)]
        #[serde(rename_all = "camelCase")]
        pub struct $name {
            $($(#[$field_meta])* pub $field: $ty,)*
            #[schemars(skip)]
            pub extra: OrderedMap<String, serde_json::Value>,
            #[schemars(skip)]
            pub layout: ObjectLayout,
        }
        impl Default for $name {
            fn default() -> Self { Self { $($field: $default,)* extra: OrderedMap::new(), layout: ObjectLayout::default() } }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct ObjectVisitor;
                impl<'de> serde::de::Visitor<'de> for ObjectVisitor {
                    type Value = $name;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str(concat!(stringify!($name), " must be an object"))
                    }
                    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<$name, A::Error> {
                        let mut obj = $name::default();
                        while let Some(name) = map.next_key::<String>()? {
                            match name.as_str() {
                                $($wire => {
                                    if obj.layout.contains($wire) {
                                        return Err(layout::duplicate($wire));
                                    }
                                    let null = catalog_object!(@read map obj $field $mode);
                                    obj.layout.record(std::borrow::Cow::Borrowed($wire), null);
                                },)*
                                _ => {
                                    if obj.extra.contains_key(&name) {
                                        return Err(layout::duplicate(&name));
                                    }
                                    let layout::UniqueValue(value) = map.next_value()?;
                                    obj.layout.record(std::borrow::Cow::Owned(name.clone()), value.is_null());
                                    obj.extra.insert(name, value);
                                }
                            }
                        }
                        $(if matches!(stringify!($mode), "required" | "required_map") && !obj.layout.contains($wire) {
                            return Err(serde::de::Error::missing_field($wire));
                        })*
                        Ok(obj)
                    }
                }
                deserializer.deserialize_map(ObjectVisitor)
            }
        }
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                use serde::ser::SerializeMap;
                let mut map = serializer.serialize_map(None)?;
                // Replay the original order, then append newly introduced fields.
                for name in self.layout.names() {
                    match name {
                        $($wire => catalog_object!(@emit map self $field $wire $mode),)*
                        _ => if let Some(value) = self.extra.get(name) { map.serialize_entry(name, value)?; },
                    }
                }
                $(if !self.layout.contains($wire) { catalog_object!(@emit map self $field $wire $mode); })*
                for (name, value) in &self.extra {
                    if matches!(name.as_str(), $($wire)|*) {
                        return Err(serde::ser::Error::custom(format!("extra field '{name}' conflicts with a known field")));
                    }
                    if !self.layout.contains(name) { map.serialize_entry(name, value)?; }
                }
                map.end()
            }
        }
    };
    (@read $map:ident $obj:ident $field:ident required_map) => {{
        $obj.$field = $map.next_value::<layout::UniqueMap<_, _>>()?.0; false
    }};
    (@read $map:ident $obj:ident $field:ident optional_map) => {{
        $obj.$field = $map.next_value::<Option<layout::UniqueMap<_, _>>>()?.map(|v|v.0); $obj.$field.is_none()
    }};
    (@read $map:ident $obj:ident $field:ident optional) => {{
        $obj.$field = $map.next_value()?; $obj.$field.is_none()
    }};
    (@read $map:ident $obj:ident $field:ident $mode:ident) => {{
        $obj.$field = $map.next_value()?; false
    }};
    (@emit $map:ident $self:ident $field:ident $wire:literal default_true) => {
        if !$self.$field || $self.layout.contains($wire) { $map.serialize_entry($wire, &$self.$field)?; }
    };
    (@emit $map:ident $self:ident $field:ident $wire:literal optional_map) => {
        catalog_object!(@emit $map $self $field $wire optional)
    };
    (@emit $map:ident $self:ident $field:ident $wire:literal optional) => {
        if $self.$field.is_some() || $self.layout.is_null($wire) { $map.serialize_entry($wire, &$self.$field)?; }
    };
    (@emit $map:ident $self:ident $field:ident $wire:literal $mode:ident) => {
        $map.serialize_entry($wire, &$self.$field)?
    };
}
pub(super) use catalog_object;
