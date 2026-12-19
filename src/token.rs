//! Strictly-encoded nibble-packed token, comment, and whitespace types.

use core::num::NonZeroU8;

use amplify::io::{ConfinedIoError, IoError};
use amplify::num::u4;
use strict_encoding::{DecodeError, ReadRaw, StrictDecode, StrictEncode, WriteRaw};

/// Lexical token wire descriptor.
///
/// Every `(type, subtype)` pair is packed into a single 1-byte wire tag whose high nibble
/// (`bits 7..4`) identifies the [`Token`] variant (`1..=5`) and whose low nibble
/// (`bits 3..0`) identifies the [`Comment`] / [`Whitespace`] subtype or the 0-based `u4`
/// [`Token::String`] rule identifier (`0..=15`):
///
/// - [`Token::Ident`] -> `0x10` (followed in a `.qlex` stream by a `u8`-length-prefixed UTF-8
///   payload of `1..=U8MAX` bytes).
/// - [`Token::Punct`] -> `0x20` (followed in a `.qlex` stream by a `u8`-length-prefixed UTF-8
///   payload of `1..=32` Unicode chars, `<= 128` bytes).
/// - [`Token::Comment`] -> `0x30..=0x3F` (followed in a `.qlex` stream by a `u24` LE
///   length-prefixed UTF-8 payload of `0..=MAX_TOKEN_LEN` bytes).
/// - [`Token::Whitespace`] -> `[0x41..=0x43, n]` (`2` bytes total, where `n` is in `1..=255`).
/// - [`Token::String`] -> `0x50..=0x5F` (`0x50 | ty.to_u8()`, followed in a `.qlex` stream by a
///   `u8`/`u16`/`u24` LE length-prefixed UTF-8 payload bounded by the rule's `Limit`).
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, Display, From)]
pub enum Token {
    /// A Unicode identifier string up to [`amplify::confined::U8MAX`] chars/bytes in length.
    #[display("ident")]
    Ident,
    /// A Unicode punctuation/symbol string up to 32 chars in length.
    #[display("punct")]
    Punct,
    /// A single-line, multi-line, or documentation comment.
    #[display("comment({0})")]
    #[from]
    Comment(Comment),
    /// A run of horizontal or vertical whitespace (`1..=255`).
    #[display("whitespace({0})")]
    #[from]
    Whitespace(Whitespace),
    /// A delimited string literal classified by its 4-bit configured rule identifier.
    #[display("string({ty})")]
    String {
        /// The 4-bit type identifier (`0..=15`) of the string rule.
        ty: u4,
    },
}

impl Token {
    /// High-nibble wire tag for [`Token::Ident`] (`0x10`).
    pub const TAG_IDENT: u8 = 0x10;
    /// High-nibble wire tag for [`Token::Punct`] (`0x20`).
    pub const TAG_PUNCT: u8 = 0x20;
    /// High-nibble wire tag base for [`Token::Comment`] (`0x30`, combined as `0x30..=0x3F`).
    pub const TAG_COMMENT: u8 = 0x30;
    /// High-nibble wire tag base for [`Token::Whitespace`] (`0x40`, combined as `0x41..=0x43`).
    pub const TAG_WHITESPACE: u8 = 0x40;
    /// High-nibble wire tag base for [`Token::String`] (`0x50`, combined as `0x50..=0x5F`).
    pub const TAG_STRING: u8 = 0x50;

    /// Maximum Unicode scalar value count of a [`Token::Punct`] run (`32`).
    pub const MAX_PUNCT_CHARS: usize = 32;
    /// Maximum UTF-8 byte length of a [`Token::Punct`] run (`32 * 4 = 128`).
    pub const MAX_PUNCT_BYTES: usize = 128;

    /// Returns the 1-byte `(type, subtype)` wire tag (`0x10`, `0x20`, `0x30..=0x3F`,
    /// `0x41..=0x43`, `0x50..=0x5F`).
    #[inline]
    pub const fn tag_byte(&self) -> u8 {
        match self {
            Self::Ident => Self::TAG_IDENT,
            Self::Punct => Self::TAG_PUNCT,
            Self::Comment(comment) => Self::TAG_COMMENT | comment.subtype_nibble(),
            Self::Whitespace(ws) => Self::TAG_WHITESPACE | ws.subtype_nibble(),
            Self::String { ty } => Self::TAG_STRING | ty.to_u8(),
        }
    }
}

