//! Unified `no_std` / `no_alloc` error types for `qlex`.

mod display;
mod post;

use core::num::ParseIntError;
use core::str::Utf8Error;

use amplify::confined;
/// Errors validating a language name or string rule key.
pub use amplify::confined::ConfinedAsciiError as AsciiNameError;
use amplify::io::IoError;
use amplify::num::u4;
pub use post::{PostDiagnostic, PostError, PostFailure};
use strict_encoding::DecodeError;

use crate::header::{LangName, StreamFormat, Version};
use crate::token::Comment;

/// Errors constructing or parsing a [`Limit`](crate::Limit).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Display, Error, From)]
#[display(doc_comments)]
pub enum LimitError {
    /// limit must be at least 1
    Zero,
    /// limit {value} exceeds the maximum of {max}
    Oversize {
        /// Requested limit.
        value: u64,
        /// Largest supported limit.
        max: u32,
    },
    /// bit width `{bits}bit` is out of range (expected 1bit to {max}bit)
    InvalidBitWidth {
        /// Requested bit width.
        bits: u32,
        /// Widest supported bit width.
        max: u32,
    },
    /// invalid limit (expected a positive number or a bit width such as `8bit`)
    #[from(ParseIntError)]
    InvalidSyntax,
}

/// unknown bracket preset (expected an opening delimiter or a preset name)
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Display, Error)]
#[display(doc_comments)]
pub struct UnknownBracket;

/// Errors occurring when validating a lexer/decoder configuration.
#[derive(Clone, Eq, PartialEq, Hash, Debug, Display, Error, From)]
#[display(doc_comments)]
pub enum ConfigError {
    /// invalid configuration name: {0}
    #[from]
    InvalidName(AsciiNameError),
    /// max_len.chars must be in 1..={max} (got {chars})
    InvalidMaxLen {
        /// Requested character bound.
        chars: usize,
        /// Largest supported bound for the chosen error behavior.
        max: usize,
    },
    /// configuration confinement error: {0}
    #[from]
    Confinement(confined::Error),
    /// duplicate string rule name in configuration
    DuplicateRuleName,
    /// each string rule must have a unique ID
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
    /// whitespace.tab.spaces must be non-zero when joining tabs, unindenting or
    /// processing indentation
    ZeroTabSpaces,
    /// at least one newline sequence must be enabled in whitespace config
    NoNewlineEnabled,
}

/// Errors occurring during streaming lexical analysis (`Lexer`).
#[derive(Clone, Eq, PartialEq, Debug, Error, From)]
pub enum LexError {
    /// A read, write or flush failed.
    #[from]
    #[cfg_attr(feature = "std", from(std::io::Error))]
    Io(IoError),
    /// A lexer storage bound was exceeded.
    #[from]
    Confinement(confined::Error),
    /// The source contains an invalid UTF-8 sequence.
    #[from(Utf8Error)]
    InvalidUtf8,
    /// A token exceeded its length limit.
    TokenOversize {
        /// 1-byte `(type, subtype)` wire tag of the oversize token.
        tag: u8,
        /// Maximum permitted count, character length, or byte length for that
        /// token.
        max: usize,
    },
    /// Two consecutive tokens have the same kind and subtype.
    ConsecutiveSameToken {
        /// Repeated 1-byte `(type, subtype)` wire tag.
        tag: u8,
    },
    /// A string exceeded its logical character limit.
    StringTooLong {
        /// String rule identifier.
        ty: u4,
        /// Maximum logical character count.
        max: usize,
    },
    /// A string literal has no closing delimiter.
    UnterminatedString {
        /// 4-bit string rule identifier.
        ty: u4,
    },
    /// A comment has no closing delimiter.
    UnterminatedComment {
        /// Comment subtype.
        kind: Comment,
    },
    /// A single-line string literal contains a newline.
    NewlineInSingleLineString {
        /// 4-bit string rule identifier.
        ty: u4,
    },
}

