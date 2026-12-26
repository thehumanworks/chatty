use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

// Tokens and logical identities have the same JSON representation. Distinct
// types prevent passing a session as a page receipt or a reader as a worker.
macro_rules! nonempty_text {
    ($($name:ident),+) => {$(
        #[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
        #[serde(try_from = "String")]
        #[schemars(extend("minLength" = 1))]
        pub struct $name(String);

        impl TryFrom<String> for $name {
            type Error = &'static str;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                if value.is_empty() {
                    Err(concat!(stringify!($name), " cannot be empty"))
                } else {
                    Ok(Self(value))
                }
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
    )+};
}

nonempty_text!(
    Channel, Author, Key, Reader, Worker, Session, Receipt, Attempt, CallId
);

/// Last accounted-for position. Zero denotes the start of a channel.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[schemars(extend("maximum" = u64::MAX))]
pub struct Position(pub u64);

/// Permanent one-based message number within one channel.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[schemars(extend("maximum" = u64::MAX))]
pub struct Sequence(pub NonZeroU64);

/// One-based lease number scoped to a single work message.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[schemars(extend("maximum" = u64::MAX))]
pub struct Generation(pub NonZeroU64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", try_from = "String")]
#[schemars(!try_from)]
pub enum Kind {
    Note,
    Work,
}

// The default enum decoder would also accept {"note": null}.
impl TryFrom<String> for Kind {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "note" => Ok(Self::Note),
            "work" => Ok(Self::Work),
            _ => Err("expected note or work"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct Message {
    pub seq: Sequence,
    pub author: Author,
    pub key: Key,
    pub kind: Kind,
    pub body: String,
}

object_only!(Message);

/// A page that requires an acknowledgement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "Vec<Message>")]
#[schemars(extend("minItems" = 1))]
pub struct Messages(Vec<Message>);

impl TryFrom<Vec<Message>> for Messages {
    type Error = &'static str;

    fn try_from(messages: Vec<Message>) -> Result<Self, Self::Error> {
        if messages.is_empty() {
            return Err("a receipted page needs at least one message");
        }
        Ok(Self(messages))
    }
}

impl AsRef<[Message]> for Messages {
    fn as_ref(&self) -> &[Message] {
        &self.0
    }
}

/// A successful retirement always carries the literal `true`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "bool", into = "bool")]
#[schemars(extend("const" = true))]
pub struct Retired;

impl TryFrom<bool> for Retired {
    type Error = &'static str;

    fn try_from(value: bool) -> Result<Self, Self::Error> {
        value.then_some(Self).ok_or("retired must be true")
    }
}

impl From<Retired> for bool {
    fn from(_: Retired) -> bool {
        true
    }
}