/// Logical comment classification, independent of the configured marker.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, Display)]
#[repr(u8)]
pub enum CommentKind {
    /// Single-line regular comment.
    #[display("single-line")]
    SingleLine = 1,
    /// Multi-line regular comment.
    #[display("multi-line")]
    MultiLine = 2,
    /// Single-line documentation comment.
    #[display("doc-single-line")]
    DocSingleLine = 3,
    /// Multi-line documentation comment.
    #[display("doc-multi-line")]
    DocMultiLine = 4,
}

/// Comment subtype with an ordered marker index in 0..=3.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, Display)]
#[display("{kind}")]
pub struct Comment {
    kind: CommentKind,
    index: u8,
}

#[allow(non_upper_case_globals)]
impl Comment {
    /// First regular line marker.
    pub const SingleLine: Self = Self { kind: CommentKind::SingleLine, index: 0 };
    /// First regular block marker.
    pub const MultiLine: Self = Self { kind: CommentKind::MultiLine, index: 0 };
    /// First documentation line marker.
    pub const DocSingleLine: Self = Self { kind: CommentKind::DocSingleLine, index: 0 };
    /// First documentation block marker.
    pub const DocMultiLine: Self = Self { kind: CommentKind::DocMultiLine, index: 0 };

    /// Select an alternative by its zero-based configuration index.
    pub const fn new(kind: CommentKind, index: usize) -> Option<Self> {
        if index >= crate::MAX_COMMENT_RULES {
            return None;
        }
        Some(Self { kind, index: index as u8 })
    }

    /// The logical comment classification.
    pub const fn kind(self) -> CommentKind { self.kind }

    /// The zero-based position of this marker in its configuration list.
    pub const fn index(self) -> usize { self.index as usize }

    /// Keep the original subtypes 1 through 4 for the first marker of each kind.
    pub const fn subtype_nibble(self) -> u8 { (self.kind as u8 + 4 * self.index) & 0xf }

    /// Decode a comment subtype, including zero for the fourth doc block marker.
    pub const fn from_subtype_nibble(nibble: u8) -> Option<Self> {
        if nibble > 15 {
            return None;
        }
        let slot = nibble.wrapping_sub(1) & 0xf;
        let kind = match slot % 4 {
            0 => CommentKind::SingleLine,
            1 => CommentKind::MultiLine,
            2 => CommentKind::DocSingleLine,
            _ => CommentKind::DocMultiLine,
        };
        Some(Self { kind, index: slot / 4 })
    }
}

/// Whitespace run subtype; repeat count is restricted to `1..=255` (`1..=U8MAX`).
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, Display)]
pub enum Whitespace {
    /// Consecutive normalized line endings (`1..=255`, token wire tag `0x41`).
    #[display("newline({0})")]
    Newline(u8),
    /// Consecutive spaces (`1..=255`, token wire tag `0x42`).
    #[display("spaces({0})")]
    Spaces(u8),
    /// Consecutive tabs (`1..=255`, token wire tag `0x43`).
    ///
    /// Never present if `whitespace.tab.join == true` in configuration.
    #[display("tabs({0})")]
    Tabs(u8),
}

impl Whitespace {
    /// Returns the 1-based 4-bit subtype nibble (`1..=3`).
    #[inline]
    pub const fn subtype_nibble(self) -> u8 {
        match self {
            Self::Newline(_) => 1,
            Self::Spaces(_) => 2,
            Self::Tabs(_) => 3,
        }
    }

    /// Returns the repeat count (`1..=255` for valid tokens).
    #[inline]
    pub const fn count(self) -> u8 {
        match self {
            Self::Newline(n) | Self::Spaces(n) | Self::Tabs(n) => n,
        }
    }
}

impl StrictEncode for Comment {
    #[inline]
    fn strict_encode<W: WriteRaw>(&self, mut writer: W) -> Result<W, IoError> {
        writer.write_raw_array([self.subtype_nibble()])?;
        Ok(writer)
    }
}

