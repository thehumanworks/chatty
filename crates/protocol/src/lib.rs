//! Shared wire types for Chatty clients and servers.
//!
//! ```
//! use chatty_protocol::{Request, Reply};
//!
//! let request: Request = serde_json::from_str(
//!     r#"{"op":"read_after","channel":"dev","after":0,"limit":2}"#,
//! )?;
//! let reply: Reply = serde_json::from_str(r#"{"messages":[],"floor":0,"tail":0}"#)?;
//! assert!(request.accepts_reply(&reply));
//! # Ok::<(), serde_json::Error>(())
//! ```

// Serde's derived structs also accept positional arrays. Use its generated
// field handling only after the decoder has established an object boundary.
macro_rules! object_only {
    ($ty:ident) => {
        impl serde::Serialize for $ty {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                Self::serialize(self, serializer)
            }
        }

        impl<'de> serde::Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
                struct Object;
                impl<'de> serde::de::Visitor<'de> for Object {
                    type Value = $ty;

                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("a JSON object")
                    }

                    fn visit_map<M: serde::de::MapAccess<'de>>(
                        self,
                        map: M,
                    ) -> Result<Self::Value, M::Error> {
                        $ty::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    }
                }
                decoder.deserialize_map(Object)
            }
        }
    };
}

mod collaboration;
mod exchange;
mod reaction;
mod reply;
mod request;
mod tools;
mod types;

pub use collaboration::*;
pub use reaction::*;
pub use reply::*;
pub use request::Request;
pub use tools::*;
pub use types::*;
