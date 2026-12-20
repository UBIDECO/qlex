//! Serde support for the parts of the configuration that need more than a
//! derive. All visitors construct their values directly in fixed-capacity
//! storage.

mod comments;
pub(crate) mod delim;
mod post;
#[cfg(test)]
mod tests;

use core::fmt::{self, Formatter};
use core::num::NonZeroU32;

use serde::de::{Error, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::config::{Bound, MAX_STRING_RULES, StringRules};
use crate::error::{ConfigError, LimitError};

impl<'de, const TOP: u32> Deserialize<'de> for Bound<TOP> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if deserializer.is_human_readable() {
            // Accept text shortcuts without buffering an untagged enum.
            deserializer.deserialize_any(LimitVisitor)
        } else {
            let value = NonZeroU32::deserialize(deserializer)?;
            Self::try_from_u32(value.get()).map_err(D::Error::custom)
        }
    }
}

struct LimitVisitor<const TOP: u32>;

impl<const TOP: u32> Visitor<'_> for LimitVisitor<TOP> {
    type Value = Bound<TOP>;

    fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        let bits = Bound::<TOP>::MAX_BITS;
        write!(formatter, "a number in 1..={TOP} or a bit width from 1bit to {bits}bit")
    }

    fn visit_u64<E: Error>(self, v: u64) -> Result<Self::Value, E> {
        Bound::try_from_u64(v).map_err(E::custom)
    }

    fn visit_u128<E: Error>(self, v: u128) -> Result<Self::Value, E> {
        self.visit_u64(u64::try_from(v).unwrap_or(u64::MAX))
    }

    fn visit_i64<E: Error>(self, v: i64) -> Result<Self::Value, E> {
        self.visit_u64(u64::try_from(v).map_err(|_| E::custom(LimitError::InvalidSyntax))?)
    }

    fn visit_i128<E: Error>(self, v: i128) -> Result<Self::Value, E> {
        self.visit_u128(u128::try_from(v).map_err(|_| E::custom(LimitError::InvalidSyntax))?)
    }

    fn visit_str<E: Error>(self, v: &str) -> Result<Self::Value, E> { v.parse().map_err(E::custom) }

    fn visit_bytes<E: Error>(self, v: &[u8]) -> Result<Self::Value, E> {
        self.visit_str(core::str::from_utf8(v).map_err(E::custom)?)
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
