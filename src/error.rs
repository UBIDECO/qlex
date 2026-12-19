//! Unified `no_std` / `no_alloc` error types for `qlex`.

use core::num::ParseIntError;
use core::str::Utf8Error;

use amplify::ascii::AsciiError;
use amplify::confined;
use amplify::io::IoError;
use amplify::num::u4;
use strict_encoding::DecodeError;

use crate::header::{LangName, Version};
use crate::token::Comment;

/// Errors occurring when validating or constructing an [`crate::header::AsciiName`] / [`LangName`].
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Display, Error, From)]
#[display(doc_comments)]
pub enum AsciiNameError {
    /// invalid ASCII name length: {0}
    #[from]
    Confinement(confined::Error),
    /// invalid ASCII name (expected graphic ASCII 0x21..=0x7E): {0}
    #[from]
    Ascii(AsciiError),
}

impl From<AsciiNameError> for DecodeError {
    #[inline]
    fn from(err: AsciiNameError) -> Self {
        match err {
            AsciiNameError::Confinement(e) => Self::Confinement(e),
            AsciiNameError::Ascii(e) => Self::Ascii(e),
        }
    }
}

/// Errors occurring when constructing, parsing, or decoding a [`Limit`](crate::Limit)
/// byte-length bound.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Display, Error, From)]
#[display(doc_comments)]
pub enum LimitError {
    /// token byte limit must be at least 1 (got 0)
    Zero,
    /// token byte limit {value} exceeds maximum {max}
    Oversize {
        /// Attempted byte limit.
        value: u64,
        /// Maximum supported byte limit (`MAX_TOKEN_LEN`).
        max: u32,
    },
    /// bit-width limit shortcut `{bits}bit` is out of range (expected 1..=20)
    InvalidBitWidth {
        /// Attempted bit width `N`.
        bits: u32,
    },
    /// invalid limit syntax (expected integer 1..=1048576 or `<1..=20>bit`)
    #[from(ParseIntError)]
    InvalidSyntax,
}

/// Errors occurring when validating a lexer/decoder configuration.
#[derive(Clone, Eq, PartialEq, Hash, Debug, Display, Error, From)]
#[display(doc_comments)]
pub enum ConfigError {
    /// invalid configuration name: {0}
    #[from]
    InvalidName(AsciiNameError),
    /// invalid string limit in configuration: {0}
    #[from]
    InvalidLimit(LimitError),
    /// configuration confinement error: {0}
    #[from]
    Confinement(confined::Error),
    /// duplicate string rule name in configuration
    DuplicateRuleName,
    /// duplicate string rule id {id} in configuration
    DuplicateStringId {
        /// Duplicated 4-bit string rule identifier.
        id: u4,
    },
    /// duplicate delimiter or comment sentinel in configuration
    DuplicateSentinel,
    /// delimiter, comment marker, or escape sentinel cannot be empty
    EmptySentinel,
    /// sentinel length {chars} chars exceeds maximum {max_chars} chars
    SentinelTooLong {
        /// Actual sentinel length in Unicode scalar values.
        chars: usize,
        /// Maximum supported sentinel length in Unicode scalar values.
        max_chars: usize,
    },
    /// whitespace.tab.spaces must be non-zero when joining tabs or unindenting
    ZeroTabSpaces,
    /// at least one newline sequence must be enabled in whitespace config
    NoNewlineEnabled,
}

