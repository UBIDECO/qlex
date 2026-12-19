//! Accept a single marker or an ordered, bounded sequence without buffering.

use core::fmt;

use serde::de::value::MapAccessDeserializer;
use serde::de::{Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{CommentRules, Delim, DelimPair, delim_from_str};

#[derive(Deserialize)]
#[serde(transparent)]
struct Prefix(#[serde(with = "super::delim")] Delim);

fn read_rules<'de, A, V, T>(
    mut seq: A,
    convert: impl Fn(V) -> T,
) -> Result<CommentRules<T>, A::Error>
where
    A: SeqAccess<'de>,
    V: Deserialize<'de>,
{
    let mut rules = CommentRules::default();
    while let Some(marker) = seq.next_element()? {
        rules.push(convert(marker)).map_err(A::Error::custom)?;
    }
    if rules.is_empty() {
        return Err(A::Error::custom("expected at least one comment marker"));
    }
    Ok(rules)
}

struct LineMarkers;

impl<'de> Visitor<'de> for LineMarkers {
    type Value = CommentRules<Delim>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a line prefix or an array of line prefixes")
    }

    fn visit_str<E: Error>(self, v: &str) -> Result<Self::Value, E> {
        delim_from_str(v).map(Into::into).map_err(E::custom)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        read_rules(seq, |Prefix(marker)| marker)
    }
}

// A derived struct can also accept a positional tuple. In human-readable
// arrays require the same named fields as a standalone delimiter pair.
struct Block(DelimPair);

impl<'de> Deserialize<'de> for Block {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        if !de.is_human_readable() {
            return DelimPair::deserialize(de).map(Block);
        }
        struct Pair;
        impl<'de> Visitor<'de> for Pair {
            type Value = Block;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a table with start and end markers")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Block, A::Error> {
                DelimPair::deserialize(MapAccessDeserializer::new(map)).map(Block)
            }
        }
        de.deserialize_map(Pair)
    }
}

struct BlockMarkers;

impl<'de> Visitor<'de> for BlockMarkers {
    type Value = CommentRules<DelimPair>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a delimiter pair or an array of delimiter pairs")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        DelimPair::deserialize(MapAccessDeserializer::new(map)).map(Into::into)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        read_rules(seq, |Block(pair)| pair)
    }
}

impl<'de> Deserialize<'de> for CommentRules<Delim> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        if de.is_human_readable() {
            de.deserialize_any(LineMarkers)
        } else {
            de.deserialize_seq(LineMarkers)
        }
    }
}

impl<'de> Deserialize<'de> for CommentRules<DelimPair> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        if de.is_human_readable() {
            de.deserialize_any(BlockMarkers)
        } else {
            de.deserialize_seq(BlockMarkers)
        }
    }
}

impl Serialize for CommentRules<Delim> {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        if ser.is_human_readable() &&
            let [marker] = &self[..]
        {
            return ser.serialize_str(marker.as_str());
        }
        ser.collect_seq(self.iter().map(|marker| marker.as_str()))
    }
}

impl Serialize for CommentRules<DelimPair> {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        if ser.is_human_readable() &&
            let [pair] = &self[..]
        {
            return pair.serialize(ser);
        }
        self[..].serialize(ser)
    }
}
