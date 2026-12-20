//! Strictly-encoded nibble-packed token, comment, and whitespace types.

use core::num::NonZeroU8;

use amplify::confined::{U8MAX, U16MAX};
use amplify::io::IoError;
use amplify::num::{u2, u4};
use strict_encoding::{DecodeError, ReadRaw, StrictDecode, StrictEncode, WriteRaw};

use crate::{Limit, MAX_TOKEN_LEN};

/// Lexical token wire descriptor.
///
/// Every `(type, subtype)` pair is packed into a single 1-byte wire tag whose
/// high nibble (`bits 7..4`) identifies the [`Token`] variant (`1..=5`) and
/// whose low nibble (`bits 3..0`) identifies the [`Comment`] / [`Whitespace`]
/// subtype or the 0-based `u4` [`Token::String`] rule identifier (`0..=15`):
///
/// - [`Token::Ident`] -> `0x10` (followed in a `.qlex` stream by a
///   `u8`-length-prefixed UTF-8 payload of `1..=U8MAX` bytes).
/// - [`Token::Punct`] -> `[0x20, utf8...]` (`2..=5` bytes total: `0x20`
///   followed directly by the `1..=4` UTF-8 bytes of a single Unicode
///   punctuation or symbol scalar).
/// - [`Token::Comment`] -> `0x30..=0x3F` (followed in a `.qlex` stream by a
///   `u24` LE length-prefixed UTF-8 payload of `0..=MAX_TOKEN_LEN` bytes).
/// - [`Token::Whitespace`] -> `[0x41..=0x43, n]` (`2` bytes total, where `n` is
///   in `1..=255`).
/// - [`Token::String`] -> `0x50..=0x5F` (`0x50 | ty.to_u8()`, followed in a
///   `.qlex` stream by a `u8`/`u16`/`u24` LE length-prefixed UTF-8 payload
///   bounded by the rule's `Limit`).
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, Display, From)]
#[display(lowercase)]
pub enum Token {
    /// A Unicode identifier string up to [`U8MAX`]
    /// chars/bytes in length.
    Ident,
    /// A single Unicode punctuation or symbol character (`1..=4` UTF-8 bytes).
    Punct(char),
    /// A single-line, multi-line, or documentation comment.
    #[from]
    Comment(Comment),
    /// A run of horizontal or vertical whitespace (`1..=255`).
    #[from]
    Whitespace(Whitespace),
    /// A delimited string literal classified by its 4-bit configured rule
    /// identifier.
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
    /// High-nibble wire tag base for [`Token::Comment`] (`0x30`, combined as
    /// `0x30..=0x3F`).
    pub const TAG_COMMENT: u8 = 0x30;
    /// High-nibble wire tag base for [`Token::Whitespace`] (`0x40`, combined as
    /// `0x41..=0x43`).
    pub const TAG_WHITESPACE: u8 = 0x40;
    /// High-nibble wire tag base for [`Token::String`] (`0x50`, combined as
    /// `0x50..=0x5F`).
    pub const TAG_STRING: u8 = 0x50;

    /// Returns the 1-byte `(type, subtype)` wire tag (`0x10`, `0x20`,
    /// `0x30..=0x3F`, `0x41..=0x43`, `0x50..=0x5F`).
    #[inline]
    pub const fn tag_byte(&self) -> u8 {
        match self {
            Self::Ident => Self::TAG_IDENT,
            Self::Punct(_) => Self::TAG_PUNCT,
            Self::Comment(comment) => Self::TAG_COMMENT | comment.subtype_nibble(),
            Self::Whitespace(ws) => Self::TAG_WHITESPACE | ws.subtype_nibble(),
            Self::String { ty } => Self::TAG_STRING | ty.to_u8(),
        }
    }
}

/// The text of an identifier, comment or string literal, which follows its
/// [`Token`] in a stream.
///
/// Encoded as a strict-encoded string confined to `limit` bytes: the byte
/// length in one, two or three bytes, followed by the text.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(crate) struct Text<'a> {
    pub limit: Limit,
    pub bytes: &'a [u8],
}

impl Text<'_> {
    /// Reads the length which precedes a text confined to `limit` bytes.
    pub(crate) fn read_len(limit: Limit, reader: &mut impl ReadRaw) -> Result<usize, DecodeError> {
        match limit.len_prefix_bytes() {
            1 => reader.read_raw_len::<U8MAX>(),
            2 => reader.read_raw_len::<U16MAX>(),
            _ => reader.read_raw_len::<MAX_TOKEN_LEN>(),
        }
    }
}