/// A source position. Lexing uses the original input and post-processing uses
/// normalized text. One-based coordinates can reach `u32::MAX + 1` at the end
/// of a stream.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct SourcePosition {
    /// Zero-based byte offset from the start of the stream.
    pub offset: u64,
    /// One-based line number. CRLF, lone CR and lone LF each start a new line.
    pub line: u64,
    /// One-based Unicode scalar column. A tab or malformed UTF-8 sequence
    /// counts once.
    pub column: u64,
}

/// Half-open range of source positions.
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
#[display(doc_comments)]
pub enum LexFailure {
    /// lexing failed with {count} source error(s) reported through the
    /// callback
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

/// Errors validating a `.qlex` or `.plex` stream and reconstructing its source.
// `no_alloc` support precludes boxing inline `LangName` (`HeaplessString<255>`) fields.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Eq, PartialEq, Debug, Error, From)]
pub enum DecodeStreamError {
    /// A strict decoding error in the input stream.
    #[from]
    #[from(confined::Error)]
    #[from(Utf8Error)]
    Decode(DecodeError),
    /// A read, write or flush failed.
    #[from]
    #[cfg_attr(feature = "std", from(std::io::Error))]
    Io(IoError),
    /// A file is too short for a signature or starts with an unknown one.
    InvalidMagic,
    /// A file has a different format than the required one.
    FormatMismatch {
        /// Format required by the caller.
        expected: StreamFormat,
        /// Format named by the signature of the file.
        found: StreamFormat,
    },
    /// A post-processing record appeared in a raw lexical stream.
    UnexpectedPlexToken {
        /// The offending wire tag.
        tag: u8,
    },
    /// A bracket uses a preset disabled by the configuration.
    UnconfiguredBracket {
        /// Disabled bracket kind.
        kind: crate::config::BracketKind,
    },
    /// A bracket has the wrong kind or depth, exceeds the depth bound,
    /// or is still open at EOF.
    UnbalancedBracket {
        /// Zero-based depth of the offending bracket.
        depth: u16,
    },
    /// An indent or dedent exceeds the stack bounds, or an indent is
    /// still open at EOF.
    UnbalancedIndent,
    /// The language in the header differs from the configured language.
    HeaderNameMismatch {
        /// Language name expected by `Config`.
        expected: LangName,
        /// Language name decoded from the stream header.
        found: LangName,
    },
    /// The language version differs from the configured version.
    HeaderVersionMismatch {
        /// Version expected by `Config`.
        expected: Version,
        /// Version decoded from the stream header.
        found: Version,
    },
    /// The stream uses a string rule absent from the configuration.
    UnknownStringType {
        /// Unconfigured 4-bit string rule identifier.
        ty: u4,
    },
    /// The stream uses an unconfigured comment kind.
    UnconfiguredComment {
        /// Unconfigured comment subtype.
        kind: Comment,
    },
    /// The stream contains tabs but the language requires expanding them.
    UnexpectedTabs,
    /// The stream contains a line break but the language has no newline rule.
    NoNewlineConfigured,
    /// A decoded token exceeded its length limit.
    TokenOversize {
        /// 1-byte `(type, subtype)` wire tag.
        tag: u8,
        /// Decoded count, char length, or byte length.
        len: usize,
        /// Maximum permitted count, char length, or byte length.
        max: usize,
    },
    /// A decoded token is shorter than its minimum length.
    TokenUndersize {
        /// 1-byte `(type, subtype)` wire tag.
        tag: u8,
        /// Decoded length.
        len: usize,
        /// Minimum required length.
        min: usize,
    },
    /// Two consecutive tokens have the same kind and subtype.
    ConsecutiveSameToken {
        /// Repeated 1-byte `(type, subtype)` wire tag.
        tag: u8,
    },
    /// The token contents violate the language rules.
    InvalidTokenPayload {
        /// 1-byte `(type, subtype)` wire tag.
        tag: u8,
        /// Static description of the violated invariant.
        reason: &'static str,
    },
}

amplify::stringly::impl_into_stringly_standard!(LimitError);
amplify::stringly::impl_into_stringly_standard!(ConfigError);
amplify::stringly::impl_into_stringly_standard!(LexError);
amplify::stringly::impl_into_stringly_standard!(LexFailure);
amplify::stringly::impl_into_stringly_standard!(DecodeStreamError);

#[cfg(test)]
mod tests {
    use core::error::Error as CoreError;
    use core::fmt::{self, Write};
    use core::num::NonZeroU8;

