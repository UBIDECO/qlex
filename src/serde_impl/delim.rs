//! String adapters for `Delim`, an alias for a confined heapless string.

use core::fmt::{self, Formatter};

use serde::de::{Error, Visitor};
use serde::{Deserializer, Serializer};

use crate::config::{Delim, MAX_SENTINEL_BYTES, delim_from_str};

pub(crate) fn serialize<S: Serializer>(val: &Delim, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(val.as_str())
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Delim, D::Error> {
    de.deserialize_str(DelimVisitor)
}

struct DelimVisitor;

impl Visitor<'_> for DelimVisitor {
    type Value = Delim;

    fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "a non-empty UTF-8 delimiter of at most {MAX_SENTINEL_BYTES} bytes")
    }

    fn visit_str<E: Error>(self, v: &str) -> Result<Delim, E> {
        delim_from_str(v).map_err(E::custom)
    }

    fn visit_bytes<E: Error>(self, v: &[u8]) -> Result<Delim, E> {
        self.visit_str(core::str::from_utf8(v).map_err(E::custom)?)
    }
}

pub(crate) mod optional {
    use core::fmt::{self, Formatter};

    use serde::de::{Error, Visitor};
    use serde::{Deserializer, Serialize, Serializer};

    use super::{Delim, DelimVisitor};

    pub(crate) fn serialize<S: Serializer>(
        val: &Option<Delim>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        val.as_ref().map(|d| d.as_str()).serialize(serializer)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Option<Delim>, D::Error> {
        de.deserialize_option(OptionalDelimVisitor)
    }

    struct OptionalDelimVisitor;

    impl<'de> Visitor<'de> for OptionalDelimVisitor {
        type Value = Option<Delim>;

        fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
            formatter.write_str("an optional delimiter")
        }

        fn visit_none<E: Error>(self) -> Result<Self::Value, E> { Ok(None) }

        fn visit_unit<E: Error>(self) -> Result<Self::Value, E> { Ok(None) }

        fn visit_some<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
            super::deserialize(de).map(Some)
        }

        fn visit_str<E: Error>(self, v: &str) -> Result<Self::Value, E> {
            DelimVisitor.visit_str(v).map(Some)
        }

        fn visit_bytes<E: Error>(self, v: &[u8]) -> Result<Self::Value, E> {
            DelimVisitor.visit_bytes(v).map(Some)
        }
    }
}
