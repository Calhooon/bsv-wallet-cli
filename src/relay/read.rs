//! What the relay reads of a caller's words: the shape a token must have to
//! be registered, and the typed read of a callback's body.
//!
//! A callback's body is never built into a value. [`CallbackWords`] reads it
//! from its first byte to its last, as the JSON parser reads any value, so
//! what is JSON and what is not is judged as it always was (the nesting a
//! value may have included), and keeps of it two short words at most: its
//! `txid` when that is 64 hex characters and its `txStatus` when that is at
//! most 32 of `[A-Za-z0-9_]`. Everything else it reads is dropped as it is
//! read ([`Dropped`]), so a body costs the relay its own bytes and nothing
//! per value in it.

use serde::de::{Deserialize, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use std::fmt;

/// The fewest characters of a token either door registers.
pub(super) const TOKEN_MIN: usize = 16;
/// The most characters of a token either door registers.
pub(super) const TOKEN_MAX: usize = 128;

/// The one rule for a token's shape, at both registration doors: 16 to 128
/// characters, each printable ASCII and none a space. `Err` is the refusal's
/// message. A token already in the table is never asked this.
pub(crate) fn token_shape(token: &str) -> Result<(), &'static str> {
    if token.len() < TOKEN_MIN {
        Err("token too short (min 16 chars)")
    } else if token.len() > TOKEN_MAX {
        Err("token too long (max 128 chars)")
    } else if !token.bytes().all(|b| b.is_ascii_graphic()) {
        Err("token must be printable ASCII without spaces")
    } else {
        Ok(())
    }
}

/// The most levels a callback's arrays and objects nest. A page wraps each
/// payload in two more and its reader, the JSON parser's own limit, takes
/// 127: a payload within this bound never stops its page from being read.
/// An event with a merkle path nests a handful.
pub(crate) const NESTING_MAX: usize = 64;

/// The answer to a callback nested deeper, worded as the framework words a
/// body that is not JSON.
pub(crate) const TOO_DEEP: &str =
    "Failed to parse the request body as JSON: nested deeper than 64 levels";

/// Whether `json` nests more than `most` levels. Nothing is allocated. Of a
/// text that is not JSON the count is right up to the byte a parser stops at.
pub(crate) fn nested_deeper_than(most: usize, json: &[u8]) -> bool {
    let (mut depth, mut in_string, mut escaped) = (0_usize, false, false);
    for byte in json {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => in_string = !in_string,
            _ if in_string => {}
            b'[' | b'{' => depth += 1,
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth > most {
            return true;
        }
    }
    false
}

/// A transaction id as the log shows one: 64 hex characters.
fn is_txid(word: &str) -> bool {
    word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A status as the log shows one: at most 32 of `[A-Za-z0-9_]`.
fn is_status(word: &str) -> bool {
    word.len() <= 32 && word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The two members of a callback the relay reads by name.
fn is_logged_member(name: &str) -> bool {
    matches!(name, "txid" | "txStatus")
}

/// What the relay keeps of a callback's body: the two words its log line
/// shows, each only in its shape. A member that is absent, not a string or
/// not in its shape is `None`, and the line shows a fixed placeholder.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct CallbackWords {
    /// The body's `txid`, when it is 64 hex characters.
    pub(super) txid: Option<String>,
    /// The body's `txStatus`, when it is at most 32 of `[A-Za-z0-9_]`.
    pub(super) status: Option<String>,
}

/// What every reader here does with a value it keeps nothing of: a scalar
/// other than a string, and an array, whose elements are read one at a
/// time, each dropped before the next. Each is read as `$value`.
macro_rules! nothing_kept {
    ($value:expr) => {
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("any JSON value")
        }
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
            Ok($value)
        }
        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
            Ok($value)
        }
        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
            Ok($value)
        }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
            Ok($value)
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok($value)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut elements: A) -> Result<Self::Value, A::Error> {
            while elements.next_element::<Dropped>()?.is_some() {}
            Ok($value)
        }
    };
}

/// Any JSON value, read to its end and dropped.
pub(super) struct Dropped;

impl<'de> Deserialize<'de> for Dropped {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        from.deserialize_any(Scan(None)).map(|_| Self)
    }
}

/// Any JSON value, read to its end: a string in `shape` is kept, anything
/// else dropped.
struct Shaped(fn(&str) -> bool);

impl<'de> DeserializeSeed<'de> for Shaped {
    type Value = Option<String>;

    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<Self::Value, D::Error> {
        from.deserialize_any(Scan(Some(self.0)))
    }
}

/// The reader of one value: it keeps a string its shape accepts and
/// nothing else, and reads an object's members as an array's elements, one
/// at a time, each dropped before the next is read.
struct Scan(Option<fn(&str) -> bool>);

impl<'de> Visitor<'de> for Scan {
    type Value = Option<String>;

    nothing_kept!(None);

    fn visit_str<E>(self, word: &str) -> Result<Self::Value, E> {
        Ok(self.0.filter(|shape| shape(word)).map(|_| word.to_string()))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<Self::Value, A::Error> {
        while members.next_entry::<Dropped, Dropped>()?.is_some() {}
        Ok(None)
    }
}

impl<'de> Deserialize<'de> for CallbackWords {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        from.deserialize_any(Body)
    }
}

/// The reader of a callback's body: any JSON value; of an object, the two
/// members the log shows, the last of each name as a parsed value holds it.
struct Body;

impl<'de> Visitor<'de> for Body {
    type Value = CallbackWords;

    nothing_kept!(CallbackWords::default());

    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(CallbackWords::default())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<Self::Value, A::Error> {
        let mut words = CallbackWords::default();
        while let Some(name) = members.next_key_seed(Shaped(is_logged_member))? {
            match name.as_deref() {
                Some("txid") => words.txid = members.next_value_seed(Shaped(is_txid))?,
                Some(_) => words.status = members.next_value_seed(Shaped(is_status))?,
                None => {
                    members.next_value::<Dropped>()?;
                }
            }
        }
        Ok(words)
    }
}
