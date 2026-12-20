//! Failures in the second stage of token processing.

use amplify::io::IoError;

use super::{DecodeStreamError, SourceSpan};
use crate::BracketKind;
use crate::post::{MAX_INDENT_DEPTH, MAX_LEADING_WS_RUNS};

/// The first bracket or indentation rule violated in the normalized input.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Display, Error)]
#[display(doc_comments)]
pub enum PostError {
    /// stray closing bracket `{found:#}`
    StrayCloser {
        /// The closer which has no open bracket to match.
        found: BracketKind,
    },
    /// mismatched closing bracket `{found:#}`, expected `{expected:#}`
    MismatchedCloser {
        /// The innermost open bracket.
        expected: BracketKind,
        /// The closer found instead of its match.
        found: BracketKind,
    },
    /// unclosed bracket `{kind}`, expected `{kind:#}`
    UnclosedBracket {
        /// The opener still on the stack at the end of input.
        kind: BracketKind,
    },
    /// bracket nesting exceeds the limit of {max}
    BracketDepthExceeded {
        /// The effective depth bound.
        max: u16,
    },
    /// dedent does not match an earlier indentation level
    InvalidDedent,
    /// ambiguous indentation from mixed tabs and spaces
    AmbiguousIndentation,
    /// indentation exceeds {MAX_INDENT_DEPTH} levels
    IndentDepthExceeded,
    /// indentation exceeds {MAX_LEADING_WS_RUNS} whitespace runs
    LeadingWhitespaceExceeded,
}

/// A bracket or indentation error in normalized source coordinates.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Display, Error)]
#[display("{error}")]
pub struct PostDiagnostic {
    /// The violated rule.
    pub error: PostError,
    /// Location of the offending delimiter or indentation.
    pub span: SourceSpan,
    /// Location of the corresponding opener for a mismatched closer.
    pub opener: Option<SourceSpan>,
}

/// Post-processing failed. Discard any partial output.
#[allow(clippy::large_enum_variant)] // Header errors retain both inline language names.
#[derive(Clone, Eq, PartialEq, Debug, Display, Error, From)]
#[display(inner)]
pub enum PostFailure {
    /// Invalid brackets or indentation.
    #[from]
    Diagnostic(PostDiagnostic),
    /// Malformed input or a read failure.
    #[from]
    Decode(DecodeStreamError),
    /// Writing or flushing the output failed.
    #[from]
    Io(IoError),
}

amplify::stringly::impl_into_stringly_standard!(PostError);
amplify::stringly::impl_into_stringly_standard!(PostDiagnostic);
amplify::stringly::impl_into_stringly_standard!(PostFailure);