/// Errors occurring during streaming lexical analysis (`Lexer`).
#[derive(Clone, Eq, PartialEq, Debug, Display, Error, From)]
#[display(doc_comments)]
pub enum LexError {
    /// lexer I/O error: {0}
    #[from]
    #[cfg_attr(feature = "std", from(std::io::Error))]
    Io(IoError),
    /// lexer confinement error: {0}
    #[from]
    Confinement(confined::Error),
    /// invalid UTF-8 sequence in source input
    #[from(Utf8Error)]
    InvalidUtf8,
    /// token with wire tag 0x{tag:02X} exceeds maximum limit of {max}
    TokenOversize {
        /// 1-byte `(type, subtype)` wire tag of the oversize token.
        tag: u8,
        /// Maximum permitted count, character length, or byte length for that token.
        max: usize,
    },
    /// disallowed consecutive tokens with identical wire tag 0x{tag:02X}
    ConsecutiveSameToken {
        /// Repeated 1-byte `(type, subtype)` wire tag.
        tag: u8,
    },
    /// unterminated string literal of type {ty}
    UnterminatedString {
        /// 4-bit string rule identifier.
        ty: u4,
    },
    /// unterminated {kind} comment
    UnterminatedComment {
        /// Comment subtype.
        kind: Comment,
    },
    /// newline is not allowed inside single-line string literal of type {ty}
    NewlineInSingleLineString {
        /// 4-bit string rule identifier.
        ty: u4,
    },
}

/// A position in the original source, before whitespace normalization.
/// One-based coordinates can reach `u32::MAX + 1` at the end of a stream.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct SourcePosition {
    /// Zero-based byte offset from the start of the stream.
    pub offset: u64,
    /// One-based line number. CRLF, lone CR and lone LF each start a new line.
    pub line: u64,
    /// One-based Unicode scalar column. A tab or malformed UTF-8 sequence counts once.
    pub column: u64,
}

/// Half-open range in the original input.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct SourceSpan {
    /// First position in the range.
    pub start: SourcePosition,
    /// Position immediately following the range.
    pub end: SourcePosition,
}

/// A source error delivered to the callback passed to [`Lexer::lex`](crate::Lexer::lex).
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct LexDiagnostic {
    /// The failed lexical rule.
    pub error: LexError,
    /// Source text responsible for the error.
    pub span: SourceSpan,
}

/// Unsuccessful lexing. Discard any output already written.
#[derive(Clone, Eq, PartialEq, Debug, Display, Error, From)]
pub enum LexFailure {
    /// Source diagnostics were delivered through the callback.
    #[display("lexing failed with {count} reported source error(s)")]
    Reported {
        /// Number of callbacks made for this stream.
        count: u32,
        /// Whether scanning stopped at the requested error limit.
        limit_reached: bool,
    },
    /// A stream failure prevented further processing.
    #[display(inner)]
    #[from]
    #[from(IoError)]
    Fatal(LexError),
}

/// Errors occurring when decoding a `.qlex` binary stream back into source code (`Decoder`).
// `no_alloc` support precludes boxing inline `LangName` (`HeaplessString<255>`) fields.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Eq, PartialEq, Debug, Display, Error, From)]
#[display(doc_comments)]
pub enum DecodeStreamError {
    /// .qlex strict decode error: {0}
    #[from]
    #[from(confined::Error)]
    #[from(Utf8Error)]
    Decode(DecodeError),
    /// decoder I/O error: {0}
    #[from]
    #[cfg_attr(feature = "std", from(std::io::Error))]
    Io(IoError),
    /// .qlex header language mismatch: expected `{expected}`, found `{found}`
    HeaderNameMismatch {
        /// Language name expected by `Config`.
        expected: LangName,
        /// Language name decoded from `.qlex` stream header.
        found: LangName,
    },
    /// .qlex header version mismatch: expected {expected}, found {found}
    HeaderVersionMismatch {
        /// Version expected by `Config`.
        expected: Version,
        /// Version decoded from `.qlex` stream header.
        found: Version,
    },
    /// .qlex stream references unconfigured string type {ty}
    UnknownStringType {
        /// Unconfigured 4-bit string rule identifier.
        ty: u4,
    },
    /// .qlex stream references unconfigured {kind} comment
    UnconfiguredComment {
        /// Unconfigured comment subtype.
        kind: Comment,
    },
    /// .qlex stream contains Tabs token when whitespace.tab.join is true
    UnexpectedTabs,
    /// .qlex stream contains Newline token when no newline is enabled
    NoNewlineConfigured,
    /// decoded token 0x{tag:02X} length {len} exceeds maximum {max}
    TokenOversize {
        /// 1-byte `(type, subtype)` wire tag.
        tag: u8,
        /// Decoded count, char length, or byte length.
        len: usize,
        /// Maximum permitted count, char length, or byte length.
        max: usize,
    },
    /// decoded token 0x{tag:02X} length {len} is below minimum {min}
    TokenUndersize {
        /// 1-byte `(type, subtype)` wire tag.
        tag: u8,
        /// Decoded length.
        len: usize,
        /// Minimum required length.
        min: usize,
    },
    /// disallowed consecutive tokens with identical wire tag 0x{tag:02X}
    ConsecutiveSameToken {
        /// Repeated 1-byte `(type, subtype)` wire tag.
        tag: u8,
    },
    /// invalid payload for token 0x{tag:02X}: {reason}
    InvalidTokenPayload {
        /// 1-byte `(type, subtype)` wire tag.
        tag: u8,
        /// Static description of the violated invariant.
        reason: &'static str,
    },
}