impl StrictEncode for Text<'_> {
    fn strict_encode<W: WriteRaw>(&self, mut writer: W) -> Result<W, IoError> {
        let len = self.bytes.len();
        match self.limit.len_prefix_bytes() {
            1 => writer.write_raw_len::<U8MAX>(len)?,
            2 => writer.write_raw_len::<U16MAX>(len)?,
            _ => writer.write_raw_len::<MAX_TOKEN_LEN>(len)?,
        }
        writer.write_raw::<MAX_TOKEN_LEN>(self.bytes)?;
        Ok(writer)
    }
}

/// The kind of a comment and the zero-based position of the marker which
/// opened it in the configured list for that kind.
///
/// The wire subtype is `(n + 4 * index) % 16`, where `n` is 1 for
/// [`Self::SingleLine`], 2 for [`Self::MultiLine`], 3 for
/// [`Self::DocSingleLine`] and 4 for [`Self::DocMultiLine`]. The first marker
/// of each kind uses the subtypes 1 to 4 and the fourth documentation block
/// marker wraps to 0.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, Display)]
#[display(doc_comments)]
pub enum Comment {
    /// single-line comment
    SingleLine(u2),
    /// multi-line comment
    MultiLine(u2),
    /// single-line documentation comment
    DocSingleLine(u2),
    /// multi-line documentation comment
    DocMultiLine(u2),
}

impl Comment {
    /// The zero-based position of this marker in its configuration list.
    pub const fn index(self) -> usize {
        match self {
            Self::SingleLine(index) |
            Self::MultiLine(index) |
            Self::DocSingleLine(index) |
            Self::DocMultiLine(index) => index.to_u8() as usize,
        }
    }

    /// The wire subtype, including zero for the fourth doc block marker.
    pub const fn subtype_nibble(self) -> u8 {
        let first = match self {
            Self::SingleLine(_) => 1,
            Self::MultiLine(_) => 2,
            Self::DocSingleLine(_) => 3,
            Self::DocMultiLine(_) => 4,
        };
        (first + 4 * self.index() as u8) & 0xf
    }

    /// Decode a comment subtype in the range 0..=15.
    pub const fn from_subtype_nibble(nibble: u8) -> Option<Self> {
        if nibble > 15 {
            return None;
        }
        let slot = nibble.wrapping_sub(1) & 0xf;
        let index = u2::with(slot / 4);
        Some(match slot % 4 {
            0 => Self::SingleLine(index),
            1 => Self::MultiLine(index),
            2 => Self::DocSingleLine(index),
            _ => Self::DocMultiLine(index),
        })
    }
}

/// Whitespace run with a count of 1 to 255.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, Display)]
#[derive(StrictEncode, StrictDecode)]
#[display(lowercase)]
#[strict_encoding(tags = custom)]
pub enum Whitespace {
    /// Consecutive normalized line endings (`1..=255`, token wire tag `0x41`).
    #[strict_encoding(tag = 1)]
    Newline(NonZeroU8),
    /// Consecutive spaces (`1..=255`, token wire tag `0x42`).
    #[strict_encoding(tag = 2)]
    Spaces(NonZeroU8),
    /// Consecutive tabs (`1..=255`, token wire tag `0x43`).
    ///
    /// Never present if `whitespace.tab.join == true` in configuration.
    #[strict_encoding(tag = 3)]
    Tabs(NonZeroU8),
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

    /// Returns the repeat count (`1..=255`).
    #[inline]
    pub const fn count(self) -> u8 {
        match self {
            Self::Newline(n) | Self::Spaces(n) | Self::Tabs(n) => n.get(),
        }
    }
}

