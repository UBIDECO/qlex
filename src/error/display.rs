//! Translate compact token identifiers into source-language terminology.

use core::fmt;
use core::num::NonZeroU8;

use amplify::num::u4;
use strict_encoding::DecodeError;

use super::{DecodeStreamError, LexError};
use crate::post::PlexToken;
use crate::{Comment, Config, Token, Whitespace};

#[derive(Copy, Clone, Display)]
#[display(doc_comments)]
enum Name<'a> {
    /// identifier
    Ident,
    /// punctuation token
    Punct,
    /// {0}
    Comment(Comment),
    /// space token
    Spaces,
    /// tab token
    Tabs,
    /// newline token
    Newline,
    /// logical newline
    LogicalNewline,
    /// indent token
    Indent,
    /// dedent token
    Dedent,
    /// `{0}` string literal
    NamedString(&'a str),
    /// string literal
    String,
    /// unknown token
    Unknown,
}

impl<'a> Name<'a> {
    fn string(ty: u4, config: Option<&'a Config>) -> Self {
        match config.and_then(|cfg| cfg.strings.get_by_id(ty)) {
            Some((name, _)) => Self::NamedString(name.as_str()),
            None => Self::String,
        }
    }

    fn token(tag: u8, config: Option<&'a Config>) -> Self {
        const SPACES: u8 = Token::Whitespace(Whitespace::Spaces(NonZeroU8::MIN)).tag_byte();
        const TABS: u8 = Token::Whitespace(Whitespace::Tabs(NonZeroU8::MIN)).tag_byte();
        const NEWLINE: u8 = Token::Whitespace(Whitespace::Newline(NonZeroU8::MIN)).tag_byte();
        match tag {
            Token::TAG_IDENT => Self::Ident,
            Token::TAG_PUNCT => Self::Punct,
            SPACES => Self::Spaces,
            TABS => Self::Tabs,
            NEWLINE => Self::Newline,
            PlexToken::TAG_LOGICAL_NEWLINE => Self::LogicalNewline,
            PlexToken::TAG_INDENT => Self::Indent,
            PlexToken::TAG_DEDENT => Self::Dedent,
            _ if tag & 0xf0 == Token::TAG_STRING => Self::string(u4::with(tag & 0xf), config),
            _ if tag & 0xf0 == Token::TAG_COMMENT => {
                Comment::from_subtype_nibble(tag & 0xf).map_or(Self::Unknown, Self::Comment)
            }
            _ => Self::Unknown,
        }
    }

    fn unit(self) -> &'static str {
        match self {
            Self::Spaces => "space",
            Self::Tabs => "tab",
            Self::Newline => "line break",
            Self::Punct => "character",
            _ => "byte",
        }
    }

    fn length(self, n: usize) -> impl fmt::Display {
        let unit = self.unit();
        let plural = if n == 1 { "" } else { "s" };
        fmt::from_fn(move |f| write!(f, "{n} {unit}{plural}"))
    }

    fn consecutive(self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "consecutive {self}s are not allowed")
    }
}

impl LexError {
    /// Format this error with the string rule names from the lexer's
    /// configuration.
    pub fn display_with<'a>(&'a self, config: &'a Config) -> impl fmt::Display + 'a {
        fmt::from_fn(move |f| self.fmt_message(f, Some(config)))
    }