amplify::stringly::impl_into_stringly_standard!(AsciiNameError);
amplify::stringly::impl_into_stringly_standard!(LimitError);
amplify::stringly::impl_into_stringly_standard!(ConfigError);
amplify::stringly::impl_into_stringly_standard!(LexError);
amplify::stringly::impl_into_stringly_standard!(LexFailure);
amplify::stringly::impl_into_stringly_standard!(DecodeStreamError);

#[cfg(test)]
mod tests {
    use core::error::Error as CoreError;
    use core::fmt::{self, Write};

    use amplify::confined;
    use amplify::io::{ErrorKind, IoError};
    use amplify::num::u4;
    use strict_encoding::DecodeError;

    use super::{AsciiNameError, ConfigError, DecodeStreamError, LexError, LimitError};
    use crate::header::{LangName, Version};
    use crate::token::{Comment, Token};
    use crate::{TokenBuf, MAX_TOKEN_LEN};

    fn assert_core_error<E: CoreError>(err: &E) {
        assert!(err.source().is_none());
    }

    struct StackText {
        buf: [u8; 256],
        len: usize,
    }

    impl StackText {
        fn render(val: &impl fmt::Display) -> Self {
            let mut out = Self {
                buf: [0u8; 256],
                len: 0,
            };
            write!(out, "{val}").unwrap();
            out
        }

        fn as_str(&self) -> &str {
            core::str::from_utf8(&self.buf[..self.len]).unwrap()
        }
    }

