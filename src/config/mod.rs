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
//! - [`PostProcessConfig`] selects matched brackets and layout rules.

mod comments;
mod delim;
mod limit;
mod post;
mod strings;
mod whitespace;
#[cfg(test)]
mod tests;

pub use comments::{CommentRules, CommentsConfig, MAX_COMMENT_RULES};
pub use delim::{Delim, DelimPair, MAX_SENTINEL_BYTES, MAX_SENTINEL_CHARS, delim_from_str};
pub use limit::{Bound, Limit};
pub use post::{BracketKind, BracketSet, BracketSetIter, DepthLimit, PostProcessConfig};
pub use strings::{
    MAX_FALLBACK_CHARS, MAX_RULE_NAME_LEN, MAX_STRING_RULES, MaxLen, StringConfig, StringRules,
};
pub use whitespace::{TabConfig, WhitespaceConfig};

use crate::error::ConfigError;
use crate::header::{LangName, QlexHeader, Version};

/// Complete format-agnostic lexical language specification (`no_std` /
/// `no_alloc`).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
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
    /// Second-stage bracket matching and indentation post-processing rules.
    #[cfg_attr(feature = "serde", serde(default, rename = "post-process"))]
    pub post_process: PostProcessConfig,
}

impl Config {
    /// Returns the language header shared by both token streams.
    #[inline]
    pub fn header(&self) -> QlexHeader { QlexHeader::new(self.name.clone(), self.version) }

    /// Checks string limits, unique IDs and opening markers, sentinel lengths
    /// and the tab and newline settings.
    #[inline]
    pub fn validate(&self) -> Result<(), ConfigError> {
        crate::sentinel::SentinelTable::compile(self).map(|_| ())
    }
}
