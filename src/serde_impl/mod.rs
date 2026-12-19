//! Serde support for the parts of the configuration that need more than a
//! derive. All visitors construct their values directly in fixed-capacity
//! storage.

mod comments;
pub(crate) mod delim;
#[cfg(test)]
mod tests;

use core::fmt::{self, Formatter};
use core::num::NonZeroU32;

use serde::de::{Error, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::MAX_TOKEN_LEN;
use crate::config::{Limit, MAX_STRING_RULES, StringRules};
use crate::error::{ConfigError, LimitError};
use crate::header::AsciiName;

impl<'de> Deserialize<'de> for Limit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if deserializer.is_human_readable() {
            // Accept text shortcuts without buffering an untagged enum.
            deserializer.deserialize_any(LimitVisitor)
        } else {
            let bytes = NonZeroU32::deserialize(deserializer)?;
            Self::try_from_u32(bytes.get()).map_err(D::Error::custom)
        }
    }
}

struct LimitVisitor;

impl Visitor<'_> for LimitVisitor {
    type Value = Limit;

    fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "a byte count in 1..={MAX_TOKEN_LEN} or a bit width from 1bit to 20bit")
    }

    fn visit_u64<E: Error>(self, v: u64) -> Result<Limit, E> {
        Limit::try_from_u64(v).map_err(E::custom)
    }

    fn visit_u128<E: Error>(self, v: u128) -> Result<Limit, E> {
        self.visit_u64(u64::try_from(v).unwrap_or(u64::MAX))
    }

    fn visit_i64<E: Error>(self, v: i64) -> Result<Limit, E> {
        self.visit_u64(u64::try_from(v).map_err(|_| E::custom(LimitError::InvalidSyntax))?)
    }

    fn visit_i128<E: Error>(self, v: i128) -> Result<Limit, E> {
        self.visit_u128(u128::try_from(v).map_err(|_| E::custom(LimitError::InvalidSyntax))?)
    }

    fn visit_str<E: Error>(self, v: &str) -> Result<Limit, E> {
        Limit::parse_str(v).map_err(E::custom)
    }

    fn visit_bytes<E: Error>(self, v: &[u8]) -> Result<Limit, E> {
        self.visit_str(core::str::from_utf8(v).map_err(E::custom)?)
    }
}

impl<const MAX: usize> Serialize for AsciiName<MAX> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de, const MAX: usize> Deserialize<'de> for AsciiName<MAX> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(AsciiNameVisitor::<MAX>)
    }
}

struct AsciiNameVisitor<const MAX: usize>;

impl<const MAX: usize> Visitor<'_> for AsciiNameVisitor<MAX> {
    type Value = AsciiName<MAX>;

    fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "a non-empty graphic ASCII string of at most {MAX} characters")
    }

    fn visit_str<E: Error>(self, v: &str) -> Result<Self::Value, E> {
        AsciiName::try_from_str(v).map_err(E::custom)
    }

    fn visit_bytes<E: Error>(self, v: &[u8]) -> Result<Self::Value, E> {
        AsciiName::try_from_bytes(v).map_err(E::custom)
    }
}

impl Serialize for StringRules {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len()))?;
        for (name, rule) in self {
            map.serialize_entry(name, rule)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for StringRules {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(StringRulesVisitor)
    }
}

struct StringRulesVisitor;

impl<'de> Visitor<'de> for StringRulesVisitor {
    type Value = StringRules;

    fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "a map of at most {MAX_STRING_RULES} named string rules")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut access: M) -> Result<StringRules, M::Error> {
        let mut rules = StringRules::new();
        while let Some((name, rule)) = access.next_entry()? {
            if rules
                .insert(name, rule)
                .map_err(M::Error::custom)?
                .is_some()
            {
                return Err(M::Error::custom(ConfigError::DuplicateRuleName));
            }
        }
        Ok(rules)
    }
}
