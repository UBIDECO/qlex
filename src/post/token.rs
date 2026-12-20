//! Wire descriptors for the five records specific to `.plex` streams.

use crate::BracketKind;

/// A post-processing record. All other records retain their [lexical](crate::Token) encoding.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug)]
#[derive(StrictEncode, StrictDecode)]
#[strict_encoding(tags = custom)]
pub enum PlexToken {
    /// End of a logical line, independent of the physical line ending.
    #[strict_encoding(tag = 0x61)]
    LogicalNewline,
    /// Start a more deeply indented block.
    #[strict_encoding(tag = 0x62)]
    Indent,
    /// End one indented block.
    #[strict_encoding(tag = 0x63)]
    Dedent,
    /// Opening delimiter at the given zero-based nesting depth.
    #[strict_encoding(tag = 0x70)]
    OpenBracket { kind: BracketKind, depth: u16 },
    /// Matching closing delimiter at its opener's depth.
    #[strict_encoding(tag = 0x71)]
    CloseBracket { kind: BracketKind, depth: u16 },
}

impl PlexToken {
    /// Logical line boundary.
    pub const TAG_LOGICAL_NEWLINE: u8 = 0x61;
    /// Increase indentation.
    pub const TAG_INDENT: u8 = 0x62;
    /// Decrease indentation.
    pub const TAG_DEDENT: u8 = 0x63;
    /// Begin a bracket pair.
    pub const TAG_OPEN_BRACKET: u8 = 0x70;
    /// End a bracket pair.
    pub const TAG_CLOSE_BRACKET: u8 = 0x71;

    /// The first wire byte of this record.
    pub const fn tag_byte(self) -> u8 {
        match self {
            Self::LogicalNewline => Self::TAG_LOGICAL_NEWLINE,
            Self::Indent => Self::TAG_INDENT,
            Self::Dedent => Self::TAG_DEDENT,
            Self::OpenBracket { .. } => Self::TAG_OPEN_BRACKET,
            Self::CloseBracket { .. } => Self::TAG_CLOSE_BRACKET,
        }
    }

    /// Whether the byte introduces a post-processing record.
    pub const fn is_tag(tag: u8) -> bool {
        matches!(
            tag,
            Self::TAG_LOGICAL_NEWLINE |
                Self::TAG_INDENT |
                Self::TAG_DEDENT |
                Self::TAG_OPEN_BRACKET |
                Self::TAG_CLOSE_BRACKET
        )
    }
}