    use amplify::confined;
    use amplify::io::{ErrorKind, IoError};
    use amplify::num::{u2, u4};
    use strict_encoding::DecodeError;

    use super::{AsciiNameError, ConfigError, DecodeStreamError, LexError, LimitError};
    use crate::header::{LangName, Version};
    use crate::test_support::build_parseltongue_config;
    use crate::token::{Comment, Token, Whitespace};
    use crate::{MAX_TOKEN_LEN, TokenBuf};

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

        fn as_str(&self) -> &str { core::str::from_utf8(&self.buf[..self.len]).unwrap() }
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
    fn token_names_and_length_units_use_the_active_configuration_without_allocation() {
        let config = build_parseltongue_config();
        for (token, max, expected) in [
            (Token::Punct('+'), 1, "punctuation token exceeds the limit of 1 character"),
            (
                Token::Whitespace(Whitespace::Spaces(NonZeroU8::MIN)),
                255,
                "more than 255 consecutive spaces",
            ),
            (
                Token::Whitespace(Whitespace::Tabs(NonZeroU8::MIN)),
                255,
                "more than 255 consecutive tabs",
            ),
            (
                Token::Whitespace(Whitespace::Newline(NonZeroU8::MIN)),
                255,
                "more than 255 consecutive line breaks",
            ),
            (
                Token::Comment(Comment::DocSingleLine(u2::ZERO)),
                8,
                "single-line documentation comment exceeds the limit of 8 bytes",
            ),
            (
                Token::String { ty: u4::with(3) },
                1,
                "`backtick` string literal exceeds the limit of 1 byte",
            ),
        ] {
            let err = LexError::TokenOversize {
                tag: token.tag_byte(),
                max,
            };
            assert_eq!(StackText::render(&err.display_with(&config)).as_str(), expected);
        }

        let missing = LexError::UnterminatedString { ty: u4::with(15) };
        assert_eq!(
            StackText::render(&missing.display_with(&config)).as_str(),
            "unterminated string literal"
        );
        let short = DecodeStreamError::TokenUndersize {
            tag: Token::TAG_IDENT,
            len: 0,
            min: 1,
        };
        assert_eq!(
            StackText::render(&short).as_str(),
            "decoded identifier must contain at least 1 byte (found 0 bytes)"
        );
    }

    #[test]
    fn name_errors_preserve_the_charset_and_configured_rule_names() {
        let invalid = LangName::try_from_bytes(b"a b").unwrap_err();
        let AsciiNameError::Ascii(cause) = invalid else {
            panic!("expected a charset error");
        };
        assert_eq!(cause.pos, 1);
        assert_eq!(invalid.source().unwrap().downcast_ref(), Some(&cause));
        assert_eq!(DecodeError::from(invalid), DecodeError::Ascii(cause));
        let decode = DecodeStreamError::Decode(invalid.into());
        assert!(StackText::render(&decode).as_str().contains("AsciiGraphic"));

        let config = build_parseltongue_config();
        let ty = u4::with(3);
        for (max, expected) in [
            (1, "`backtick` string literal exceeds the limit of 1 character"),
            (2, "`backtick` string literal exceeds the limit of 2 characters"),
        ] {
            let err = LexError::StringTooLong { ty, max };
            assert_eq!(StackText::render(&err.display_with(&config)).as_str(), expected);
        }
        let newline = LexError::NewlineInSingleLineString { ty };
        assert_eq!(
            StackText::render(&newline.display_with(&config)).as_str(),
            "`backtick` string literals cannot contain line breaks"
        );
        assert_eq!(
            StackText::render(&newline).as_str(),
            "single-line string literals cannot contain line breaks"
        );
        let missing = DecodeStreamError::UnknownStringType { ty: u4::with(15) };
        assert_eq!(
            StackText::render(&missing.display_with(&config)).as_str(),
            "stream uses a string rule missing from the configuration"
        );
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
            "limit 1048577 exceeds the maximum of 1048576"
        );