// Token packs the subtype into the tag's low nibble. Deriving this outer
// enum would add a separate byte for each nested subtype.
impl StrictEncode for Token {
    #[inline]
    fn strict_encode<W: WriteRaw>(&self, mut writer: W) -> Result<W, IoError> {
        let tag = self.tag_byte();
        match *self {
            Self::Punct(ch) => {
                let mut record = [tag, 0, 0, 0, 0];
                let len = ch.encode_utf8(&mut record[1..]).len();
                writer.write_raw::<5>(&record[..=len])?;
            }
            Self::Whitespace(ws) => writer.write_raw_array([tag, ws.count()])?,
            Self::Ident | Self::Comment(_) | Self::String { .. } => {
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
        let subtype = tag & 0xf;
        match tag {
            Self::TAG_IDENT => Ok(Self::Ident),
            Self::TAG_PUNCT => {
                let b0 = u8::strict_decode(reader)?;
                let mut utf8 = [b0, 0, 0, 0];
                // Let from_utf8 reject invalid lead bytes without reading
                // ahead.
                let width = crate::unicode::utf8_char_width(b0).unwrap_or(1);
                if width > 1 {
                    reader.read_raw_buf::<3>(&mut utf8[1..width])?;
                }
                let s = core::str::from_utf8(&utf8[..width])?;
                Ok(Self::Punct(s.chars().next().expect("one UTF-8 scalar")))
            }
            0x30..=0x3F => Comment::from_subtype_nibble(subtype)
                .map(Self::Comment)
                .ok_or(DecodeError::EnumTagNotKnown("Token", tag)),
            0x41 => Ok(Whitespace::Newline(NonZeroU8::strict_decode(reader)?).into()),
            0x42 => Ok(Whitespace::Spaces(NonZeroU8::strict_decode(reader)?).into()),
            0x43 => Ok(Whitespace::Tabs(NonZeroU8::strict_decode(reader)?).into()),
            0x50..=0x5F => Ok(Self::String {
                ty: u4::with(subtype),
            }),
            unknown => Err(DecodeError::EnumTagNotKnown("Token", unknown)),
        }
    }
}

#[cfg(test)]
mod tests {
    use core::num::NonZeroU8;

    use amplify::num::{u2, u4};
    use strict_encoding::{DecodeError, StrictDecode, StrictEncode, StrictReader, StrictWriter};

    use super::{Comment, Token, Whitespace};

    const fn count(n: u8) -> NonZeroU8 { NonZeroU8::new(n).unwrap() }

    fn strict_encoded<const N: usize>(value: &impl StrictEncode) -> ([u8; N], usize) {
        let writer = value.strict_encode(StrictWriter::buffer::<N>()).unwrap();
        let cursor = writer.unbox().release();
        let written = usize::try_from(cursor.position()).unwrap();
        (cursor.into_inner(), written)
    }

    fn assert_token_wire(token: Token, expected: &[u8]) {
        let (buf, written) = strict_encoded::<8>(&token);
        assert_eq!(&buf[..written], expected);
        assert_eq!(buf[0], token.tag_byte());

        let mut reader = StrictReader::in_memory::<8>(expected);
        assert_eq!(Token::strict_decode(&mut reader).unwrap(), token);
        assert!(reader.into_cursor().is_eof());
    }

    #[test]
    fn exact_wire_bytes_all_token_variants() {
        assert_token_wire(Token::Ident, &[0x10]);
        assert_token_wire(Token::Punct('+'), &[0x20, b'+']);
        assert_token_wire(Token::Punct('§'), &[0x20, 0xC2, 0xA7]);
        assert_token_wire(Token::Punct('⟦'), &[0x20, 0xE2, 0x9F, 0xA6]);
        assert_token_wire(Token::Punct('🦀'), &[0x20, 0xF0, 0x9F, 0xA6, 0x80]);

        assert_token_wire(Token::Comment(Comment::SingleLine(u2::ZERO)), &[0x31]);
        assert_token_wire(Token::Comment(Comment::MultiLine(u2::ZERO)), &[0x32]);
        assert_token_wire(Token::Comment(Comment::DocSingleLine(u2::ZERO)), &[0x33]);
        assert_token_wire(Token::Comment(Comment::DocMultiLine(u2::ZERO)), &[0x34]);

        for n in [1u8, 2, 7, 42, 127, 255] {
            assert_token_wire(Token::Whitespace(Whitespace::Newline(count(n))), &[0x41, n]);
            assert_token_wire(Token::Whitespace(Whitespace::Spaces(count(n))), &[0x42, n]);
            assert_token_wire(Token::Whitespace(Whitespace::Tabs(count(n))), &[0x43, n]);
        }

        for raw in 0u8..=15 {
            assert_token_wire(Token::String { ty: u4::with(raw) }, &[0x50 | raw]);
        }
    }

    #[test]
    fn tag_bytes_are_unique_across_all_subtypes() {
        let mut seen = [false; 256];
        let mut count = 0usize;

        let fixed = [
            Token::Ident,
            Token::Punct('+'),
            Token::Comment(Comment::SingleLine(u2::ZERO)),
            Token::Comment(Comment::MultiLine(u2::ZERO)),
            Token::Comment(Comment::DocSingleLine(u2::ZERO)),
            Token::Comment(Comment::DocMultiLine(u2::ZERO)),
            Token::Whitespace(Whitespace::Newline(NonZeroU8::MIN)),
            Token::Whitespace(Whitespace::Spaces(NonZeroU8::MIN)),
            Token::Whitespace(Whitespace::Tabs(NonZeroU8::MIN)),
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
                let sample: &[u8] = if byte == 0x20 {
                    &[0x20, b'+']
                } else if (0x41..=0x43).contains(&byte) {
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
    fn punct_malformed_and_truncated_utf8_rejected() {
        for truncated in
            [&[0x20u8][..], &[0x20, 0xC2], &[0x20, 0xE2, 0x9F], &[0x20, 0xF0, 0x9F, 0xA6]]
        {
            let mut reader = StrictReader::in_memory::<8>(truncated);
            assert!(matches!(Token::strict_decode(&mut reader), Err(DecodeError::Io(_))));
        }
        for bad_utf8 in [
            &[0x20u8, 0x80][..],
            &[0x20, 0xC0, 0xAF],
            &[0x20, 0xE0, 0x80, 0xAF],
            &[0x20, 0xED, 0xA0, 0x80],
            &[0x20, 0xF4, 0x90, 0x80, 0x80],
            &[0x20, 0xFF],
        ] {
            let mut reader = StrictReader::in_memory::<8>(bad_utf8);
            assert!(matches!(Token::strict_decode(&mut reader), Err(DecodeError::Utf8(_))));
        }
    }

    #[test]
    fn zero_whitespace_counts_and_truncated_whitespace_rejected() {
        for subtype in 1..=3 {
            let tag = Token::TAG_WHITESPACE | subtype;
            let mut reader = StrictReader::in_memory::<2>([tag, 0]);
            assert_eq!(Token::strict_decode(&mut reader), Err(DecodeError::ZeroNatural));
            let mut reader = StrictReader::in_memory::<2>([tag]);
            assert!(matches!(Token::strict_decode(&mut reader), Err(DecodeError::Io(_))));

            let mut reader = StrictReader::in_memory::<2>([subtype, 0]);
            assert_eq!(Whitespace::strict_decode(&mut reader), Err(DecodeError::ZeroNatural));
            let mut reader = StrictReader::in_memory::<2>([subtype]);
            assert!(matches!(Whitespace::strict_decode(&mut reader), Err(DecodeError::Io(_))));
        }
    }

    #[test]
    fn comment_subtypes_and_standalone_whitespace_roundtrip() {
        let kinds = [
            Comment::SingleLine,
            Comment::MultiLine,
            Comment::DocSingleLine,
            Comment::DocMultiLine,
        ];
        for nibble in 0..=15 {
            let comment = Comment::from_subtype_nibble(nibble).unwrap();
            let slot = usize::from(nibble.wrapping_sub(1) & 0xf);
            assert_eq!(comment.index(), slot / 4);
            assert_eq!(comment, kinds[slot % 4](u2::with(slot as u8 / 4)));
            assert_eq!(comment.subtype_nibble(), nibble);
        }
        for bad in [16u8, 17, 0x31, 0xFF] {
            assert_eq!(Comment::from_subtype_nibble(bad), None);
        }

        for (idx, ws) in [
            (1u8, Whitespace::Newline(count(4))),
            (2, Whitespace::Spaces(count(16))),
            (3, Whitespace::Tabs(count(255))),
        ] {
            assert_eq!(ws.subtype_nibble(), idx);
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
                Err(DecodeError::UnionTagNotKnown("Whitespace", bad))
            );
        }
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

        let third = u2::with(2);
        assert_eq!(fmt_to(&mut b, Comment::SingleLine(u2::ZERO)), "single-line comment");
        assert_eq!(fmt_to(&mut b, Comment::MultiLine(third)), "multi-line comment");
        assert_eq!(
            fmt_to(&mut b, Comment::DocSingleLine(u2::ZERO)),
            "single-line documentation comment"
        );
        assert_eq!(
            fmt_to(&mut b, Comment::DocMultiLine(third)),
            "multi-line documentation comment"
        );

        assert_eq!(fmt_to(&mut b, Whitespace::Newline(count(3))), "newline(3)");
        assert_eq!(fmt_to(&mut b, Whitespace::Spaces(count(4))), "spaces(4)");
        assert_eq!(fmt_to(&mut b, Whitespace::Tabs(count(2))), "tabs(2)");

        let doc = Comment::DocSingleLine(u2::ZERO);
        assert_eq!(Token::from(doc), Token::Comment(doc));
        assert_eq!(
            Token::from(Whitespace::Spaces(count(8))),
            Token::Whitespace(Whitespace::Spaces(count(8)))
        );

        assert_eq!(fmt_to(&mut b, Token::Ident), "ident");
        assert_eq!(fmt_to(&mut b, Token::Punct('+')), "punct(+)");
        assert_eq!(fmt_to(&mut b, Token::from(doc)), "comment(single-line documentation comment)");
        assert_eq!(
            fmt_to(&mut b, Token::from(Whitespace::Spaces(count(8)))),
            "whitespace(spaces(8))"
        );
        assert_eq!(fmt_to(&mut b, Token::String { ty: u4::with(12) }), "string(12)");
    }
}
