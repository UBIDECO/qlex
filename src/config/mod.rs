//! Language rules shared by the lexer and decoder.
//!
//! Build a [`Config`] directly or deserialize one with the `serde` feature.
//! Both paths work without a heap. [`Config::validate`] checks the rules
//! together, including marker collisions and duplicate string IDs.
//!
//! - [`WhitespaceConfig`] controls line endings and [`TabConfig`] controls
//!   tabs.
//! - [`StringRules`] maps names to [`StringConfig`] values with a payload
//!   [`Limit`].
//! - [`CommentsConfig`] uses [`Delim`] prefixes and [`DelimPair`] markers.

mod delim;
mod limit;
mod strings;
mod whitespace;
#[cfg(test)]
mod tests;

pub use delim::{Delim, DelimPair, MAX_SENTINEL_BYTES, MAX_SENTINEL_CHARS, delim_from_str};
pub use limit::Limit;
pub use strings::{MAX_RULE_NAME_LEN, MAX_STRING_RULES, StringConfig, StringRules};
pub use whitespace::{TabConfig, WhitespaceConfig};

use crate::error::ConfigError;
use crate::header::{LangName, QlexHeader, Version};

/// Complete format-agnostic lexical language specification (`no_std` /
/// `no_alloc`).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Config {
    /// Graphic-ASCII language identifier (`1..=255` bytes in `0x21..=0x7E`).
    pub name: LangName,
    /// Language specification semantic version.
    pub version: Version,
    /// Whitespace, tab, and line-ending rules.
    pub whitespace: WhitespaceConfig,
    /// Key-sorted map of up to 16 named string literal rules.
    #[cfg_attr(feature = "serde", serde(default))]
    pub strings: StringRules,
    /// Single-line, multi-line, and documentation comment rules.
    #[cfg_attr(feature = "serde", serde(default))]
    pub comments: CommentsConfig,
}

impl Config {
    /// Returns the `.qlex` binary stream header corresponding to this
    /// [`Config`].
    #[inline]
    pub fn header(&self) -> QlexHeader { QlexHeader::new(self.name.clone(), self.version) }

    /// Checks string limits, unique IDs and opening markers, sentinel lengths
    /// and the tab and newline settings.
    #[inline]
    pub fn validate(&self) -> Result<(), ConfigError> {
        crate::sentinel::SentinelTable::compile(self).map(|_| ())
    }
}

/// Single-line, multi-line, and documentation comment configuration
/// (`[comments]`).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct CommentsConfig {
    /// Prefix marker for single-line regular comments (e.g. `"--"`).
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_impl::delim::optional"
        )
    )]
    pub singleline: Option<Delim>,
    /// Prefix marker for single-line documentation comments (e.g. `"---"`).
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            rename = "doc-singleline",
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_impl::delim::optional"
        )
    )]
    pub doc_singleline: Option<Delim>,
    /// Opening and closing markers for multi-line regular comments (e.g. `"{-"`
    /// / `"-}"`).
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub multiline: Option<DelimPair>,
    /// Opening and closing markers for multi-line documentation comments (e.g.
    /// `"{--"` / `"--}"`).
    #[cfg_attr(
        feature = "serde",
        serde(default, rename = "doc-multiline", skip_serializing_if = "Option::is_none")
    )]
    pub doc_multiline: Option<DelimPair>,
}