impl StrictDecode for Comment {
    #[inline]
    fn strict_decode(reader: &mut impl ReadRaw) -> Result<Self, DecodeError> {
        let tag = u8::strict_decode(reader)?;
        Self::from_subtype_nibble(tag).ok_or(DecodeError::EnumTagNotKnown("Comment", tag))
    }
}

impl StrictEncode for Whitespace {
    #[inline]
    fn strict_encode<W: WriteRaw>(&self, mut writer: W) -> Result<W, IoError> {
        let count = self.count();
        if count == 0 {
            return Err(ConfinedIoError::Undersize { count: 0, min: 1 }.into());
        }
        writer.write_raw_array([self.subtype_nibble(), count])?;
        Ok(writer)
    }
}

impl StrictDecode for Whitespace {
    #[inline]
    fn strict_decode(reader: &mut impl ReadRaw) -> Result<Self, DecodeError> {
        let tag = u8::strict_decode(reader)?;
        match tag {
            1..=3 => {
                let count = NonZeroU8::strict_decode(reader)?.get();
                Ok(match tag {
                    1 => Self::Newline(count),
                    2 => Self::Spaces(count),
                    3 => Self::Tabs(count),
                    _ => unreachable!(),
                })
            }
            unknown => Err(DecodeError::EnumTagNotKnown("Whitespace", unknown)),
        }
    }
}

impl StrictEncode for Token {
    #[inline]
    fn strict_encode<W: WriteRaw>(&self, mut writer: W) -> Result<W, IoError> {
        let tag = self.tag_byte();
        match self {
            Self::Whitespace(ws) => {
                let count = ws.count();
                if count == 0 {
                    return Err(ConfinedIoError::Undersize { count: 0, min: 1 }.into());
                }
                writer.write_raw_array([tag, count])?;
            }
            Self::Ident | Self::Punct | Self::Comment(_) | Self::String { .. } => {
                writer.write_raw_array([tag])?;
            }
        }
        Ok(writer)
    }
}

impl StrictDecode for Token {
    #[inline]
    fn strict_decode(reader: &mut impl ReadRaw) -> Result<Self, DecodeError> {
        let tag = u8::strict_decode(reader)?;
        match tag {
            0x10 => Ok(Self::Ident),
            0x20 => Ok(Self::Punct),
            0x30..=0x3f => Ok(Self::Comment(Comment::from_subtype_nibble(tag & 0xf).unwrap())),
            0x41..=0x43 => {
                let count = NonZeroU8::strict_decode(reader)?.get();
                let ws = match tag {
                    0x41 => Whitespace::Newline(count),
                    0x42 => Whitespace::Spaces(count),
                    0x43 => Whitespace::Tabs(count),
                    _ => unreachable!(),
                };
                Ok(Self::Whitespace(ws))
            }
            0x50..=0x5F => Ok(Self::String {
                ty: u4::with(tag & 0x0F),
            }),
            unknown => Err(DecodeError::EnumTagNotKnown("Token", unknown)),
        }
    }
}

#[cfg(test)]
mod tests {
    use amplify::num::u4;
    use strict_encoding::{DecodeError, StrictDecode, StrictEncode, StrictReader, StrictWriter};

    use super::{Comment, Token, Whitespace};

    fn strict_encoded<const N: usize>(value: &impl StrictEncode) -> ([u8; N], usize) {
        let writer = value.strict_encode(StrictWriter::buffer::<N>()).unwrap();
        let cursor = writer.unbox().release();
        let written = usize::try_from(cursor.position()).unwrap();
        (cursor.into_inner(), written)
    }

    fn assert_token_wire(token: Token, expected: &[u8]) {
        let (buf, written) = strict_encoded::<4>(&token);
        assert_eq!(&buf[..written], expected);
        assert_eq!(buf[0], token.tag_byte());

        let mut reader = StrictReader::in_memory::<4>(expected);
        assert_eq!(Token::strict_decode(&mut reader).unwrap(), token);
        assert!(reader.into_cursor().is_eof());
    }

