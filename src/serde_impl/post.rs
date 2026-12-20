//! Serde adapters for bracket names and sets.

use core::fmt::{self, Formatter};

use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::config::{BracketKind, BracketSet};

impl Serialize for BracketKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            serializer.serialize_str(self.open_str())
        } else {
            serializer.serialize_u8(self.as_u8())
        }
    }
}

impl<'de> Deserialize<'de> for BracketKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if deserializer.is_human_readable() {
            deserializer.deserialize_str(BracketKindVisitor)
        } else {
            let raw = u8::deserialize(deserializer)?;
            Self::from_u8(raw).ok_or_else(|| D::Error::custom("unknown BracketKind discriminant"))
        }
    }
}

struct BracketKindVisitor;

impl Visitor<'_> for BracketKindVisitor {
    type Value = BracketKind;

    fn expecting(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("the opening delimiter or the name of a bracket preset")
    }

    fn visit_str<E: Error>(self, v: &str) -> Result<BracketKind, E> {
        if matches!(v, "|" | "‖" | "||" | "[[" | "]]" | "{{" | "}}" | "<<" | ">>" | "((" | "))") {
            return Err(E::custom("symmetric or repeated same-character brackets are not allowed"));
        }
        v.parse().map_err(E::custom)
    }

    fn visit_bytes<E: Error>(self, v: &[u8]) -> Result<BracketKind, E> {
        self.visit_str(core::str::from_utf8(v).map_err(E::custom)?)
    }
}

impl Serialize for BracketSet {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            serializer.collect_seq(self.iter().map(BracketKind::open_str))
        } else {
            serializer.serialize_u32(self.bits())
        }
    }
}

impl<'de> Deserialize<'de> for BracketSet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if deserializer.is_human_readable() {
            deserializer.deserialize_seq(BracketSetVisitor)
        } else {
            let bits = u32::deserialize(deserializer)?;
            Self::from_bits(bits).ok_or_else(|| D::Error::custom("invalid BracketSet bitmask"))
        }
    }
}

struct BracketSetVisitor;

impl<'de> Visitor<'de> for BracketSetVisitor {
    type Value = BracketSet;

    fn expecting(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("an array of unique bracket presets")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<BracketSet, A::Error> {
        let mut set = BracketSet::EMPTY;
        while let Some(kind) = seq.next_element::<BracketKind>()? {
            if !set.insert(kind) {
                return Err(A::Error::custom(
                    "duplicate bracket preset in `post-process.brackets`",
                ));
            }
        }
        Ok(set)
    }
}
