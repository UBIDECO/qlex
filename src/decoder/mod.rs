//! Streaming reconstruction of UTF-8 source from a `.qlex` or `.plex` stream.
//!
//! [`Decoder::new`] validates the configuration and indexes string rules by ID.
//! [`Decoder::decode`] checks each stream header before writing any source.

// `no_alloc` support precludes boxing inline `LangName` (`HeaplessString<255>`) fields inside
// `DecodeStreamError` (see `#[allow(clippy::large_enum_variant)]` in `src/error/mod.rs`).
#![allow(clippy::result_large_err)]

mod stream;
mod validate;
#[cfg(test)]
mod tests;

use amplify::confined::{U8MAX, U16MAX};
use amplify::io::LargeWriter;
#[cfg(feature = "std")]
use amplify::io::StdIo;
use amplify::io::traits::{Read, Write};

pub(crate) use self::stream::{StreamReader, flush_retry_interrupted, read_plex, read_token};
pub(crate) use self::validate::payload_markers;
use crate::TokenBuf;
use crate::config::{BracketKind, Config, PostProcessConfig};
use crate::error::{ConfigError, DecodeStreamError};
use crate::header::StreamFormat;
use crate::post::{MAX_INDENT_DEPTH, PlexToken};
use crate::sentinel::SentinelTable;
use crate::token::{Token, Whitespace};

const SPACES_255: [u8; U8MAX] = [b' '; U8MAX];
const TABS_255: [u8; U8MAX] = [b'\t'; U8MAX];
const LF_255: [u8; U8MAX] = [b'\n'; U8MAX];
const CR_255: [u8; U8MAX] = [b'\r'; U8MAX];

/// Single-pass decoder for lexical and post-processed streams.
///
/// Input and reconstructed UTF-8 output are each bounded by `U32MAX` bytes.
/// Both formats use the caller's reusable [`TokenBuf`]. For `.plex` the decoder
/// also checks nesting using a fixed stack of one byte per possible opening
/// depth (`65_535` bytes).
#[derive(Clone, PartialEq, Eq, Debug, Getters)]
pub struct Decoder {
    /// Validated language configuration owned by this decoder.
    config: Config,
    /// The same marker and fallback matching used by the lexer.
    #[getter(skip)]
    sentinels: SentinelTable,
}

impl Decoder {
    /// Validates `config`, builds its `u4` string rule index, and constructs a
    /// [`Decoder`] owning `config` by value.
    #[inline]
    pub fn new(config: Config) -> Result<Self, ConfigError> {
        let sentinels = SentinelTable::compile(&config)?;
        Ok(Self { config, sentinels })
    }

    /// Consumes this [`Decoder`] and returns the owned [`Config`].
    #[inline]
    pub fn into_config(self) -> Config { self.config }

    /// Decodes a lexical stream, checking the language and token invariants.
    /// On success, flushes `output` and returns the number of source bytes
    /// written. For post-processed records use [`Self::decode_format`].
    pub fn decode<R: Read, W: Write>(
        &self,
        input: R,
        output: W,
        buf: &mut TokenBuf,
    ) -> Result<u64, DecodeStreamError> {
        self.decode_format(StreamFormat::Qlex, input, output, buf)
    }

    /// Decodes a stream using the selected record format. Both formats
    /// begin with the language header.
    pub fn decode_format<R: Read, W: Write>(
        &self,
        format: StreamFormat,
        input: R,
        output: W,
        buf: &mut TokenBuf,
    ) -> Result<u64, DecodeStreamError> {
        let reader = StreamReader::new(input, &self.config, format)?;
        match format {
            StreamFormat::Qlex => self.decode_records::<0>(reader, output, buf),
            StreamFormat::Plex => self.decode_records::<U16MAX>(reader, output, buf),
        }
    }