    #[test]
    fn exact_wire_bytes_all_token_variants() {
        assert_token_wire(Token::Ident, &[0x10]);
        assert_token_wire(Token::Punct, &[0x20]);

        assert_token_wire(Token::Comment(Comment::SingleLine), &[0x31]);
        assert_token_wire(Token::Comment(Comment::MultiLine), &[0x32]);
        assert_token_wire(Token::Comment(Comment::DocSingleLine), &[0x33]);
        assert_token_wire(Token::Comment(Comment::DocMultiLine), &[0x34]);

        for n in [1u8, 2, 7, 42, 127, 255] {
            assert_token_wire(Token::Whitespace(Whitespace::Newline(n)), &[0x41, n]);
            assert_token_wire(Token::Whitespace(Whitespace::Spaces(n)), &[0x42, n]);
            assert_token_wire(Token::Whitespace(Whitespace::Tabs(n)), &[0x43, n]);
        }

        for raw in 0u8..=15 {
            assert_token_wire(
                Token::String { ty: u4::with(raw) },
                &[0x50 | raw],
            );
        }
    }

    #[test]
    fn tag_bytes_are_unique_across_all_subtypes() {
        let mut seen = [false; 256];
        let mut count = 0usize;

        let fixed = [
            Token::Ident,
            Token::Punct,
            Token::Comment(Comment::SingleLine),
            Token::Comment(Comment::MultiLine),
            Token::Comment(Comment::DocSingleLine),
            Token::Comment(Comment::DocMultiLine),
            Token::Whitespace(Whitespace::Newline(1)),
            Token::Whitespace(Whitespace::Spaces(1)),
            Token::Whitespace(Whitespace::Tabs(1)),
        ];
        for tok in fixed {
            let tag = tok.tag_byte() as usize;
            assert!(!seen[tag], "duplicate tag 0x{tag:02X}");
            seen[tag] = true;
            count += 1;
        }
        for raw in 0u8..=15 {
            let tag = Token::String { ty: u4::with(raw) }.tag_byte() as usize;
            assert!(!seen[tag], "duplicate string tag 0x{tag:02X}");
            seen[tag] = true;
            count += 1;
        }
        for nibble in (5..=15).chain([0]) {
            let comment = Comment::from_subtype_nibble(nibble).unwrap();
            let tag = 0x30 | nibble;
            assert!(!seen[tag as usize]);
            assert_token_wire(Token::Comment(comment), &[tag]);
            seen[tag as usize] = true;
            count += 1;
        }
        assert_eq!(count, 37);
    }

    #[test]
    fn exhaustive_unknown_nibble_tags_rejected() {
        for byte in 0u8..=255 {
            let is_valid = matches!(
                byte,
                0x10 | 0x20 | 0x30..=0x3F | 0x41..=0x43 | 0x50..=0x5F
            );
            if is_valid {
                let sample: &[u8] = if (0x41..=0x43).contains(&byte) {
                    &[byte, 1]
                } else {
                    core::slice::from_ref(&byte)
                };
                let mut reader = StrictReader::in_memory::<4>(sample);
                assert!(Token::strict_decode(&mut reader).is_ok());
                assert!(reader.into_cursor().is_eof());
            } else {
                let mut reader = StrictReader::in_memory::<4>([byte, 1]);
                assert_eq!(
                    Token::strict_decode(&mut reader),
                    Err(DecodeError::EnumTagNotKnown("Token", byte))
                );
            }
        }
    }

    #[test]
    fn zero_whitespace_counts_and_truncated_whitespace_rejected() {
        for (tag, zero_ws) in [
            (0x41u8, Whitespace::Newline(0)),
            (0x42u8, Whitespace::Spaces(0)),
            (0x43u8, Whitespace::Tabs(0)),
        ] {
            // Decode rejects 0 count with ZeroNatural.
            let mut reader = StrictReader::in_memory::<2>([tag, 0x00]);
            assert_eq!(Token::strict_decode(&mut reader), Err(DecodeError::ZeroNatural));

            // Decode rejects missing count byte with UnexpectedEof Io error.
            let mut reader = StrictReader::in_memory::<2>([tag]);
            assert!(matches!(
                Token::strict_decode(&mut reader),
                Err(DecodeError::Io(_))
            ));

            // Encode rejects 0 count so invalid wire bytes can never be emitted.
            assert!(Token::Whitespace(zero_ws)
                .strict_encode(StrictWriter::buffer::<4>())
                .is_err());
            assert!(zero_ws.strict_encode(StrictWriter::buffer::<4>()).is_err());
        }
    }