    impl Write for StackText {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            let end = self.len + s.len();
            self.buf[self.len..end].copy_from_slice(s.as_bytes());
            self.len = end;
            Ok(())
        }
    }

    #[test]
    fn constants_and_error_display_are_no_alloc_clean() {
        assert_eq!(MAX_TOKEN_LEN, 1_048_576);
        assert_eq!(core::mem::size_of::<TokenBuf>(), 1 << 20);

        let lim_err = LimitError::Oversize {
            value: (1 << 20) + 1,
            max: MAX_TOKEN_LEN as u32,
        };
        assert_core_error(&lim_err);
        assert_eq!(
            StackText::render(&lim_err).as_str(),
            "token byte limit 1048577 exceeds maximum 1048576"
        );

        let parse_int_err = "abc".parse::<u32>().unwrap_err();
        assert_eq!(LimitError::from(parse_int_err), LimitError::InvalidSyntax);

        let cfg_err = ConfigError::from(lim_err);
        assert_core_error(&cfg_err);
        assert!(StackText::render(&cfg_err).as_str().contains("1048577"));
        assert_eq!(
            StackText::render(&ConfigError::DuplicateRuleName).as_str(),
            "duplicate string rule name in configuration"
        );

        let name_err = AsciiNameError::from(confined::Error::Undersize { len: 0, min_len: 1 });
        assert_core_error(&name_err);
        assert_eq!(
            DecodeError::from(name_err),
            DecodeError::Confinement(confined::Error::Undersize { len: 0, min_len: 1 })
        );
        assert_eq!(ConfigError::from(name_err), ConfigError::InvalidName(name_err));

        let lex_oversize = LexError::TokenOversize {
            tag: Token::Ident.tag_byte(),
            max: 255,
        };
        assert_core_error(&lex_oversize);
        assert!(StackText::render(&lex_oversize).as_str().contains("0x10"));

        let lex_consec = LexError::ConsecutiveSameToken {
            tag: Token::String { ty: u4::with(0) }.tag_byte(),
        };
        assert!(StackText::render(&lex_consec).as_str().contains("0x50"));

        // Verify derived `Comment` Display is used in `LexError` and `DecodeStreamError` diagnostics.
        let lex_unterm_comment = LexError::UnterminatedComment {
            kind: Comment::DocMultiLine,
        };
        assert_eq!(
            StackText::render(&lex_unterm_comment).as_str(),
            "unterminated doc-multi-line comment"
        );

        let bad_utf8 = core::hint::black_box([0xFFu8]);
        let utf8_err = core::str::from_utf8(&bad_utf8).unwrap_err();
        assert_eq!(LexError::from(utf8_err), LexError::InvalidUtf8);
        assert_eq!(
            DecodeStreamError::from(utf8_err),
            DecodeStreamError::Decode(DecodeError::Utf8(utf8_err))
        );
        assert_eq!(
            DecodeStreamError::from(confined::Error::Undersize { len: 0, min_len: 1 }),
            DecodeStreamError::Decode(DecodeError::Confinement(confined::Error::Undersize {
                len: 0,
                min_len: 1,
            }))
        );
        assert_eq!(
            LexError::from(IoError::from_kind(ErrorKind::UnexpectedEof)),
            LexError::Io(IoError::from_kind(ErrorKind::UnexpectedEof))
        );

        #[cfg(feature = "std")]
        {
            let std_err = std::io::Error::from(std::io::ErrorKind::BrokenPipe);
            assert!(matches!(LexError::from(std_err), LexError::Io(_)));
            let std_err2 = std::io::Error::from(std::io::ErrorKind::BrokenPipe);
            assert!(matches!(
                DecodeStreamError::from(std_err2),
                DecodeStreamError::Io(_)
            ));
        }

        let dec_consec = DecodeStreamError::ConsecutiveSameToken {
            tag: Token::Comment(Comment::MultiLine).tag_byte(),
        };
        assert_core_error(&dec_consec);
        assert!(StackText::render(&dec_consec).as_str().contains("0x32"));

        let dec_unconf = DecodeStreamError::UnconfiguredComment {
            kind: Comment::SingleLine,
        };
        assert_eq!(
            StackText::render(&dec_unconf).as_str(),
            ".qlex stream references unconfigured single-line comment"
        );

        let dec_hdr = DecodeStreamError::HeaderVersionMismatch {
            expected: Version::new(1, 0, 0),
            found: Version::new(2, 0, 0),
        };
        assert!(StackText::render(&dec_hdr).as_str().contains("1.0.0"));

        let dec_name = DecodeStreamError::HeaderNameMismatch {
            expected: LangName::try_from_str("ParselTongue").unwrap(),
            found: LangName::try_from_str("c++").unwrap(),
        };
        assert!(StackText::render(&dec_name).as_str().contains("ParselTongue"));

        #[cfg(feature = "alloc")]
        {
            use alloc::string::String;
            assert!(String::from(name_err).contains("invalid ASCII name length"));
            assert!(String::from(lim_err).contains("1048577"));
            assert!(String::from(cfg_err).contains("1048577"));
            assert_eq!(String::from(lex_unterm_comment), "unterminated doc-multi-line comment");
            assert_eq!(
                String::from(dec_unconf),
                ".qlex stream references unconfigured single-line comment"
            );
        }
    }
}