        let parse_int_err = "abc".parse::<u32>().unwrap_err();
        assert_eq!(LimitError::from(parse_int_err), LimitError::InvalidSyntax);

        let cfg_err = ConfigError::InvalidMaxLen { chars: 17, max: 16 };
        assert_core_error(&cfg_err);
        assert!(StackText::render(&cfg_err).as_str().contains("got 17"));
        assert_eq!(
            StackText::render(&ConfigError::DuplicateRuleName).as_str(),
            "duplicate string rule name in configuration"
        );

        let name_err = AsciiNameError::from(confined::Error::Undersize { len: 0, min_len: 1 });
        assert_eq!(
            DecodeError::from(name_err),
            DecodeError::Confinement(confined::Error::Undersize { len: 0, min_len: 1 })
        );
        assert_eq!(
            name_err.source().unwrap().downcast_ref::<confined::Error>(),
            Some(&confined::Error::Undersize { len: 0, min_len: 1 })
        );
        assert_eq!(ConfigError::from(name_err), ConfigError::InvalidName(name_err));

        let lex_oversize = LexError::TokenOversize {
            tag: Token::Ident.tag_byte(),
            max: 255,
        };
        assert_core_error(&lex_oversize);
        assert_eq!(
            StackText::render(&lex_oversize).as_str(),
            "identifier exceeds the limit of 255 bytes"
        );

        let lex_consec = LexError::ConsecutiveSameToken {
            tag: Token::String { ty: u4::with(0) }.tag_byte(),
        };
        assert_eq!(
            StackText::render(&lex_consec).as_str(),
            "consecutive string literals are not allowed"
        );

        let lex_unterm_comment = LexError::UnterminatedComment {
            kind: Comment::DocMultiLine(u2::ZERO),
        };
        assert_eq!(
            StackText::render(&lex_unterm_comment).as_str(),
            "unterminated multi-line documentation comment"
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
            assert!(matches!(DecodeStreamError::from(std_err2), DecodeStreamError::Io(_)));
        }

        let dec_consec = DecodeStreamError::ConsecutiveSameToken {
            tag: Token::Comment(Comment::MultiLine(u2::ZERO)).tag_byte(),
        };
        assert_core_error(&dec_consec);
        assert_eq!(
            StackText::render(&dec_consec).as_str(),
            "consecutive multi-line comments are not allowed"
        );

        let dec_unconf = DecodeStreamError::UnconfiguredComment {
            kind: Comment::SingleLine(u2::ZERO),
        };
        assert_eq!(
            StackText::render(&dec_unconf).as_str(),
            "single-line comments are disabled in this configuration"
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
        assert!(
            StackText::render(&dec_name)
                .as_str()
                .contains("ParselTongue")
        );

        #[cfg(feature = "alloc")]
        {
            use alloc::string::String;
            assert!(String::from(lim_err).contains("1048577"));
            assert!(String::from(cfg_err).contains("got 17"));
            assert_eq!(
                String::from(lex_unterm_comment),
                "unterminated multi-line documentation comment"
            );
            assert_eq!(
                String::from(dec_unconf),
                "single-line comments are disabled in this configuration"
            );
        }
    }
}