    // Keep the .plex bracket stack out of the .qlex call frame.
    #[inline(never)]
    fn decode_records<const N: usize>(
        &self,
        mut reader: StreamReader<impl Read>,
        output: impl Write,
        buf: &mut TokenBuf,
    ) -> Result<u64, DecodeStreamError> {
        let mut writer = LargeWriter::new(output);
        let mut balance = Balance {
            brackets: [BracketKind::Paren; N],
            open: 0,
            indents: 0,
        };
        while let Some((tag, input)) = reader.next_tag()? {
            if PlexToken::is_tag(tag) {
                let text = balance.apply(read_plex(tag, input)?, self.config.post_process)?;
                writer.write_all(text.as_bytes())?;
                continue;
            }
            match read_token(tag, input, &self.config, &self.sentinels, buf)? {
                (Token::Whitespace(ws), _) => self.decode_whitespace(ws, &mut writer)?,
                (Token::Punct(ch), _) => {
                    writer.write_all(ch.encode_utf8(&mut [0; 4]).as_bytes())?;
                }
                (token, len) => {
                    let (start, end) = payload_markers(token, &self.config, &self.sentinels)?;
                    writer.write_all(start.as_bytes())?;
                    writer.write_all(&buf[..len])?;
                    writer.write_all(end.as_bytes())?;
                }
            }
        }
        if balance.open != 0 {
            return Err(DecodeStreamError::UnbalancedBracket {
                depth: balance.open - 1,
            });
        }
        if balance.indents != 0 {
            return Err(DecodeStreamError::UnbalancedIndent);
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
        buf: &mut TokenBuf,
    ) -> Result<u64, DecodeStreamError> {
        self.decode(StdIo::new(input), StdIo::new(output), buf)
    }

    /// Standard I/O adapter for [`Self::decode_format`].
    #[cfg(feature = "std")]
    #[inline]
    pub fn decode_format_std<R: std::io::Read, W: std::io::Write>(
        &self,
        format: StreamFormat,
        input: R,
        output: W,
        buf: &mut TokenBuf,
    ) -> Result<u64, DecodeStreamError> {
        self.decode_format(format, StdIo::new(input), StdIo::new(output), buf)
    }

    /// Decodes a `.qlex` or `.plex` file, which starts with the signature of
    /// its format. Only a file has a signature. Buffers the reads and
    /// returns that format with the number of source bytes written.
    #[cfg(feature = "std")]
    pub fn decode_file<W: std::io::Write>(
        &self,
        input: &std::fs::File,
        output: W,
        buf: &mut TokenBuf,
    ) -> Result<(StreamFormat, u64), DecodeStreamError> {
        let format = StreamFormat::read_magic(input)?;
        let input = std::io::BufReader::new(input);
        let written = self.decode_format_std(format, input, output, buf)?;
        Ok((format, written))
    }

    fn decode_whitespace<W: Write>(
        &self,
        ws: Whitespace,
        writer: &mut LargeWriter<W>,
    ) -> Result<(), DecodeStreamError> {
        match ws {
            Whitespace::Spaces(count) => {
                writer.write_all(&SPACES_255[..count.get() as usize])?;
            }
            Whitespace::Tabs(count) => {
                writer.write_all(&TABS_255[..count.get() as usize])?;
            }
            Whitespace::Newline(count) => {
                let Some(nl) = self.config.whitespace.canonical_newline() else {
                    return Err(DecodeStreamError::NoNewlineConfigured);
                };
                let n = usize::from(count.get());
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
}

impl TryFrom<Config> for Decoder {
    type Error = ConfigError;

    #[inline]
    fn try_from(config: Config) -> Result<Self, Self::Error> { Self::new(config) }
}

struct Balance<const N: usize> {
    brackets: [BracketKind; N],
    open: u16,
    indents: usize,
}

impl<const N: usize> Balance<N> {
    /// Validate a post-processing record and return the source text it
    /// represents.
    fn apply(
        &mut self,
        token: PlexToken,
        config: PostProcessConfig,
    ) -> Result<&'static str, DecodeStreamError> {
        match token {
            PlexToken::OpenBracket { kind, .. } | PlexToken::CloseBracket { kind, .. }
                if !config.brackets.contains(kind) =>
            {
                Err(DecodeStreamError::UnconfiguredBracket { kind })
            }
            PlexToken::OpenBracket { kind, depth } => {
                if depth != self.open ||
                    depth >= config.max_bracket_depth.as_u16() ||
                    usize::from(depth) >= N
                {
                    return Err(DecodeStreamError::UnbalancedBracket { depth });
                }
                self.brackets[usize::from(depth)] = kind;
                self.open += 1;
                Ok(kind.open_str())
            }
            PlexToken::CloseBracket { kind, depth } => {
                if self.open.checked_sub(1) != Some(depth) ||
                    self.brackets[usize::from(depth)] != kind
                {
                    return Err(DecodeStreamError::UnbalancedBracket { depth });
                }
                self.open -= 1;
                Ok(kind.close_str())
            }
            _ if !config.indent => Err(DecodeStreamError::InvalidTokenPayload {
                tag: token.tag_byte(),
                reason: "layout is disabled in this configuration",
            }),
            _ if self.open != 0 => Err(DecodeStreamError::InvalidTokenPayload {
                tag: token.tag_byte(),
                reason: "layout is suspended inside brackets",
            }),
            PlexToken::LogicalNewline => Ok(""),
            PlexToken::Indent => {
                if self.indents == MAX_INDENT_DEPTH {
                    return Err(DecodeStreamError::UnbalancedIndent);
                }
                self.indents += 1;
                Ok("")
            }
            PlexToken::Dedent => {
                self.indents = self
                    .indents
                    .checked_sub(1)
                    .ok_or(DecodeStreamError::UnbalancedIndent)?;
                Ok("")
            }
        }
    }
}