    #[test]
    fn standalone_comment_and_whitespace_strict_roundtrip() {
        for (idx, c) in [
            (1u8, Comment::SingleLine),
            (2, Comment::MultiLine),
            (3, Comment::DocSingleLine),
            (4, Comment::DocMultiLine),
        ] {
            let (buf, n) = strict_encoded::<2>(&c);
            assert_eq!(&buf[..n], &[idx]);
            let mut reader = StrictReader::in_memory::<2>(&buf[..n]);
            assert_eq!(Comment::strict_decode(&mut reader).unwrap(), c);
            assert!(reader.into_cursor().is_eof());
        }
        for bad in [16u8, 17, 0x31, 0xFF] {
            let mut reader = StrictReader::in_memory::<2>([bad]);
            assert_eq!(
                Comment::strict_decode(&mut reader),
                Err(DecodeError::EnumTagNotKnown("Comment", bad))
            );
        }

        for (idx, ws) in [
            (1u8, Whitespace::Newline(4)),
            (2, Whitespace::Spaces(16)),
            (3, Whitespace::Tabs(255)),
        ] {
            let (buf, n) = strict_encoded::<2>(&ws);
            assert_eq!(&buf[..n], &[idx, ws.count()]);
            let mut reader = StrictReader::in_memory::<2>(&buf[..n]);
            assert_eq!(Whitespace::strict_decode(&mut reader).unwrap(), ws);
            assert!(reader.into_cursor().is_eof());
        }
        for bad in [0u8, 4, 0x41, 0xFF] {
            let mut reader = StrictReader::in_memory::<2>([bad, 1]);
            assert_eq!(
                Whitespace::strict_decode(&mut reader),
                Err(DecodeError::EnumTagNotKnown("Whitespace", bad))
            );
        }
        let mut reader = StrictReader::in_memory::<2>([2, 0]);
        assert_eq!(Whitespace::strict_decode(&mut reader), Err(DecodeError::ZeroNatural));
    }

    #[test]
    fn token_comment_and_whitespace_display_and_from_derives() {
        use core::fmt::{self, Write};

        struct Buf([u8; 64], usize);
        impl Write for Buf {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                self.0[self.1..self.1 + s.len()].copy_from_slice(s.as_bytes());
                self.1 += s.len();
                Ok(())
            }
        }
        fn fmt_to(out: &mut Buf, val: impl fmt::Display) -> &str {
            out.1 = 0;
            write!(out, "{val}").unwrap();
            core::str::from_utf8(&out.0[..out.1]).unwrap()
        }

        let mut b = Buf([0u8; 64], 0);

        assert_eq!(fmt_to(&mut b, Comment::SingleLine), "single-line");
        assert_eq!(fmt_to(&mut b, Comment::MultiLine), "multi-line");
        assert_eq!(fmt_to(&mut b, Comment::DocSingleLine), "doc-single-line");
        assert_eq!(fmt_to(&mut b, Comment::DocMultiLine), "doc-multi-line");

        assert_eq!(fmt_to(&mut b, Whitespace::Newline(3)), "newline(3)");
        assert_eq!(fmt_to(&mut b, Whitespace::Spaces(4)), "spaces(4)");
        assert_eq!(fmt_to(&mut b, Whitespace::Tabs(2)), "tabs(2)");

        assert_eq!(Token::from(Comment::DocSingleLine), Token::Comment(Comment::DocSingleLine));
        assert_eq!(Token::from(Whitespace::Spaces(8)), Token::Whitespace(Whitespace::Spaces(8)));

        assert_eq!(fmt_to(&mut b, Token::Ident), "ident");
        assert_eq!(fmt_to(&mut b, Token::Punct), "punct");
        assert_eq!(
            fmt_to(&mut b, Token::from(Comment::DocSingleLine)),
            "comment(doc-single-line)"
        );
        assert_eq!(
            fmt_to(&mut b, Token::from(Whitespace::Spaces(8))),
            "whitespace(spaces(8))"
        );
        assert_eq!(
            fmt_to(&mut b, Token::String { ty: u4::with(12) }),
            "string(12)"
        );
    }
}
