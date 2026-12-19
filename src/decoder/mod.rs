//! Streaming reconstruction of UTF-8 source from a `.qlex` stream.
//!
//! [`Decoder::new`] validates the configuration and indexes string rules by ID.
//! [`Decoder::decode`] checks each stream header before writing any source.

// `no_alloc` support precludes boxing inline `LangName` (`HeaplessString<255>`) fields inside
// `DecodeStreamError` (see `#[allow(clippy::large_enum_variant)]` in `src/error.rs`).
#![allow(clippy::result_large_err)]

mod stream;
mod validate;
#[cfg(test)]
mod tests;

use amplify::confined::{U8MAX, U16MAX};
#[cfg(feature = "std")]
use amplify::io::StdIo;
use amplify::io::traits::{Read, Write};
use amplify::io::{LargeReader, LargeWriter};
use amplify::num::u4;
use strict_encoding::{ReadRaw, StrictDecode, StrictReader};

use self::stream::{flush_retry_interrupted, probe_exhausted_eof, probe_next_tag_byte, read_token};
use self::validate::{contains_top_sentinel, has_enabled_newline, validate_string_payload};
use crate::MAX_TOKEN_LEN;
use crate::config::{Config, MAX_STRING_RULES};
use crate::error::{ConfigError, DecodeStreamError};
use crate::header::QlexHeader;
use crate::sentinel::compile_string_index;
use crate::token::{Comment, Token, Whitespace};
use crate::unicode::{is_ident_char, is_punct_char};

const SPACES_255: [u8; U8MAX] = [b' '; U8MAX];
const TABS_255: [u8; U8MAX] = [b'\t'; U8MAX];
const LF_255: [u8; U8MAX] = [b'\n'; U8MAX];
const CR_255: [u8; U8MAX] = [b'\r'; U8MAX];

/// Deterministic, confined, single-pass streaming `.qlex` decoder owning its
/// [`Config`] by value.
///
/// `Decoder` reads `.qlex` binary streams up to `U32MAX` bytes via
/// [`StrictReader<LargeReader<R>>`], validates [`QlexHeader`] against its owned
/// [`Config`], enforces the no-consecutive-same-tag invariant and per-token
/// byte/character bounds using the caller-supplied reusable `&mut [u8; 1 <<
/// 20]` buffer, and writes reconstructed UTF-8 source text bounded by `U32MAX`
/// bytes via [`LargeWriter<W>`].
#[derive(Clone, PartialEq, Eq, Debug, Getters)]
pub struct Decoder {
    /// Validated language configuration owned by this decoder.
    config: Config,
    /// Precompiled `u4` string rule ID -> `Config::strings` sorted-slice index
    /// lookup table.
    #[getter(skip)]
    strings_by_id: [Option<u4>; MAX_STRING_RULES],
}

impl Decoder {
    /// Validates `config`, builds its `u4` string rule index, and constructs a
    /// [`Decoder`] owning `config` by value.
    #[inline]
    pub fn new(config: Config) -> Result<Self, ConfigError> {
        let strings_by_id = compile_string_index(&config)?;
        Ok(Self {
            config,
            strings_by_id,
        })
    }

    /// Consumes this [`Decoder`] and returns the owned [`Config`].
    #[inline]
    pub fn into_config(self) -> Config { self.config }

