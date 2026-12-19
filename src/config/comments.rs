//! Ordered alternatives for each comment kind.

use core::ops::Deref;

use amplify::confined::{self, HeaplessVec};

use super::{Delim, DelimPair};
use crate::token::{Comment, CommentKind};

/// Number of alternatives per kind that fit the comment subtype nibble.
pub const MAX_COMMENT_RULES: usize = 4;

/// Markers in wire order. An empty list disables this kind of comment.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct CommentRules<T>(HeaplessVec<T, MAX_COMMENT_RULES, 0, MAX_COMMENT_RULES, u8>);

impl<T> Default for CommentRules<T> {
    fn default() -> Self { Self(Default::default()) }
}

impl<T> From<T> for CommentRules<T> {
    fn from(marker: T) -> Self {
        let mut rules = Self::default();
        rules.push(marker).expect("one marker fits");
        rules
    }
}

impl<T> Deref for CommentRules<T> {
    type Target = [T];

    fn deref(&self) -> &[T] { self.0.as_slice() }
}

impl<T> CommentRules<T> {
    /// Append a marker, retaining the indices of existing markers.
    pub fn push(&mut self, marker: T) -> Result<(), confined::Error> { self.0.push(marker) }

    /// Whether this comment kind is disabled.
    pub fn is_empty(&self) -> bool { self.0.is_empty() }
}

/// Single-line, multi-line, and documentation comment configuration.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields, rename_all = "kebab-case"))]
pub struct CommentsConfig {
    /// Regular line prefixes.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "CommentRules::is_empty"))]
    pub singleline: CommentRules<Delim>,
    /// Documentation line prefixes.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "CommentRules::is_empty"))]
    pub doc_singleline: CommentRules<Delim>,
    /// Regular block delimiters.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "CommentRules::is_empty"))]
    pub multiline: CommentRules<DelimPair>,
    /// Documentation block delimiters.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "CommentRules::is_empty"))]
    pub doc_multiline: CommentRules<DelimPair>,
}

impl CommentsConfig {
    /// Resolve a wire subtype to its exact opening and optional closing
    /// markers.
    pub fn markers(&self, comment: Comment) -> Option<(&str, Option<&str>)> {
        let i = comment.index();
        let pair = match comment.kind() {
            CommentKind::SingleLine => return Some((self.singleline.get(i)?.as_str(), None)),
            CommentKind::DocSingleLine => {
                return Some((self.doc_singleline.get(i)?.as_str(), None));
            }
            CommentKind::MultiLine => self.multiline.get(i)?,
            CommentKind::DocMultiLine => self.doc_multiline.get(i)?,
        };
        Some((pair.start.as_str(), Some(pair.end.as_str())))
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (Comment, &str, Option<&str>)> {
        (0..=15).filter_map(|n| {
            let comment = Comment::from_subtype_nibble(n)?;
            let (start, end) = self.markers(comment)?;
            Some((comment, start, end))
        })
    }
}
