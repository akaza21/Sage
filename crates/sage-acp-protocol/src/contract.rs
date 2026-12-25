use std::{fmt, marker::PhantomData};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use uuid::Uuid;

use sage_core::limits::LIMITS;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ContractError {
    #[error("{field} must contain between {minimum} and {maximum} UTF-8 bytes")]
    InvalidLength {
        field: &'static str,
        minimum: usize,
        maximum: usize,
    },
    #[error("{field} contains forbidden content")]
    ForbiddenContent { field: &'static str },
    #[error("{field} must be a canonical non-negative decimal within SQLite INTEGER range")]
    InvalidCounter { field: &'static str },
    #[error("{field} exhausted its monotonic SQLite INTEGER range")]
    CounterExhausted { field: &'static str },
    #[error("{field} contains {actual} entries; maximum is {maximum}")]
    TooManyEntries {
        field: &'static str,
        actual: usize,
        maximum: usize,
    },
}

pub fn has_unsafe_display_character(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

macro_rules! checked_deserialize {
    ([$($generics:tt)*] $type:ty, |$raw:ident: $wire:ty| $checked:expr) => {
        impl<'de, $($generics)*> Deserialize<'de> for $type {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let $raw = <$wire>::deserialize(deserializer)?;
                $checked.map_err(de::Error::custom)
            }
        }
    };
}

fn bounded_text(
    field: &'static str,
    value: String,
    minimum: usize,
    maximum: usize,
) -> Result<String, ContractError> {
    if !(minimum..=maximum).contains(&value.len()) {
        return Err(ContractError::InvalidLength {
            field,
            minimum,
            maximum,
        });
    }
    if value.contains('\0') {
        return Err(ContractError::ForbiddenContent { field });
    }
    Ok(value)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct SafeText<const MAX: usize>(String);

impl<const MAX: usize> SafeText<MAX> {
    pub fn new(field: &'static str, value: impl Into<String>) -> Result<Self, ContractError> {
        bounded_text(field, value.into(), 0, MAX).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_deserialize!([const MAX: usize] SafeText<MAX>, |text: String| Self::new("text", text));

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct RequiredText<const MAX: usize>(SafeText<MAX>);

impl<const MAX: usize> RequiredText<MAX> {
    pub fn new(field: &'static str, value: impl Into<String>) -> Result<Self, ContractError> {
        let value = value.into();
        if value.is_empty() {
            return Err(ContractError::InvalidLength {
                field,
                minimum: 1,
                maximum: MAX,
            });
        }
        Ok(Self(SafeText::new(field, value)?))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

checked_deserialize!([const MAX: usize] RequiredText<MAX>, |text: String| Self::new("text", text));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaVersionV1;

impl Serialize for SchemaVersionV1 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u8(1)
    }
}

checked_deserialize!([] SchemaVersionV1, |version: u8| {
    (version == 1).then_some(Self).ok_or("schemaVersion must equal 1")
});

macro_rules! sage_id {
    ($name:ident, $prefix:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl $name {
            pub fn new() -> Self {
                Self(format!(concat!($prefix, "-{}"), Uuid::new_v4()))
            }

            pub fn parse(value: impl Into<String>) -> Result<Self, ContractError> {
                let maximum = LIMITS.wire.external_id_bytes as usize;
                bounded_text(stringify!($name), value.into(), 1, maximum).map(Self)
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        checked_deserialize!([] $name, |id: String| Self::parse(id));
    };
}

sage_id!(SageProjectId, "project");
sage_id!(SageRootId, "root");
sage_id!(SageChatId, "chat");
sage_id!(SageAgentSessionId, "session");
sage_id!(SageTurnId, "turn");
sage_id!(SageItemId, "item");
sage_id!(SageActivityId, "activity");
sage_id!(SageServerRequestId, "request");
sage_id!(ClientIntentId, "intent");

macro_rules! counter {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u64);

        impl $name {
            pub const ZERO: Self = Self(0);

            pub fn new(value: u64) -> Result<Self, ContractError> {
                (value <= i64::MAX as u64).then_some(Self(value)).ok_or(
                    ContractError::InvalidCounter {
                        field: stringify!($name),
                    },
                )
            }

            pub fn get(self) -> u64 {
                self.0
            }

            pub fn next(self) -> Result<Self, ContractError> {
                self.0
                    .checked_add(1)
                    .filter(|value| *value <= i64::MAX as u64)
                    .map(Self)
                    .ok_or(ContractError::CounterExhausted {
                        field: stringify!($name),
                    })
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(&self.0)
            }
        }

        checked_deserialize!([] $name, |raw: String| {
            let invalid = ContractError::InvalidCounter {
                field: stringify!($name),
            };
            let canonical = raw == "0" || !raw.starts_with('0');
            if raw.is_empty() || !canonical || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(de::Error::custom(invalid));
            }
            Self::new(raw.parse().map_err(de::Error::custom)?)
        });
    };
}

counter!(ProjectGeneration);
counter!(RuntimeEpoch);
counter!(ProjectionRevision);

/// Whether an intent built on the `expected` view of a chat is still
/// current. `intent` is the revision of the chat's latest send-relevant
/// change and `current` its projection revision: the view may trail only
/// session-neutral changes, and may never be ahead of the chat.
pub fn admits_projection(
    intent: ProjectionRevision,
    current: ProjectionRevision,
    expected: ProjectionRevision,
) -> bool {
    (intent..=current).contains(&expected)
}
counter!(EntityRevision);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct BoundedVec<T, const MAX: usize>(Vec<T>);

impl<T, const MAX: usize> Default for BoundedVec<T, MAX> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T, const MAX: usize> BoundedVec<T, MAX> {
    pub fn new(field: &'static str, values: Vec<T>) -> Result<Self, ContractError> {
        if values.len() > MAX {
            return Err(ContractError::TooManyEntries {
                field,
                actual: values.len(),
                maximum: MAX,
            });
        }
        Ok(Self(values))
    }

    pub fn as_slice(&self) -> &[T] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.0
    }
}

impl<'de, T: Deserialize<'de>, const MAX: usize> Deserialize<'de> for BoundedVec<T, MAX> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct Visitor<T, const MAX: usize>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>, const MAX: usize> de::Visitor<'de> for Visitor<T, MAX> {
            type Value = BoundedVec<T, MAX>;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "at most {MAX} entries")
            }
            fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
            where
                A: de::SeqAccess<'de>,
            {
                let mut values = Vec::with_capacity(sequence.size_hint().unwrap_or(0).min(MAX));
                while let Some(value) = sequence.next_element()? {
                    if values.len() == MAX {
                        return Err(de::Error::custom("bounded list limit exceeded"));
                    }
                    values.push(value);
                }
                Ok(BoundedVec(values))
            }
        }
        deserializer.deserialize_seq(Visitor::<T, MAX>(PhantomData))
    }
}
