//! String literal rules and their sorted, fixed-capacity map.

use core::ops::Deref;

use amplify::confined::{self, HeaplessVec, heapless};
use amplify::num::u4;

use super::{Delim, Limit};
use crate::error::ConfigError;
use crate::header::AsciiName;

/// Maximum number of named string rules in [`StringRules`] (`u4` IDs `0..=15`).
pub const MAX_STRING_RULES: usize = 16;

/// Maximum ASCII byte length of a string rule key in [`StringRules`].
pub const MAX_RULE_NAME_LEN: usize = 64;

/// Configuration for a single named string literal rule (`[strings.<name>]`).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct StringConfig {
    /// 4-bit string subtype identifier (`0..=15`) encoded in the low nibble of
    /// `Token::String`.
    pub id: u4,
    /// Opening and closing delimiter sentinel (`1..=16` chars, `1..=64` UTF-8
    /// bytes).
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_impl::delim"))]
    pub delim: Delim,
    /// Maximum UTF-8 byte length of the string payload (`1..=MAX_TOKEN_LEN`).
    pub limit: Limit,
    /// Whether raw line endings are permitted inside the string literal.
    #[cfg_attr(feature = "serde", serde(default))]
    pub multiline: bool,
    /// Whether common leading indentation across non-empty lines following a
    /// newline is stripped.
    #[cfg_attr(feature = "serde", serde(default, rename = "newline-unindent"))]
    pub newline_unindent: bool,
    /// Optional escape prefix sentinel (e.g. `"\\"`).
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_impl::delim::optional"
        )
    )]
    pub escape: Option<Delim>,
}

/// Key-sorted `no_alloc` map of up to 16 named string rules (`u4` IDs
/// `0..=15`).
///
/// Entries are maintained in strictly ascending `AsciiName<64>` key order
/// across programmatic insertion and `serde` deserialization.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct StringRules(
    HeaplessVec<
        (AsciiName<MAX_RULE_NAME_LEN>, StringConfig),
        MAX_STRING_RULES,
        0,
        MAX_STRING_RULES,
        u8,
    >,
);

impl StringRules {
    /// Constructs an empty [`StringRules`] map.
    #[inline]
    pub fn new() -> Self { Self::default() }

    /// Returns the number of configured string rules (`0..=16`).
    #[inline]
    pub fn len(&self) -> usize { self.0.len() }

    /// Returns `true` if no string rules are configured.
    #[inline]
    pub fn is_empty(&self) -> bool { self.0.is_empty() }

    /// Returns the sorted `(name, rule)` slice.
    #[inline]
    pub fn as_slice(&self) -> &[(AsciiName<MAX_RULE_NAME_LEN>, StringConfig)] { self.0.as_slice() }

    /// Iterates over `(name, rule)` pairs in ascending key order.
    #[inline]
    pub fn iter(&self) -> core::slice::Iter<'_, (AsciiName<MAX_RULE_NAME_LEN>, StringConfig)> {
        self.0.as_slice().iter()
    }

    /// Looks up a [`StringConfig`] by rule name in `O(log N)` via binary
    /// search.
    #[inline]
    pub fn get(&self, name: &str) -> Option<&StringConfig> {
        let slice = self.0.as_slice();
        let idx = slice.binary_search_by(|(k, _)| k.as_str().cmp(name)).ok()?;
        Some(&slice[idx].1)
    }

    /// Looks up the `(name, rule)` entry at sorted position `index`.
    #[inline]
    pub fn get_index(&self, index: usize) -> Option<&(AsciiName<MAX_RULE_NAME_LEN>, StringConfig)> {
        self.0.as_slice().get(index)
    }

    /// Looks up the first `(name, rule)` entry matching the 4-bit rule
    /// identifier `id`.
    #[inline]
    pub fn get_by_id(&self, id: u4) -> Option<(&AsciiName<MAX_RULE_NAME_LEN>, &StringConfig)> {
        self.0
            .as_slice()
            .iter()
            .find(|(_, cfg)| cfg.id == id)
            .map(|(k, v)| (k, v))
    }

    /// Inserts or replaces a named [`StringConfig`] while preserving strictly
    /// sorted key order.
    ///
    /// Returns `Ok(Some(previous))` if `name` was already present, `Ok(None)`
    /// if inserted, or [`confined::Error::Oversize`] if 16 distinct rules are
    /// already present.
    pub fn insert(
        &mut self,
        name: AsciiName<MAX_RULE_NAME_LEN>,
        rule: StringConfig,
    ) -> Result<Option<StringConfig>, confined::Error> {
        match self.0.as_slice().binary_search_by(|(k, _)| k.cmp(&name)) {
            Ok(idx) => {
                let prev = core::mem::replace(&mut self.0.as_mut()[idx].1, rule);
                Ok(Some(prev))
            }
            Err(idx) => {
                if self.0.len() >= MAX_STRING_RULES {
                    return Err(confined::Error::Oversize {
                        len: self.0.len() + 1,
                        max_len: MAX_STRING_RULES,
                    });
                }
                self.0.push((name, rule))?;
                self.0.as_mut()[idx..].rotate_right(1);
                Ok(None)
            }
        }
    }

    /// Builds a [`StringRules`] map from an iterator of `(name, rule)` pairs,
    /// rejecting duplicate rule names with [`ConfigError::DuplicateRuleName`]
    /// and `> 16` rules with [`ConfigError::Confinement`].
    pub fn try_from_entries<I>(iter: I) -> Result<Self, ConfigError>
    where I: IntoIterator<Item = (AsciiName<MAX_RULE_NAME_LEN>, StringConfig)> {
        let mut rules = Self::new();
        for (name, cfg) in iter {
            if rules.get(name.as_str()).is_some() {
                return Err(ConfigError::DuplicateRuleName);
            }
            rules.insert(name, cfg)?;
        }
        Ok(rules)
    }
}

impl Deref for StringRules {
    type Target = [(AsciiName<MAX_RULE_NAME_LEN>, StringConfig)];

    #[inline]
    fn deref(&self) -> &Self::Target { self.0.as_slice() }
}

impl<'a> IntoIterator for &'a StringRules {
    type Item = &'a (AsciiName<MAX_RULE_NAME_LEN>, StringConfig);
    type IntoIter = core::slice::Iter<'a, (AsciiName<MAX_RULE_NAME_LEN>, StringConfig)>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter { self.iter() }
}

impl IntoIterator for StringRules {
    type Item = (AsciiName<MAX_RULE_NAME_LEN>, StringConfig);
    type IntoIter = <heapless::Vec<
        (AsciiName<MAX_RULE_NAME_LEN>, StringConfig),
        MAX_STRING_RULES,
        u8,
    > as IntoIterator>::IntoIter;

    #[inline]
    fn into_iter(self) -> Self::IntoIter { self.0.into_iter() }
}