    fn fmt_message(&self, f: &mut fmt::Formatter<'_>, config: Option<&Config>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "lexer I/O error: {err}"),
            Self::Confinement(err) => write!(f, "lexer confinement error: {err}"),
            Self::InvalidUtf8 => f.write_str("invalid UTF-8 sequence in source input"),
            Self::TokenOversize { tag, max } => {
                let name = Name::token(*tag, config);
                match name {
                    Name::Spaces | Name::Tabs | Name::Newline => {
                        write!(f, "more than {max} consecutive {}s", name.unit())
                    }
                    _ => write!(f, "{name} exceeds the limit of {}", name.length(*max)),
                }
            }
            Self::ConsecutiveSameToken { tag } => Name::token(*tag, config).consecutive(f),
            Self::StringTooLong { ty, max } => {
                let name = Name::string(*ty, config);
                let plural = if *max == 1 { "" } else { "s" };
                write!(f, "{name} exceeds the limit of {max} character{plural}")
            }
            Self::UnterminatedString { ty } => {
                write!(f, "unterminated {}", Name::string(*ty, config))
            }
            Self::UnterminatedComment { kind } => {
                write!(f, "unterminated {kind}")
            }
            Self::NewlineInSingleLineString { ty } => {
                let name = Name::string(*ty, config);
                if matches!(name, Name::String) {
                    f.write_str("single-line ")?;
                }
                write!(f, "{name}s cannot contain line breaks")
            }
        }
    }
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { self.fmt_message(f, None) }
}

impl DecodeStreamError {
    /// Format this error with the string rule names from the decoder's
    /// configuration.
    pub fn display_with<'a>(&'a self, config: &'a Config) -> impl fmt::Display + 'a {
        fmt::from_fn(move |f| self.fmt_message(f, Some(config)))
    }

    fn fmt_message(&self, f: &mut fmt::Formatter<'_>, config: Option<&Config>) -> fmt::Result {
        match self {
            Self::Decode(DecodeError::EnumTagNotKnown("Token", _)) => {
                f.write_str("stream contains an unknown token")
            }
            Self::Decode(err) => write!(f, "strict decode error: {err}"),
            Self::Io(err) => write!(f, "decoder I/O error: {err}"),
            Self::InvalidMagic => {
                f.write_str("file does not start with the QLEX or PLEX signature")
            }
            Self::FormatMismatch { expected, found } => {
                write!(f, "file format mismatch: expected .{expected}, found .{found}")
            }
            Self::UnexpectedPlexToken { tag } => {
                write!(f, ".qlex stream contains a .plex token (0x{tag:02X})")
            }
            Self::UnconfiguredBracket { kind } => {
                write!(f, "bracket preset `{}` is disabled in this configuration", kind.open_str())
            }
            Self::UnbalancedBracket { depth } => {
                write!(f, "unbalanced or out-of-range bracket at depth {depth}")
            }
            Self::UnbalancedIndent => f.write_str("unbalanced or excessive indentation"),
            Self::HeaderNameMismatch { expected, found } => {
                write!(f, "header language mismatch: expected `{expected}`, found `{found}`")
            }
            Self::HeaderVersionMismatch { expected, found } => {
                write!(f, "header version mismatch: expected {expected}, found {found}")
            }
            Self::UnknownStringType { .. } => {
                f.write_str("stream uses a string rule missing from the configuration")
            }
            Self::UnconfiguredComment { kind } if kind.index() != 0 => {
                write!(f, "missing marker {} for {kind}s", kind.index() + 1)
            }
            Self::UnconfiguredComment { kind } => {
                write!(f, "{kind}s are disabled in this configuration")
            }
            Self::UnexpectedTabs => {
                f.write_str("stream contains tabs but the configuration requires spaces")
            }
            Self::NoNewlineConfigured => {
                f.write_str("stream contains a line break but no newline rule is enabled")
            }
            Self::TokenOversize { tag, len, max } => {
                let name = Name::token(*tag, config);
                write!(
                    f,
                    "decoded {name} exceeds the limit of {} (found {})",
                    name.length(*max),
                    name.length(*len)
                )
            }
            Self::TokenUndersize { tag, len, min } => {
                let name = Name::token(*tag, config);
                write!(
                    f,
                    "decoded {name} must contain at least {} (found {})",
                    name.length(*min),
                    name.length(*len)
                )
            }
            Self::ConsecutiveSameToken { tag } => Name::token(*tag, config).consecutive(f),
            Self::InvalidTokenPayload { tag, reason } => {
                write!(f, "invalid {} ({reason})", Name::token(*tag, config))
            }
        }
    }
}

impl fmt::Display for DecodeStreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { self.fmt_message(f, None) }
}
