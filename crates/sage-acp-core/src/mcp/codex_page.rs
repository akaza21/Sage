//! A Codex `mcpServerStatus/list` result as `/mcp` reads it. Codex sends
//! every tool's schema whole, so a server with many tools can outgrow the
//! structural bounds the rest of the wire keeps; this reads the page in one
//! pass that counts tools and resources without keeping them, and treats a
//! field of an unexpected type as absent rather than failing the page.
//! Each server is cleaned as it is read and only the shown ones are kept,
//! so a long list holds no more memory than a short one.

use std::{fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer,
    de::{Error, IgnoredAny, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer},
};

use super::{ServerSelection, codex_server};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexMcpPage {
    #[serde(rename = "data", deserialize_with = "select_servers")]
    pub(super) servers: ServerSelection,
    #[serde(default)]
    next_cursor: Option<IgnoredAny>,
}

impl CodexMcpPage {
    pub(super) fn has_more(&self) -> bool {
        self.next_cursor.is_some()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct CodexServerStatus {
    pub(super) name: Text,
    pub(super) server_info: Object<CodexServerInfo>,
    pub(super) runtime_status: Text,
    pub(super) auth_status: Text,
    pub(super) tools: Entries,
    pub(super) resources: Entries,
    pub(super) tools_error: Text,
    pub(super) http_origin: Text,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct CodexServerInfo {
    pub(super) title: Text,
    pub(super) version: Text,
}

#[derive(Debug, Default, Deserialize)]
#[serde(from = "Field<IgnoredAny>")]
pub(super) struct Text(pub(super) Option<String>);

impl From<Field<IgnoredAny>> for Text {
    fn from(field: Field<IgnoredAny>) -> Self {
        Self(match field {
            Field::Text(text) => Some(text),
            _ => None,
        })
    }
}

/// An object read as `T`, or nothing when the field holds anything else.
/// `T` reads any object, so a malformed one never fails the page.
#[derive(Debug, Deserialize)]
#[serde(from = "Field<T>", bound = "T: Deserialize<'de>")]
pub(super) struct Object<T>(pub(super) Option<T>);

impl<T> Default for Object<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> From<Field<T>> for Object<T> {
    fn from(field: Field<T>) -> Self {
        Self(match field {
            Field::Object(object) => Some(object),
            _ => None,
        })
    }
}

/// How many entries a map or list holds; zero for anything else.
#[derive(Debug, Default, Deserialize)]
#[serde(from = "Field<MapLength>")]
pub(super) struct Entries(pub(super) u32);

impl From<Field<MapLength>> for Entries {
    fn from(field: Field<MapLength>) -> Self {
        let count = match field {
            Field::List(count) | Field::Object(MapLength(count)) => count,
            _ => 0,
        };
        Self(u32::try_from(count).unwrap_or(u32::MAX))
    }
}

struct MapLength(usize);

impl<'de> Deserialize<'de> for MapLength {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries;
        impl<'de> Visitor<'de> for Entries {
            type Value = MapLength;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<MapLength, A::Error> {
                let mut count = 0;
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {
                    count += 1;
                }
                Ok(MapLength(count))
            }
        }
        deserializer.deserialize_map(Entries)
    }
}

/// Any JSON value, of which only a text, the length of a list, or an object read as `T` is kept.
enum Field<T> {
    Text(String),
    List(usize),
    Object(T),
    Other,
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Field<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FieldVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for FieldVisitor<T> {
            type Value = Field<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_str<E: Error>(self, value: &str) -> Result<Field<T>, E> {
                Ok(Field::Text(value.to_owned()))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Field<T>, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Field::Object)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Field<T>, A::Error> {
                let mut count = 0;
                while seq.next_element::<IgnoredAny>()?.is_some() {
                    count += 1;
                }
                Ok(Field::List(count))
            }

            fn visit_bool<E: Error>(self, _: bool) -> Result<Field<T>, E> {
                Ok(Field::Other)
            }

            fn visit_i64<E: Error>(self, _: i64) -> Result<Field<T>, E> {
                Ok(Field::Other)
            }

            fn visit_u64<E: Error>(self, _: u64) -> Result<Field<T>, E> {
                Ok(Field::Other)
            }

            fn visit_f64<E: Error>(self, _: f64) -> Result<Field<T>, E> {
                Ok(Field::Other)
            }

            fn visit_unit<E: Error>(self) -> Result<Field<T>, E> {
                Ok(Field::Other)
            }
        }
        deserializer.deserialize_any(FieldVisitor(PhantomData))
    }
}

fn select_servers<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ServerSelection, D::Error> {
    struct ServersVisitor;
    impl<'de> Visitor<'de> for ServersVisitor {
        type Value = ServerSelection;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a list of servers")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<ServerSelection, A::Error> {
            let mut selection = ServerSelection::default();
            while let Some(entry) = seq.next_element::<Object<CodexServerStatus>>()? {
                if let Some(server) = entry.0.and_then(codex_server) {
                    selection.offer(server);
                }
            }
            Ok(selection)
        }
    }
    deserializer.deserialize_seq(ServersVisitor)
}