    /// Streams a strict-encoded `.qlex` binary input from `input`, validates
    /// its [`QlexHeader`] and token invariants against [`Self::config`], and
    /// writes reconstructed UTF-8 source text to `output` using the
    /// caller-provided reusable 1 MiB `buf`.
    ///
    /// Flushes `output` on completion and returns the total number of source
    /// bytes written.
    pub fn decode<R: Read, W: Write>(
        &self,
        input: R,
        output: W,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<u64, DecodeStreamError> {
        let mut reader: StrictReader<LargeReader<R>> = StrictReader::with(LargeReader::new(input));
        let mut writer: LargeWriter<W> = LargeWriter::new(output);

        // 1. Strict-decode and verify `.qlex` header (`LangName` + `Version`)
        //    at offset 0.
        let header = QlexHeader::strict_decode(&mut reader)?;
        if header.name != self.config.name {
            return Err(DecodeStreamError::HeaderNameMismatch {
                expected: self.config.name.clone(),
                found: header.name,
            });
        }
        if header.version != self.config.version {
            return Err(DecodeStreamError::HeaderVersionMismatch {
                expected: self.config.version,
                found: header.version,
            });
        }

        let mut prev_tag: Option<u8> = None;

        // 2. Decode tokens until clean EOF at a token boundary (including exact
        //    `U32MAX` streams).
        loop {
            let mut large = reader.unbox();
            if large.is_exhausted() {
                let mut inner = large.release();
                probe_exhausted_eof(&mut inner)?;
                break;
            }

            let Some(first_byte) = probe_next_tag_byte(&mut large)? else {
                break;
            };

            reader = StrictReader::with(large);
            let token = read_token(first_byte, &mut reader)?;

            let tag = token.tag_byte();
            if prev_tag == Some(tag) {
                return Err(DecodeStreamError::ConsecutiveSameToken { tag });
            }
            prev_tag = Some(tag);

            match token {
                Token::Whitespace(ws) => self.decode_whitespace(ws, &mut writer)?,
                Token::Ident => self.decode_ident(tag, &mut reader, &mut writer, buf)?,
                Token::Punct => self.decode_punct(tag, &mut reader, &mut writer, buf)?,
                Token::Comment(kind) => {
                    self.decode_comment(kind, tag, &mut reader, &mut writer, buf)?;
                }
                Token::String { ty } => {
                    self.decode_string(ty, tag, &mut reader, &mut writer, buf)?;
                }
            }
        }

        flush_retry_interrupted(&mut writer)?;
        Ok(u64::from(writer.count_u32()))
    }

    /// Convenience adapter around [`Self::decode`] accepting arbitrary
    /// [`std::io::Read`] and [`std::io::Write`] streams via [`StdIo`].
    #[cfg(feature = "std")]
    #[inline]
    pub fn decode_std<R: std::io::Read, W: std::io::Write>(
        &self,
        input: R,
        output: W,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<u64, DecodeStreamError> {
        self.decode(StdIo::new(input), StdIo::new(output), buf)
    }

    fn decode_whitespace<W: Write>(
        &self,
        ws: Whitespace,
        writer: &mut LargeWriter<W>,
    ) -> Result<(), DecodeStreamError> {
        match ws {
            Whitespace::Spaces(count) => {
                writer.write_all(&SPACES_255[..count as usize])?;
            }
            Whitespace::Tabs(count) => {
                if self.config.whitespace.tab.join {
                    return Err(DecodeStreamError::UnexpectedTabs);
                }
                writer.write_all(&TABS_255[..count as usize])?;
            }
            Whitespace::Newline(count) => {
                let Some(nl) = self.config.whitespace.canonical_newline() else {
                    return Err(DecodeStreamError::NoNewlineConfigured);
                };
                let n = count as usize;
                match nl {
                    "\n" => writer.write_all(&LF_255[..n])?,
                    "\r" => writer.write_all(&CR_255[..n])?,
                    two => {
                        let pair = two.as_bytes();
                        let mut pair_buf = [0u8; U8MAX * 2];
                        let mut pos = 0usize;
                        while pos < n * 2 {
                            pair_buf[pos] = pair[0];
                            pair_buf[pos + 1] = pair[1];
                            pos += 2;
                        }
                        writer.write_all(&pair_buf[..n * 2])?;
                    }
                }
            }
        }
        Ok(())
    }

    fn decode_ident<R: ReadRaw, W: Write>(
        &self,
        tag: u8,
        reader: &mut R,
        writer: &mut LargeWriter<W>,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<(), DecodeStreamError> {
        let len = reader.read_raw_len::<U8MAX>()?;
        if len == 0 {
            return Err(DecodeStreamError::TokenUndersize {
                tag,
                len: 0,
                min: 1,
            });
        }
        reader.read_raw_buf::<U8MAX>(&mut buf[..len])?;
        let text = core::str::from_utf8(&buf[..len])?;

        for ch in text.chars() {
            if !is_ident_char(ch) || ch == ' ' || ch == '\t' {
                return Err(DecodeStreamError::InvalidTokenPayload {
                    tag,
                    reason: "identifier contains punctuation or horizontal whitespace",
                });
            }
        }
        if contains_top_sentinel(text, &self.config) {
            return Err(DecodeStreamError::InvalidTokenPayload {
                tag,
                reason: "identifier contains configured lexical sentinel",
            });
        }

        writer.write_all(text.as_bytes())?;
        Ok(())
    }

    fn decode_punct<R: ReadRaw, W: Write>(
        &self,
        tag: u8,
        reader: &mut R,
        writer: &mut LargeWriter<W>,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<(), DecodeStreamError> {
        let len = reader.read_raw_len::<U8MAX>()?;
        if len == 0 {
            return Err(DecodeStreamError::TokenUndersize {
                tag,
                len: 0,
                min: 1,
            });
        }
        reader.read_raw_buf::<U8MAX>(&mut buf[..len])?;
        let text = core::str::from_utf8(&buf[..len])?;

        let mut char_count = 0usize;
        for ch in text.chars() {
            if !is_punct_char(ch) {
                return Err(DecodeStreamError::InvalidTokenPayload {
                    tag,
                    reason: "punctuation token contains non-punctuation character",
                });
            }
            char_count += 1;
        }
        if char_count > Token::MAX_PUNCT_CHARS {
            return Err(DecodeStreamError::TokenOversize {
                tag,
                len: char_count,
                max: Token::MAX_PUNCT_CHARS,
            });
        }
        if contains_top_sentinel(text, &self.config) {
            return Err(DecodeStreamError::InvalidTokenPayload {
                tag,
                reason: "punctuation token contains configured lexical sentinel",
            });
        }

        writer.write_all(text.as_bytes())?;
        Ok(())
    }

    fn decode_comment<R: ReadRaw, W: Write>(
        &self,
        kind: Comment,
        tag: u8,
        reader: &mut R,
        writer: &mut LargeWriter<W>,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<(), DecodeStreamError> {
        match kind {
            Comment::SingleLine => {
                let Some(prefix) = self.config.comments.singleline.as_ref() else {
                    return Err(DecodeStreamError::UnconfiguredComment { kind });
                };
                let text = read_utf8_comment_payload(reader, buf)?;
                if has_enabled_newline(text, &self.config.whitespace) {
                    return Err(DecodeStreamError::InvalidTokenPayload {
                        tag,
                        reason: "single-line comment payload contains enabled newline",
                    });
                }
                writer.write_all(prefix.as_bytes())?;
                writer.write_all(text.as_bytes())?;
            }
            Comment::DocSingleLine => {
                let Some(prefix) = self.config.comments.doc_singleline.as_ref() else {
                    return Err(DecodeStreamError::UnconfiguredComment { kind });
                };
                let text = read_utf8_comment_payload(reader, buf)?;
                if has_enabled_newline(text, &self.config.whitespace) {
                    return Err(DecodeStreamError::InvalidTokenPayload {
                        tag,
                        reason: "doc-single-line comment payload contains enabled newline",
                    });
                }
                writer.write_all(prefix.as_bytes())?;
                writer.write_all(text.as_bytes())?;
            }
            Comment::MultiLine => {
                let Some(pair) = self.config.comments.multiline.as_ref() else {
                    return Err(DecodeStreamError::UnconfiguredComment { kind });
                };
                let text = read_utf8_comment_payload(reader, buf)?;
                if text.contains(pair.end.as_str()) {
                    return Err(DecodeStreamError::InvalidTokenPayload {
                        tag,
                        reason: "multi-line comment payload contains closing delimiter",
                    });
                }
                writer.write_all(pair.start.as_bytes())?;
                writer.write_all(text.as_bytes())?;
                writer.write_all(pair.end.as_bytes())?;
            }
            Comment::DocMultiLine => {
                let Some(pair) = self.config.comments.doc_multiline.as_ref() else {
                    return Err(DecodeStreamError::UnconfiguredComment { kind });
                };
                let text = read_utf8_comment_payload(reader, buf)?;
                if text.contains(pair.end.as_str()) {
                    return Err(DecodeStreamError::InvalidTokenPayload {
                        tag,
                        reason: "doc-multi-line comment payload contains closing delimiter",
                    });
                }
                writer.write_all(pair.start.as_bytes())?;
                writer.write_all(text.as_bytes())?;
                writer.write_all(pair.end.as_bytes())?;
            }
        }
        Ok(())
    }

    fn decode_string<R: ReadRaw, W: Write>(
        &self,
        ty: u4,
        tag: u8,
        reader: &mut R,
        writer: &mut LargeWriter<W>,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<(), DecodeStreamError> {
        let Some(rule_index) = self.strings_by_id[ty.to_u8() as usize] else {
            return Err(DecodeStreamError::UnknownStringType { ty });
        };
        let rule = &self
            .config
            .strings
            .get_index(rule_index.to_u8() as usize)
            .unwrap_or_else(|| unreachable!())
            .1;

        let len = match rule.limit.len_prefix_bytes() {
            1 => reader.read_raw_len::<U8MAX>()?,
            2 => reader.read_raw_len::<U16MAX>()?,
            3 => reader.read_raw_len::<MAX_TOKEN_LEN>()?,
            _ => unreachable!(),
        };
        let max = rule.limit.as_usize();
        if len > max {
            return Err(DecodeStreamError::TokenOversize { tag, len, max });
        }

        reader.read_raw_buf::<MAX_TOKEN_LEN>(&mut buf[..len])?;
        let text = core::str::from_utf8(&buf[..len])?;
        validate_string_payload(text, rule, &self.config.whitespace, tag)?;

        let delim_bytes = rule.delim.as_bytes();
        writer.write_all(delim_bytes)?;
        writer.write_all(text.as_bytes())?;
        writer.write_all(delim_bytes)?;
        Ok(())
    }
}

impl TryFrom<Config> for Decoder {
    type Error = ConfigError;

    #[inline]
    fn try_from(config: Config) -> Result<Self, Self::Error> { Self::new(config) }
}

/// Reads a `u24` LE length-prefixed comment payload (`0..=MAX_TOKEN_LEN`) into
/// `buf` and validates UTF-8.
#[inline]
fn read_utf8_comment_payload<'b, R: ReadRaw>(
    reader: &mut R,
    buf: &'b mut [u8; MAX_TOKEN_LEN],
) -> Result<&'b str, DecodeStreamError> {
    let len = reader.read_raw_len::<MAX_TOKEN_LEN>()?;
    reader.read_raw_buf::<MAX_TOKEN_LEN>(&mut buf[..len])?;
    Ok(core::str::from_utf8(&buf[..len])?)
}
