//! Confined `no_std` / `no_alloc` streaming `.qlex` binary decoder (`Decoder`).

// `no_alloc` support precludes boxing inline `LangName` (`HeaplessString<255>`) fields inside
// `DecodeStreamError` (see `#[allow(clippy::large_enum_variant)]` in `src/error.rs`).
#![allow(clippy::result_large_err)]

use amplify::confined::{U8MAX, U16MAX, U32MAX};
#[cfg(feature = "std")]
use amplify::io::StdIo;
use amplify::io::traits::{Read, Write};
use amplify::io::{ConfinedIoError, ErrorKind, IoError, LargeReader, LargeWriter};
use amplify::num::u4;
use strict_encoding::{ReadRaw, StrictDecode, StrictReader};

use crate::MAX_TOKEN_LEN;
use crate::config::{Config, MAX_STRING_RULES, StringConfig, WhitespaceConfig};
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
            let token = Token::strict_decode(&mut PrependByte {
                first: Some(first_byte),
                rest: &mut reader,
            })?;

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

/// Prepends an already-probed tag byte onto an inner [`ReadRaw`] source so
/// [`Token::strict_decode`] remains the single decoding authority without
/// misclassifying mid-token EOF as clean stream EOF.
struct PrependByte<'a, R> {
    first: Option<u8>,
    rest: &'a mut R,
}

impl<R: ReadRaw> ReadRaw for PrependByte<'_, R> {
    #[inline]
    fn read_raw_buf<const MAX_LEN: usize>(&mut self, buf: &mut [u8]) -> Result<(), IoError> {
        if buf.len() > MAX_LEN {
            return Err(ConfinedIoError::Oversize {
                count: buf.len(),
                max: MAX_LEN,
            }
            .into());
        }
        let Some((head, tail)) = buf.split_first_mut() else {
            return Ok(());
        };
        if let Some(byte) = self.first.take() {
            *head = byte;
            if !tail.is_empty() {
                self.rest.read_raw_buf::<MAX_LEN>(tail)?;
            }
            Ok(())
        } else {
            self.rest.read_raw_buf::<MAX_LEN>(buf)
        }
    }
}

/// Probes 1 byte from a released inner stream after [`LargeReader`] reaches
/// exact `U32MAX` bytes, succeeding on clean EOF (`Ok(0)`) and returning
/// [`ConfinedIoError::Oversize`] if any trailing byte remains.
#[inline]
fn probe_exhausted_eof<R: Read>(inner: &mut R) -> Result<(), DecodeStreamError> {
    let mut probe = [0u8; 1];
    loop {
        match inner.read(&mut probe) {
            Ok(0) => return Ok(()),
            Ok(extra) => {
                return Err(DecodeStreamError::Io(
                    ConfinedIoError::Oversize {
                        count: U32MAX.saturating_add(extra),
                        max: U32MAX,
                    }
                    .into(),
                ));
            }
            Err(ref err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(DecodeStreamError::Io(err)),
        }
    }
}

/// Probes the leading 1-byte token wire tag at a token boundary, returning
/// `Ok(None)` at clean EOF or `Ok(Some(tag))` when another token follows.
#[inline]
fn probe_next_tag_byte<R: Read>(
    large: &mut LargeReader<R>,
) -> Result<Option<u8>, DecodeStreamError> {
    let mut tag_buf = [0u8; 1];
    loop {
        match large.read(&mut tag_buf) {
            Ok(0) => return Ok(None),
            Ok(1) => return Ok(Some(tag_buf[0])),
            Ok(_) => {
                return Err(DecodeStreamError::Io(IoError::from_kind(ErrorKind::InvalidData)));
            }
            Err(ref err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(DecodeStreamError::Io(err)),
        }
    }
}

/// Flushes `writer` while retrying [`ErrorKind::Interrupted`].
#[inline]
fn flush_retry_interrupted<W: Write>(writer: &mut LargeWriter<W>) -> Result<(), DecodeStreamError> {
    loop {
        match writer.flush() {
            Ok(()) => return Ok(()),
            Err(ref err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(DecodeStreamError::Io(err)),
        }
    }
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

/// Returns `true` if `text` contains any enabled line-ending sequence in `ws`.
#[inline]
fn has_enabled_newline(text: &str, ws: &WhitespaceConfig) -> bool {
    (ws.lf && text.contains('\n')) ||
        (ws.cr && text.contains('\r')) ||
        (ws.lfcr && text.contains("\n\r")) ||
        (ws.crlf && text.contains("\r\n"))
}

/// Returns `true` if `text` contains any enabled newline, string opening
/// delimiter, or comment opening marker from `config` (none of which can ever
/// appear inside a valid `Ident` or `Punct` token emitted by [`crate::Lexer`]).
fn contains_top_sentinel(text: &str, config: &Config) -> bool {
    if has_enabled_newline(text, &config.whitespace) {
        return true;
    }
    for (_, rule) in &config.strings {
        if text.contains(rule.delim.as_str()) {
            return true;
        }
    }
    if let Some(s) = &config.comments.singleline &&
        text.contains(s.as_str())
    {
        return true;
    }
    if let Some(s) = &config.comments.doc_singleline &&
        text.contains(s.as_str())
    {
        return true;
    }
    if let Some(pair) = &config.comments.multiline &&
        text.contains(pair.start.as_str())
    {
        return true;
    }
    if let Some(pair) = &config.comments.doc_multiline &&
        text.contains(pair.start.as_str())
    {
        return true;
    }
    false
}

/// Validates that `text` can be wrapped in `rule.delim` without violating
/// single-line or delimiter/escape framing invariants.
fn validate_string_payload(
    text: &str,
    rule: &StringConfig,
    ws: &WhitespaceConfig,
    tag: u8,
) -> Result<(), DecodeStreamError> {
    if !rule.multiline && has_enabled_newline(text, ws) {
        return Err(DecodeStreamError::InvalidTokenPayload {
            tag,
            reason: "newline is not allowed inside single-line string payload",
        });
    }

    let delim = rule.delim.as_str();
    let esc = rule.escape.as_ref().map(|d| d.as_str());

    // When `newline_unindent` is active and `delim` or `esc` itself contains
    // whitespace, leading whitespace stripping / tab expansion can legitimately
    // alter whitespace adjacent to newlines.
    if rule.newline_unindent &&
        (delim.contains([' ', '\t']) || esc.is_some_and(|e| e.contains([' ', '\t', '\n', '\r'])))
    {
        return Ok(());
    }

    let Some(esc_str) = esc else {
        if text.contains(delim) {
            return Err(DecodeStreamError::InvalidTokenPayload {
                tag,
                reason: "string payload contains unescaped closing delimiter",
            });
        }
        return Ok(());
    };

    let delim_chars = delim.chars().count();
    let esc_chars = esc_str.chars().count();
    let e0 = esc_str.chars().next().unwrap_or_else(|| unreachable!());
    let d0 = delim.chars().next().unwrap_or_else(|| unreachable!());
    let mut rem = text;

    while let Some(idx) = rem.find([e0, d0]) {
        rem = &rem[idx..];
        if rem.starts_with(esc_str) && (esc_chars >= delim_chars || !rem.starts_with(delim)) {
            rem = &rem[esc_str.len()..];
            let Some(escaped_ch) = rem.chars().next() else {
                return Err(DecodeStreamError::InvalidTokenPayload {
                    tag,
                    reason: "dangling escape sequence at end of string payload",
                });
            };
            rem = &rem[escaped_ch.len_utf8()..];
        } else if rem.starts_with(delim) {
            return Err(DecodeStreamError::InvalidTokenPayload {
                tag,
                reason: "string payload contains unescaped closing delimiter",
            });
        } else {
            let ch = rem.chars().next().unwrap_or_else(|| unreachable!());
            rem = &rem[ch.len_utf8()..];
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use amplify::confined::{self, U32MAX};
    use amplify::io::traits::{Read, Write};
    use amplify::io::{ConfinedIoError, ErrorKind, IoError, IoResult, NullIo};
    use amplify::num::u4;
    use strict_encoding::{DecodeError, StrictEncode, StrictWriter, WriteRaw};

    use super::Decoder;
    use crate::config::tests::build_parseltongue_config;
    use crate::config::{
        CommentsConfig, Config, DelimPair, Limit, StringConfig, StringRules, TabConfig,
        WhitespaceConfig, delim_from_str,
    };
    use crate::error::{ConfigError, DecodeStreamError};
    use crate::header::{AsciiName, LangName, QlexHeader, Version};
    use crate::lexer::Lexer;
    use crate::token::{Comment, Token};
    use crate::{MAX_TOKEN_LEN, TokenBuf};

    fn write_header(config: &crate::config::Config, buf: &mut [u8]) -> usize {
        let cursor = config
            .header()
            .strict_encode(StrictWriter::buffer::<264>())
            .unwrap()
            .unbox()
            .release();
        let written = usize::try_from(cursor.position()).unwrap();
        buf[..written].copy_from_slice(&cursor.into_inner()[..written]);
        written
    }

    /// Runs `f` with a reusable `&mut TokenBuf` (`[u8; 1 << 20]`):
    /// heap-allocated when `alloc` is enabled (avoiding stack pressure across
    /// parallel test threads) and stack-backed in pure `no_std` + `no_alloc`
    /// builds.
    fn with_token_buf<T>(f: impl FnOnce(&mut TokenBuf) -> T) -> T {
        #[cfg(feature = "alloc")]
        {
            let mut boxed: alloc::boxed::Box<TokenBuf> = alloc::vec![0u8; MAX_TOKEN_LEN]
                .into_boxed_slice()
                .try_into()
                .unwrap_or_else(|_| unreachable!());
            f(&mut boxed)
        }
        #[cfg(not(feature = "alloc"))]
        {
            let mut buf = [0u8; MAX_TOKEN_LEN];
            f(&mut buf)
        }
    }

    /// Chunked reader yielding at most `step` bytes per call and optionally
    /// injecting one `ErrorKind::Interrupted` before every read.
    struct StepReader<'a> {
        src: &'a [u8],
        step: usize,
        inject_interrupted: bool,
        interrupted_pending: bool,
    }

    impl<'a> StepReader<'a> {
        const fn new(src: &'a [u8], step: usize, inject_interrupted: bool) -> Self {
            Self {
                src,
                step,
                inject_interrupted,
                interrupted_pending: inject_interrupted,
            }
        }
    }

    impl Read for StepReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
            if self.inject_interrupted && self.interrupted_pending {
                self.interrupted_pending = false;
                return Err(IoError::from_kind(ErrorKind::Interrupted));
            }
            self.interrupted_pending = self.inject_interrupted;
            if self.src.is_empty() || buf.is_empty() {
                return Ok(0);
            }
            let n = buf.len().min(self.step).min(self.src.len());
            buf[..n].copy_from_slice(&self.src[..n]);
            self.src = &self.src[n..];
            Ok(n)
        }
    }

    /// Chunked writer accepting at most `step` bytes per call and injecting
    /// `Interrupted` on both `write` and `flush`.
    struct InterruptingSliceWriter<'a> {
        dst: &'a mut [u8],
        pos: usize,
        step: usize,
        interrupted_pending: bool,
        flush_interrupted_pending: bool,
        flushed: bool,
    }

    impl<'a> InterruptingSliceWriter<'a> {
        fn new(dst: &'a mut [u8], step: usize) -> Self {
            Self {
                dst,
                pos: 0,
                step,
                interrupted_pending: true,
                flush_interrupted_pending: true,
                flushed: false,
            }
        }
    }

    impl Write for InterruptingSliceWriter<'_> {
        fn write(&mut self, buf: &[u8]) -> IoResult<usize> {
            if self.interrupted_pending {
                self.interrupted_pending = false;
                return Err(IoError::from_kind(ErrorKind::Interrupted));
            }
            self.interrupted_pending = true;
            if buf.is_empty() {
                return Ok(0);
            }
            let avail = self.dst.len() - self.pos;
            if avail == 0 {
                return Err(IoError::from_kind(ErrorKind::WriteZero));
            }
            let n = buf.len().min(self.step).min(avail);
            self.dst[self.pos..self.pos + n].copy_from_slice(&buf[..n]);
            self.pos += n;
            Ok(n)
        }

        fn flush(&mut self) -> IoResult<()> {
            if self.flush_interrupted_pending {
                self.flush_interrupted_pending = false;
                return Err(IoError::from_kind(ErrorKind::Interrupted));
            }
            self.flushed = true;
            Ok(())
        }
    }

    /// Zero-allocation synthetic `Read` yielding `prefix` + `repeat` copies of
    /// `fill` + `suffix`.
    struct SyntheticStream<'a> {
        prefix: &'a [u8],
        fill: u8,
        repeat_rem: usize,
        suffix: &'a [u8],
    }

    impl Read for SyntheticStream<'_> {
        fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            if !self.prefix.is_empty() {
                let n = buf.len().min(self.prefix.len());
                buf[..n].copy_from_slice(&self.prefix[..n]);
                self.prefix = &self.prefix[n..];
                return Ok(n);
            }
            if self.repeat_rem > 0 {
                let n = buf.len().min(self.repeat_rem);
                buf[..n].fill(self.fill);
                self.repeat_rem -= n;
                return Ok(n);
            }
            if !self.suffix.is_empty() {
                let n = buf.len().min(self.suffix.len());
                buf[..n].copy_from_slice(&self.suffix[..n]);
                self.suffix = &self.suffix[n..];
                return Ok(n);
            }
            Ok(0)
        }
    }

    #[test]
    fn decoder_owns_config_by_value_getters_and_validates_on_construction() {
        let cfg = build_parseltongue_config();
        let decoder = Decoder::try_from(cfg.clone()).unwrap();
        assert_eq!(decoder.config(), &cfg);
        assert_eq!(decoder.clone(), decoder);
        assert_eq!(decoder.into_config(), cfg);

        let mut bad_cfg = build_parseltongue_config();
        bad_cfg.whitespace.tab = TabConfig::new(0, true);
        assert_eq!(Decoder::new(bad_cfg), Err(ConfigError::ZeroTabSpaces));

        let mut dup_id = build_parseltongue_config();
        dup_id
            .strings
            .insert(AsciiName::try_from_str("dup").unwrap(), StringConfig {
                id: u4::with(0),
                delim: delim_from_str("~").unwrap(),
                limit: Limit::BITS_8,
                multiline: false,
                newline_unindent: false,
                escape: None,
            })
            .unwrap();
        assert_eq!(Decoder::new(dup_id), Err(ConfigError::DuplicateStringId { id: u4::with(0) }));
    }

    #[test]
    fn parseltongue_roundtrip_all_tokens_chunked_interrupted_and_idempotent() {
        let cfg = build_parseltongue_config();
        let lexer = Lexer::new(cfg.clone()).unwrap();
        let decoder = Decoder::new(cfg).unwrap();

        with_token_buf(|buf| {
            // 1. Empty source -> 19-byte header -> 0 reconstructed bytes.
            let mut qlex_empty = [0u8; 32];
            let qlen_empty = lexer.lex(&b""[..], &mut qlex_empty[..], buf).unwrap() as usize;
            let mut restored_empty = [0u8; 8];
            let dlen_empty = decoder
                .decode(&qlex_empty[..qlen_empty], &mut restored_empty[..], buf)
                .unwrap();
            assert_eq!(dlen_empty, 0);

            // 2. Comprehensive ParselTongue source exercising every token &
            //    subtype.
            let src = concat!(
                "--- doc line\n",
                "-- regular line\n\r",
                "{-- doc block --}\t{- block -}\n",
                "let _λ1 = 'a\\'b' + \"c\\\"d\\\\\\nline2\" + `raw\\`bt` + \"\"\"\n",
                "    triple \\\"\"\" line1\n",
                "      indented 🦀漢\n",
                "    \"\"\"\n",
                "foo--inline\n",
                "a+-{--adj--}b x\"str\"y '' \"\" \"\"\"\"\"\" {- -} --"
            );

            // Expected normalized output (`\n\r` -> `\n`, `\t` -> 4 spaces,
            // `"""` unindented by 4 cols).
            let expected = concat!(
                "--- doc line\n",
                "-- regular line\n",
                "{-- doc block --}    {- block -}\n",
                "let _λ1 = 'a\\'b' + \"c\\\"d\\\\\\nline2\" + `raw\\`bt` + \"\"\"\n",
                "triple \\\"\"\" line1\n",
                "  indented 🦀漢\n",
                "\"\"\"\n",
                "foo--inline\n",
                "a+-{--adj--}b x\"str\"y '' \"\" \"\"\"\"\"\" {- -} --"
            );

            let mut qlex = [0u8; 1024];
            let qlen = lexer.lex(src.as_bytes(), &mut qlex[..], buf).unwrap() as usize;

            let mut restored = [0u8; 1024];
            let dlen = decoder
                .decode(&qlex[..qlen], &mut restored[..], buf)
                .unwrap() as usize;
            assert_eq!(core::str::from_utf8(&restored[..dlen]).unwrap(), expected);

            // 1-byte-at-a-time streaming with `ErrorKind::Interrupted` on both
            // Read and Write/flush.
            let mut restored_chunked = [0u8; 1024];
            let mut writer = InterruptingSliceWriter::new(&mut restored_chunked[..], 1);
            let dlen_chunked = decoder
                .decode(StepReader::new(&qlex[..qlen], 1, true), &mut writer, buf)
                .unwrap() as usize;
            assert!(writer.flushed);
            assert_eq!(dlen_chunked, dlen);
            assert_eq!(&restored_chunked[..dlen_chunked], expected.as_bytes());

            // Re-lexing reconstructed source produces byte-for-byte identical
            // `.qlex` output.
            let mut qlex_again = [0u8; 1024];
            let qlen_again = lexer
                .lex(&restored[..dlen], &mut qlex_again[..], buf)
                .unwrap() as usize;
            assert_eq!(&qlex_again[..qlen_again], &qlex[..qlen]);

            #[cfg(feature = "std")]
            {
                let mut std_out = std::vec::Vec::new();
                let n_std = decoder
                    .decode_std(std::io::Cursor::new(&qlex[..qlen]), &mut std_out, buf)
                    .unwrap() as usize;
                assert_eq!(n_std, expected.len());
                assert_eq!(std_out.as_slice(), expected.as_bytes());
            }

            #[cfg(feature = "cli")]
            {
                let toml_cfg: Config =
                    toml::from_str(include_str!("../parseltongue.toml")).unwrap();
                let toml_dec = Decoder::new(toml_cfg).unwrap();
                let mut toml_restored = [0u8; 1024];
                let n_toml = toml_dec
                    .decode(&qlex[..qlen], &mut toml_restored[..], buf)
                    .unwrap() as usize;
                assert_eq!(&toml_restored[..n_toml], expected.as_bytes());
            }
        });
    }

    #[test]
    fn whitespace_tab_join_and_canonical_newline_modes() {
        with_token_buf(|buf| {
            let mut qlex = [0u8; 128];
            let mut out = [0u8; 1024];

            // 1. tab.join == true: "  \t " -> Spaces(7) -> "       "; Tabs(1)
            //    rejected.
            let cfg_join = build_parseltongue_config();
            let lex_join = Lexer::new(cfg_join.clone()).unwrap();
            let dec_join = Decoder::new(cfg_join.clone()).unwrap();

            let qn = lex_join.lex(&b"  \t "[..], &mut qlex[..], buf).unwrap() as usize;
            let dn = dec_join.decode(&qlex[..qn], &mut out[..], buf).unwrap() as usize;
            assert_eq!(&out[..dn], b"       ");

            let hdr_len = write_header(&cfg_join, &mut qlex);
            qlex[hdr_len..hdr_len + 2].copy_from_slice(&[0x43, 1]);
            assert_eq!(
                dec_join.decode(&qlex[..hdr_len + 2], &mut out[..], buf),
                Err(DecodeStreamError::UnexpectedTabs)
            );

            // 2. tab.join == false: "  \t\t " -> Spaces(2), Tabs(2), Spaces(1)
            //    -> "  \t\t ".
            let mut cfg_nojoin = build_parseltongue_config();
            cfg_nojoin.whitespace.tab = TabConfig::new(4, false);
            let lex_nojoin = Lexer::new(cfg_nojoin.clone()).unwrap();
            let dec_nojoin = Decoder::new(cfg_nojoin).unwrap();

            let qn2 = lex_nojoin.lex(&b"  \t\t "[..], &mut qlex[..], buf).unwrap() as usize;
            let dn2 = dec_nojoin.decode(&qlex[..qn2], &mut out[..], buf).unwrap() as usize;
            assert_eq!(&out[..dn2], b"  \t\t ");

            // 3. Canonical newline variants (`crlf`, `lfcr`, `cr`, and disabled
            //    newlines).
            for (ws, expected_nl) in [
                (
                    WhitespaceConfig {
                        cr: true,
                        lf: false,
                        lfcr: true,
                        crlf: true,
                        tab: TabConfig::new(4, false),
                    },
                    b"\r\n\r\n".as_slice(),
                ),
                (
                    WhitespaceConfig {
                        cr: true,
                        lf: false,
                        lfcr: true,
                        crlf: false,
                        tab: TabConfig::new(4, false),
                    },
                    b"\n\r\n\r".as_slice(),
                ),
                (
                    WhitespaceConfig {
                        cr: true,
                        lf: false,
                        lfcr: false,
                        crlf: false,
                        tab: TabConfig::new(4, false),
                    },
                    b"\r\r".as_slice(),
                ),
            ] {
                let mut nl_cfg = build_parseltongue_config();
                nl_cfg.strings = StringRules::new();
                nl_cfg.whitespace = ws;
                let dec = Decoder::new(nl_cfg.clone()).unwrap();
                let h = write_header(&nl_cfg, &mut qlex);
                qlex[h..h + 2].copy_from_slice(&[0x41, 2]);
                let written = dec.decode(&qlex[..h + 2], &mut out[..], buf).unwrap() as usize;
                assert_eq!(&out[..written], expected_nl);
            }

            // Disabled newlines reject `Whitespace::Newline` with
            // `NoNewlineConfigured`.
            let mut no_nl_cfg = build_parseltongue_config();
            no_nl_cfg.strings = StringRules::new();
            no_nl_cfg.whitespace = WhitespaceConfig {
                cr: false,
                lf: false,
                lfcr: false,
                crlf: false,
                tab: TabConfig::new(4, false),
            };
            let dec_no_nl = Decoder::new(no_nl_cfg.clone()).unwrap();
            let h = write_header(&no_nl_cfg, &mut qlex);
            qlex[h..h + 2].copy_from_slice(&[0x41, 1]);
            assert_eq!(
                dec_no_nl.decode(&qlex[..h + 2], &mut out[..], buf),
                Err(DecodeStreamError::NoNewlineConfigured)
            );
        });
    }

    #[test]
    fn header_mismatches_invalid_ascii_names_unknown_tags_and_truncations_rejected() {
        let cfg = build_parseltongue_config();
        let decoder = Decoder::new(cfg.clone()).unwrap();

        with_token_buf(|buf| {
            let mut out = [0u8; 128];

            // Empty and truncated headers
            assert!(matches!(
                decoder.decode(&[][..], &mut out[..], buf),
                Err(DecodeStreamError::Decode(DecodeError::Io(_)))
            ));
            assert!(matches!(
                decoder.decode(&[12, b'P', b'a', b'r'][..], &mut out[..], buf),
                Err(DecodeStreamError::Decode(DecodeError::Io(_)))
            ));

            // Invalid header LangName bytes (0 length, space, control byte,
            // non-ASCII UTF-8)
            for bad_hdr in [
                &[0u8, 1, 0, 0, 0, 0, 0][..],
                &[7, b'm', b'y', b' ', b'l', b'a', b'n', b'g', 1, 0, 0, 0, 0, 0][..],
                &[3, b'a', b'\n', b'b', 1, 0, 0, 0, 0, 0][..],
                &[5, 0xCE, 0xBB, b'a', b'n', b'g', 1, 0, 0, 0, 0, 0][..],
            ] {
                assert!(
                    matches!(
                        decoder.decode(bad_hdr, &mut out[..], buf),
                        Err(DecodeStreamError::Decode(
                            DecodeError::Confinement(_) | DecodeError::Ascii(_)
                        ))
                    ),
                    "expected header name decode failure for {bad_hdr:?}"
                );
            }

            // Header language name mismatch
            let mut raw = [0u8; 64];
            let wrong_name =
                QlexHeader::new(LangName::try_from_str("c++").unwrap(), Version::new(1, 0, 0));
            let cursor = wrong_name
                .strict_encode(StrictWriter::buffer::<64>())
                .unwrap()
                .unbox()
                .release();
            let n_name = usize::try_from(cursor.position()).unwrap();
            raw[..n_name].copy_from_slice(&cursor.into_inner()[..n_name]);
            assert_eq!(
                decoder.decode(&raw[..n_name], &mut out[..], buf),
                Err(DecodeStreamError::HeaderNameMismatch {
                    expected: cfg.name.clone(),
                    found: LangName::try_from_str("c++").unwrap(),
                })
            );

            // Header version mismatch
            let wrong_ver = QlexHeader::new(cfg.name.clone(), Version::new(2, 1, 0));
            let cursor = wrong_ver
                .strict_encode(StrictWriter::buffer::<64>())
                .unwrap()
                .unbox()
                .release();
            let n_ver = usize::try_from(cursor.position()).unwrap();
            raw[..n_ver].copy_from_slice(&cursor.into_inner()[..n_ver]);
            assert_eq!(
                decoder.decode(&raw[..n_ver], &mut out[..], buf),
                Err(DecodeStreamError::HeaderVersionMismatch {
                    expected: Version::new(1, 0, 0),
                    found: Version::new(2, 1, 0),
                })
            );

            let hdr_len = write_header(&cfg, &mut raw);

            // Unknown token wire tags
            for bad_tag in [0x00u8, 0x11, 0x21, 0x30, 0x35, 0x40, 0x44, 0x60, 0xFF] {
                raw[hdr_len] = bad_tag;
                assert_eq!(
                    decoder.decode(&raw[..hdr_len + 1], &mut out[..], buf),
                    Err(DecodeStreamError::Decode(DecodeError::EnumTagNotKnown("Token", bad_tag)))
                );
            }

            // Zero whitespace count -> ZeroNatural
            for ws_tag in [0x41u8, 0x42, 0x43] {
                raw[hdr_len..hdr_len + 2].copy_from_slice(&[ws_tag, 0x00]);
                assert_eq!(
                    decoder.decode(&raw[..hdr_len + 2], &mut out[..], buf),
                    Err(DecodeStreamError::Decode(DecodeError::ZeroNatural))
                );
            }

            // Truncated mid-token streams must NEVER be treated as clean EOF:
            // 1) Missing Whitespace count byte
            raw[hdr_len] = 0x42;
            assert!(matches!(
                decoder.decode(&raw[..hdr_len + 1], &mut out[..], buf),
                Err(DecodeStreamError::Decode(DecodeError::Io(_)))
            ));
            // 2) Missing Ident u8 length prefix
            raw[hdr_len] = 0x10;
            assert!(matches!(
                decoder.decode(&raw[..hdr_len + 1], &mut out[..], buf),
                Err(DecodeStreamError::Decode(DecodeError::Io(_)))
            ));
            // 3) Truncated u16 String length prefix (`double` id=1)
            raw[hdr_len..hdr_len + 2].copy_from_slice(&[0x51, 0x05]);
            assert!(matches!(
                decoder.decode(&raw[..hdr_len + 2], &mut out[..], buf),
                Err(DecodeStreamError::Decode(DecodeError::Io(_)))
            ));
            // 4) Truncated u24 Comment length prefix
            raw[hdr_len..hdr_len + 3].copy_from_slice(&[0x32, 0x05, 0x00]);
            assert!(matches!(
                decoder.decode(&raw[..hdr_len + 3], &mut out[..], buf),
                Err(DecodeStreamError::Decode(DecodeError::Io(_)))
            ));
            // 5) Truncated payload bytes (`Ident` claims 5 bytes, only 2 bytes
            //    present)
            raw[hdr_len..hdr_len + 4].copy_from_slice(&[0x10, 5, b'o', b'k']);
            assert!(matches!(
                decoder.decode(&raw[..hdr_len + 4], &mut out[..], buf),
                Err(DecodeStreamError::Io(_))
            ));
        });
    }

    #[test]
    fn rejects_all_consecutive_same_type_and_subtype_tokens() {
        let mut cfg = build_parseltongue_config();
        cfg.whitespace.tab = TabConfig::new(4, false); // allow `Tabs` so `Tabs` + `Tabs` hits tag guard
        let decoder = Decoder::new(cfg.clone()).unwrap();

        with_token_buf(|buf| {
            let mut raw = [0u8; 128];
            let mut out = [0u8; 1024];
            let h = write_header(&cfg, &mut raw);

            let cases: &[(&[u8], u8)] = &[
                // Spaces(255) + Spaces(45)
                (&[0x42, 255, 0x42, 45], 0x42),
                // Newline(1) + Newline(1)
                (&[0x41, 1, 0x41, 1], 0x41),
                // Tabs(1) + Tabs(1)
                (&[0x43, 1, 0x43, 1], 0x43),
                // Ident("a") + Ident("b")
                (&[0x10, 1, b'a', 0x10, 1, b'b'], 0x10),
                // Punct("+") + Punct("=")
                (&[0x20, 1, b'+', 0x20, 1, b'='], 0x20),
                // Comment::SingleLine + Comment::SingleLine
                (&[0x31, 1, 0, 0, b'a', 0x31, 1, 0, 0, b'b'], 0x31),
                // Comment::MultiLine + Comment::MultiLine
                (&[0x32, 1, 0, 0, b'a', 0x32, 1, 0, 0, b'b'], 0x32),
                // Comment::DocSingleLine + Comment::DocSingleLine
                (&[0x33, 1, 0, 0, b'a', 0x33, 1, 0, 0, b'b'], 0x33),
                // Comment::DocMultiLine + Comment::DocMultiLine
                (&[0x34, 1, 0, 0, b'a', 0x34, 1, 0, 0, b'b'], 0x34),
                // String { ty: 0 } + String { ty: 0 }
                (&[0x50, 1, b'a', 0x50, 1, b'b'], 0x50),
                // String { ty: 1 } (u16 len) + String { ty: 1 }
                (&[0x51, 1, 0, b'a', 0x51, 1, 0, b'b'], 0x51),
                // String { ty: 2 } (u24 len) + String { ty: 2 }
                (&[0x52, 1, 0, 0, b'a', 0x52, 1, 0, 0, b'b'], 0x52),
            ];

            for &(tokens_wire, expected_tag) in cases {
                raw[h..h + tokens_wire.len()].copy_from_slice(tokens_wire);
                assert_eq!(
                    decoder.decode(&raw[..h + tokens_wire.len()], &mut out[..], buf),
                    Err(DecodeStreamError::ConsecutiveSameToken { tag: expected_tag }),
                    "expected ConsecutiveSameToken(0x{expected_tag:02X})"
                );
            }

            // Distinct subtypes of the same outer variant remain valid
            // (`'a'"b"`, `{-a-}{--b--}`, `\n  \t`).
            let valid_distinct: &[u8] = &[
                0x50, 1, b'a', // 'a'
                0x51, 1, 0, b'b', // "b"
                0x32, 1, 0, 0, b'c', // {-c-}
                0x34, 1, 0, 0, b'd', // {--d--}
                0x41, 1, // \n
                0x42, 2, // "  "
                0x43, 1, // "\t"
            ];
            raw[h..h + valid_distinct.len()].copy_from_slice(valid_distinct);
            let n = decoder
                .decode(&raw[..h + valid_distinct.len()], &mut out[..], buf)
                .unwrap() as usize;
            assert_eq!(&out[..n], b"'a'\"b\"{-c-}{--d--}\n  \t");
        });
    }

    #[test]
    fn custom_numeric_limits_1mib_boundaries_and_ident_punct_bounds() {
        let mut strings = StringRules::new();
        strings
            .insert(AsciiName::try_from_str("s100").unwrap(), StringConfig {
                id: u4::with(0),
                delim: delim_from_str("'").unwrap(),
                limit: Limit::try_from_u32(100).unwrap(),
                multiline: false,
                newline_unindent: false,
                escape: None,
            })
            .unwrap();
        strings
            .insert(AsciiName::try_from_str("s4096").unwrap(), StringConfig {
                id: u4::with(1),
                delim: delim_from_str("\"").unwrap(),
                limit: Limit::try_from_u32(4096).unwrap(),
                multiline: false,
                newline_unindent: false,
                escape: None,
            })
            .unwrap();
        strings
            .insert(AsciiName::try_from_str("s20bit").unwrap(), StringConfig {
                id: u4::with(2),
                delim: delim_from_str("`").unwrap(),
                limit: Limit::BITS_20, // 1_048_575
                multiline: false,
                newline_unindent: false,
                escape: None,
            })
            .unwrap();
        strings
            .insert(AsciiName::try_from_str("smax").unwrap(), StringConfig {
                id: u4::with(3),
                delim: delim_from_str("~").unwrap(),
                limit: Limit::MAX, // 1_048_576
                multiline: false,
                newline_unindent: false,
                escape: None,
            })
            .unwrap();

        let cfg = Config {
            name: LangName::try_from_str("lim").unwrap(),
            version: Version::new(1, 0, 0),
            whitespace: WhitespaceConfig::default(),
            strings,
            comments: CommentsConfig {
                singleline: Some(delim_from_str("#").unwrap()),
                doc_singleline: None,
                multiline: Some(DelimPair::try_from_strs("/*", "*/").unwrap()),
                doc_multiline: None,
            },
        };
        let decoder = Decoder::new(cfg.clone()).unwrap();

        with_token_buf(|buf| {
            let mut prefix = [0u8; 320];
            let mut out = [0u8; 512];
            let h = write_header(&cfg, &mut prefix);

            // 1. Ident: 0 bytes fails TokenUndersize; 255 bytes succeeds.
            prefix[h..h + 2].copy_from_slice(&[0x10, 0]);
            assert_eq!(
                decoder.decode(&prefix[..h + 2], &mut out[..], buf),
                Err(DecodeStreamError::TokenUndersize {
                    tag: 0x10,
                    len: 0,
                    min: 1,
                })
            );
            prefix[h..h + 2].copy_from_slice(&[0x10, 255]);
            assert_eq!(
                decoder
                    .decode(
                        SyntheticStream {
                            prefix: &prefix[..h + 2],
                            fill: b'x',
                            repeat_rem: 255,
                            suffix: &[],
                        },
                        &mut out[..],
                        buf,
                    )
                    .unwrap(),
                255
            );

            // 2. Punct: 0 bytes fails TokenUndersize; 32 chars (including 32 *
            //    '🦀' = 128B) succeeds; 33 '+' chars (33B) and 33 '🦀' chars
            //    (132B) fail TokenOversize { len: 33, max: 32 }.
            prefix[h..h + 2].copy_from_slice(&[0x20, 0]);
            assert_eq!(
                decoder.decode(&prefix[..h + 2], &mut out[..], buf),
                Err(DecodeStreamError::TokenUndersize {
                    tag: 0x20,
                    len: 0,
                    min: 1,
                })
            );

            let mut crabs_wire = [0u8; 16 + 2 + 33 * 4];
            let hc = write_header(&cfg, &mut crabs_wire);
            crabs_wire[hc] = 0x20;
            crabs_wire[hc + 1] = 128;
            for i in 0..33 {
                let off = hc + 2 + i * 4;
                crabs_wire[off..off + 4].copy_from_slice("🦀".as_bytes());
            }
            assert_eq!(
                decoder
                    .decode(&crabs_wire[..hc + 2 + 128], &mut out[..], buf)
                    .unwrap(),
                128
            );
            crabs_wire[hc + 1] = 132;
            assert_eq!(
                decoder.decode(&crabs_wire[..hc + 2 + 132], &mut out[..], buf),
                Err(DecodeStreamError::TokenOversize {
                    tag: 0x20,
                    len: 33,
                    max: 32,
                })
            );

            prefix[h..h + 2].copy_from_slice(&[0x20, 33]);
            assert_eq!(
                decoder.decode(
                    SyntheticStream {
                        prefix: &prefix[..h + 2],
                        fill: b'+',
                        repeat_rem: 33,
                        suffix: &[],
                    },
                    &mut out[..],
                    buf,
                ),
                Err(DecodeStreamError::TokenOversize {
                    tag: 0x20,
                    len: 33,
                    max: 32,
                })
            );

            // 3. String limit = 100 (u8 prefix): 100 succeeds, 101 fails
            //    TokenOversize.
            prefix[h..h + 2].copy_from_slice(&[0x50, 100]);
            assert_eq!(
                decoder
                    .decode(
                        SyntheticStream {
                            prefix: &prefix[..h + 2],
                            fill: b'a',
                            repeat_rem: 100,
                            suffix: &[],
                        },
                        &mut out[..],
                        buf,
                    )
                    .unwrap(),
                102
            );
            prefix[h..h + 2].copy_from_slice(&[0x50, 101]);
            assert_eq!(
                decoder.decode(
                    SyntheticStream {
                        prefix: &prefix[..h + 2],
                        fill: b'a',
                        repeat_rem: 101,
                        suffix: &[],
                    },
                    &mut out[..],
                    buf,
                ),
                Err(DecodeStreamError::TokenOversize {
                    tag: 0x50,
                    len: 101,
                    max: 100,
                })
            );

            // 4. String limit = 4096 (u16 LE prefix): 4096 succeeds, 4097 fails
            //    TokenOversize.
            prefix[h] = 0x51;
            prefix[h + 1..h + 3].copy_from_slice(&4096u16.to_le_bytes());
            assert_eq!(
                decoder
                    .decode(
                        SyntheticStream {
                            prefix: &prefix[..h + 3],
                            fill: b'b',
                            repeat_rem: 4096,
                            suffix: &[],
                        },
                        NullIo,
                        buf,
                    )
                    .unwrap(),
                4098
            );
            prefix[h + 1..h + 3].copy_from_slice(&4097u16.to_le_bytes());
            assert_eq!(
                decoder.decode(
                    SyntheticStream {
                        prefix: &prefix[..h + 3],
                        fill: b'b',
                        repeat_rem: 4097,
                        suffix: &[],
                    },
                    NullIo,
                    buf,
                ),
                Err(DecodeStreamError::TokenOversize {
                    tag: 0x51,
                    len: 4097,
                    max: 4096,
                })
            );

            // 5. "20bit" string (1_048_575 B): 1_048_575 succeeds; 1_048_576
            //    fails TokenOversize; 1_048_577 fails
            //    `read_raw_len::<MAX_TOKEN_LEN>()` Confinement::Oversize.
            prefix[h..h + 4].copy_from_slice(&[0x52, 0xFF, 0xFF, 0x0F]); // 1_048_575
            assert_eq!(
                decoder
                    .decode(
                        SyntheticStream {
                            prefix: &prefix[..h + 4],
                            fill: b'c',
                            repeat_rem: (1 << 20) - 1,
                            suffix: &[],
                        },
                        NullIo,
                        buf,
                    )
                    .unwrap() as usize,
                (1 << 20) + 1
            );
            prefix[h..h + 4].copy_from_slice(&[0x52, 0x00, 0x00, 0x10]); // 1_048_576
            assert_eq!(
                decoder.decode(
                    SyntheticStream {
                        prefix: &prefix[..h + 4],
                        fill: b'c',
                        repeat_rem: 1 << 20,
                        suffix: &[],
                    },
                    NullIo,
                    buf,
                ),
                Err(DecodeStreamError::TokenOversize {
                    tag: 0x52,
                    len: 1 << 20,
                    max: (1 << 20) - 1,
                })
            );
            prefix[h..h + 4].copy_from_slice(&[0x52, 0x01, 0x00, 0x10]); // 1_048_577
            assert_eq!(
                decoder.decode(&prefix[..h + 4], NullIo, buf),
                Err(DecodeStreamError::Decode(DecodeError::Confinement(
                    confined::Error::Oversize {
                        len: MAX_TOKEN_LEN + 1,
                        max_len: MAX_TOKEN_LEN,
                    }
                )))
            );

            // 6. Limit::MAX string (1 << 20 B) and Comment (1 << 20 B): 1 MiB
            //    succeeds, 1 MiB + 1 fails!
            prefix[h..h + 4].copy_from_slice(&[0x53, 0x00, 0x00, 0x10]); // 1_048_576
            assert_eq!(
                decoder
                    .decode(
                        SyntheticStream {
                            prefix: &prefix[..h + 4],
                            fill: b'z',
                            repeat_rem: MAX_TOKEN_LEN,
                            suffix: &[],
                        },
                        NullIo,
                        buf,
                    )
                    .unwrap() as usize,
                MAX_TOKEN_LEN + 2
            );
            prefix[h..h + 4].copy_from_slice(&[0x53, 0x01, 0x00, 0x10]); // 1_048_577
            assert_eq!(
                decoder.decode(&prefix[..h + 4], NullIo, buf),
                Err(DecodeStreamError::Decode(DecodeError::Confinement(
                    confined::Error::Oversize {
                        len: MAX_TOKEN_LEN + 1,
                        max_len: MAX_TOKEN_LEN,
                    }
                )))
            );

            prefix[h..h + 4].copy_from_slice(&[0x32, 0x00, 0x00, 0x10]); // MultiLine comment 1 MiB
            assert_eq!(
                decoder
                    .decode(
                        SyntheticStream {
                            prefix: &prefix[..h + 4],
                            fill: b'm',
                            repeat_rem: MAX_TOKEN_LEN,
                            suffix: &[],
                        },
                        NullIo,
                        buf,
                    )
                    .unwrap() as usize,
                MAX_TOKEN_LEN + 4
            );
            prefix[h..h + 4].copy_from_slice(&[0x32, 0x01, 0x00, 0x10]); // 1 MiB + 1
            assert_eq!(
                decoder.decode(&prefix[..h + 4], NullIo, buf),
                Err(DecodeStreamError::Decode(DecodeError::Confinement(
                    confined::Error::Oversize {
                        len: MAX_TOKEN_LEN + 1,
                        max_len: MAX_TOKEN_LEN,
                    }
                )))
            );
        });
    }

    #[test]
    fn rejects_unconfigured_subtypes_invalid_utf8_and_smuggled_delimiters() {
        let mut sparse_cfg = build_parseltongue_config();
        sparse_cfg.comments = CommentsConfig::default(); // all 4 comment types disabled
        let sparse_dec = Decoder::new(sparse_cfg.clone()).unwrap();

        let pt_cfg = build_parseltongue_config();
        let pt_dec = Decoder::new(pt_cfg.clone()).unwrap();

        with_token_buf(|buf| {
            let mut raw = [0u8; 128];
            let mut out = [0u8; 128];

            // 1. Unconfigured comment subtypes
            let hs = write_header(&sparse_cfg, &mut raw);
            for (tag, kind) in [
                (0x31u8, Comment::SingleLine),
                (0x32, Comment::MultiLine),
                (0x33, Comment::DocSingleLine),
                (0x34, Comment::DocMultiLine),
            ] {
                raw[hs..hs + 4].copy_from_slice(&[tag, 0, 0, 0]);
                assert_eq!(
                    sparse_dec.decode(&raw[..hs + 4], &mut out[..], buf),
                    Err(DecodeStreamError::UnconfiguredComment { kind })
                );
            }

            // 2. Unconfigured string subtype (`ty = 9`)
            let hp = write_header(&pt_cfg, &mut raw);
            raw[hp..hp + 2].copy_from_slice(&[0x59, 0]);
            assert_eq!(
                pt_dec.decode(&raw[..hp + 2], &mut out[..], buf),
                Err(DecodeStreamError::UnknownStringType { ty: u4::with(9) })
            );

            // 3. Invalid UTF-8 across Ident, Punct, Comment, and String
            for bad_utf8_tok in [
                &[0x10u8, 1, 0xFF][..],
                &[0x20, 1, 0xFF][..],
                &[0x31, 1, 0, 0, 0xFF][..],
                &[0x50, 1, 0xFF][..],
            ] {
                raw[hp..hp + bad_utf8_tok.len()].copy_from_slice(bad_utf8_tok);
                assert!(matches!(
                    pt_dec.decode(&raw[..hp + bad_utf8_tok.len()], &mut out[..], buf),
                    Err(DecodeStreamError::Decode(DecodeError::Utf8(_)))
                ));
            }

            // 4. Token-smuggling / breakout payloads -> InvalidTokenPayload
            let invalid_payloads: &[&[u8]] = &[
                &[0x10, 3, b'a', b'+', b'b'],                   // Ident with Punct '+'
                &[0x10, 3, b'a', b' ', b'b'],                   // Ident with space
                &[0x10, 3, b'a', b'\n', b'b'],                  // Ident with enabled newline
                &[0x20, 2, b'+', b'a'],                         // Punct with Ident 'a'
                &[0x20, 1, b'_'],                               /* Punct with '_' (classified as
                                                                 * Ident) */
                &[0x20, 2, b'-', b'-'], // Punct smuggling `--` comment sentinel
                &[0x20, 2, b'{', b'-'], // Punct smuggling `{-` comment sentinel
                &[0x20, 1, b'\''],      // Punct smuggling `'` string delimiter
                &[0x31, 3, 0, 0, b'a', b'\n', b'b'], // SingleLine comment containing '\n'
                &[0x33, 4, 0, 0, b'a', b'\n', b'\r', b'b'], // DocSingleLine containing '\n\r'
                &[0x32, 4, 0, 0, b'x', b'-', b'}', b'y'], // MultiLine comment containing `-}`
                &[0x34, 5, 0, 0, b'x', b'-', b'-', b'}', b'y'], // DocMultiLine containing `--}`
                &[0x50, 3, b'a', b'\n', b'b'], // Single-line string containing '\n'
                &[0x50, 3, b'a', b'\'', b'b'], // Unescaped `'` inside single string
                &[0x50, 2, b'a', b'\\'], // Dangling trailing `\` in single string
                &[0x52, 5, 0, 0, b'a', b'"', b'"', b'"', b'b'], // Unescaped `"""` in triple string
            ];

            for bad_tok in invalid_payloads {
                raw[hp..hp + bad_tok.len()].copy_from_slice(bad_tok);
                let res = pt_dec.decode(&raw[..hp + bad_tok.len()], &mut out[..], buf);
                assert!(
                    matches!(res, Err(DecodeStreamError::InvalidTokenPayload { .. })),
                    "expected InvalidTokenPayload for {bad_tok:02X?}, got {res:?}"
                );
            }

            // Verify escaped closing delimiters inside strings DO succeed (e.g.
            // `"""end\""""` -> payload `end\"`)
            let mut writer = StrictWriter::buffer::<64>();
            writer = pt_cfg.header().strict_encode(writer).unwrap();
            writer = Token::String { ty: u4::with(2) }
                .strict_encode(writer)
                .unwrap();
            writer.write_raw_len::<MAX_TOKEN_LEN>(5).unwrap();
            writer.write_raw::<MAX_TOKEN_LEN>(b"end\\\"").unwrap();
            let cursor = writer.unbox().release();
            let qlen = usize::try_from(cursor.position()).unwrap();
            let qbytes = cursor.into_inner();
            let dn = pt_dec.decode(&qbytes[..qlen], &mut out[..], buf).unwrap() as usize;
            assert_eq!(&out[..dn], b"\"\"\"end\\\"\"\"\"");

            // Output buffer exhaustion maps to `DecodeStreamError::Io`.
            let mut tiny_out = [0u8; 4];
            assert!(matches!(
                pt_dec.decode(&qbytes[..qlen], &mut tiny_out[..], buf),
                Err(DecodeStreamError::Io(_))
            ));

            // 16-char Unicode sentinel (`🦀` * 16) + multi-char escape (`''`
            // over `'`) round-trip.
            let sixteen_crabs = "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀";
            let fifteen_crabs = "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀";
            let mut uni_strings = StringRules::new();
            uni_strings
                .insert(AsciiName::try_from_str("crab16").unwrap(), StringConfig {
                    id: u4::with(7),
                    delim: delim_from_str(sixteen_crabs).unwrap(),
                    limit: Limit::BITS_8,
                    multiline: false,
                    newline_unindent: false,
                    escape: None,
                })
                .unwrap();
            uni_strings
                .insert(AsciiName::try_from_str("prefix_quote").unwrap(), StringConfig {
                    id: u4::with(1),
                    delim: delim_from_str("'").unwrap(),
                    limit: Limit::BITS_8,
                    multiline: false,
                    newline_unindent: false,
                    escape: Some(delim_from_str("''").unwrap()),
                })
                .unwrap();
            let uni_cfg = Config {
                name: LangName::try_from_str("crab-lang").unwrap(),
                version: Version::new(1, 0, 0),
                whitespace: WhitespaceConfig::default(),
                strings: uni_strings,
                comments: CommentsConfig::default(),
            };
            let uni_lex = Lexer::new(uni_cfg.clone()).unwrap();
            let uni_dec = Decoder::new(uni_cfg).unwrap();
            let uni_src = concat!(
                "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀 ",
                "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀ok🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀 ",
                "'a'''b'"
            );
            let mut uni_qlex = [0u8; 256];
            let mut uni_restored = [0u8; 256];
            let uq = uni_lex
                .lex(uni_src.as_bytes(), &mut uni_qlex[..], buf)
                .unwrap() as usize;
            let ud = uni_dec
                .decode(&uni_qlex[..uq], &mut uni_restored[..], buf)
                .unwrap() as usize;
            assert_eq!(core::str::from_utf8(&uni_restored[..ud]).unwrap(), uni_src);
            let _ = fifteen_crabs;
        });
    }

    /// Streams `4095` blocks of (`String(1 MiB)` + `Newline(1)`) plus one final
    /// `String` token whose reconstructed output reaches exact `U32MAX` bytes
    /// (`4_294_967_295` B) while keeping `.qlex` input strictly below `U32MAX`,
    /// plus `trailing` wire bytes.
    struct ExactOutputStream<'a> {
        header: [u8; 8],
        pos: u64,
        blocks_end: u64,
        final_hdr: [u8; 4],
        final_end: u64,
        trailing: &'a [u8],
    }

    impl<'a> ExactOutputStream<'a> {
        const BLOCK_WIRE_LEN: u64 = 4 + (MAX_TOKEN_LEN as u64) + 2;
        const BLOCK_OUT_LEN: u64 = 6 + (MAX_TOKEN_LEN as u64) + 1;

        fn new(cfg: &Config, trailing: &'a [u8]) -> Self {
            let mut header = [0u8; 8];
            assert_eq!(write_header(cfg, &mut header), 8);
            let blocks = (u32::MAX as u64) / Self::BLOCK_OUT_LEN; // 4095
            let rem_out = (u32::MAX as u64) - blocks * Self::BLOCK_OUT_LEN; // 1_019_910
            let final_payload = (rem_out - 6) as u32; // 1_019_904 <= MAX_TOKEN_LEN
            let le = final_payload.to_le_bytes();
            let blocks_end = 8 + blocks * Self::BLOCK_WIRE_LEN;
            Self {
                header,
                pos: 0,
                blocks_end,
                final_hdr: [0x50, le[0], le[1], le[2]],
                final_end: blocks_end + 4 + u64::from(final_payload),
                trailing,
            }
        }
    }

    impl Read for ExactOutputStream<'_> {
        fn read(&mut self, dst: &mut [u8]) -> IoResult<usize> {
            if dst.is_empty() {
                return Ok(0);
            }
            if self.pos < 8 {
                let off = self.pos as usize;
                let n = dst.len().min(8 - off);
                dst[..n].copy_from_slice(&self.header[off..off + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            if self.pos < self.blocks_end {
                let rel = (self.pos - 8) % Self::BLOCK_WIRE_LEN;
                if rel < 4 {
                    const SHDR: [u8; 4] = [0x50, 0x00, 0x00, 0x10];
                    let off = rel as usize;
                    let n = dst.len().min(4 - off);
                    dst[..n].copy_from_slice(&SHDR[off..off + n]);
                    self.pos += n as u64;
                    return Ok(n);
                }
                let payload_end = 4 + MAX_TOKEN_LEN as u64;
                if rel < payload_end {
                    let rem = (payload_end - rel) as usize;
                    let n = dst.len().min(rem);
                    dst[..n].fill(b's');
                    self.pos += n as u64;
                    return Ok(n);
                }
                const NL: [u8; 2] = [0x41, 1];
                let off = (rel - payload_end) as usize;
                let n = dst.len().min(2 - off);
                dst[..n].copy_from_slice(&NL[off..off + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            if self.pos < self.blocks_end + 4 {
                let off = (self.pos - self.blocks_end) as usize;
                let n = dst.len().min(4 - off);
                dst[..n].copy_from_slice(&self.final_hdr[off..off + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            if self.pos < self.final_end {
                let rem = (self.final_end - self.pos) as usize;
                let n = dst.len().min(rem);
                dst[..n].fill(b's');
                self.pos += n as u64;
                return Ok(n);
            }
            let trail_off = (self.pos - self.final_end) as usize;
            if trail_off < self.trailing.len() {
                let rem = &self.trailing[trail_off..];
                let n = dst.len().min(rem.len());
                dst[..n].copy_from_slice(&rem[..n]);
                self.pos += n as u64;
                return Ok(n);
            }
            Ok(0)
        }
    }

    /// Streams a valid `.qlex` file whose total `.qlex` length is exact
    /// `U32MAX` bytes (plus `trailing` bytes), using 1 MiB `#` single-line
    /// comments so output stays strictly below `U32MAX`.
    struct ExactInputStream<'a> {
        header: [u8; 8],
        pos: u64,
        blocks_end: u64,
        final_hdr: [u8; 4],
        final_end: u64,
        trailing: &'a [u8],
        expected_out: u64,
    }

    impl<'a> ExactInputStream<'a> {
        const BLOCK_LEN: u64 = 4 + (MAX_TOKEN_LEN as u64) + 2; // 1_048_582
        const BLOCK_OUT: u64 = 1 + (MAX_TOKEN_LEN as u64) + 1; // 1_048_578

        fn new(cfg: &Config, trailing: &'a [u8]) -> Self {
            let mut header = [0u8; 8];
            assert_eq!(write_header(cfg, &mut header), 8);
            let avail = (u32::MAX as u64) - 8;
            let blocks = avail / Self::BLOCK_LEN; // 4095
            let rem = avail % Self::BLOCK_LEN; // 1_023_997
            let final_payload = (rem - 4) as u32;
            let le = final_payload.to_le_bytes();
            Self {
                header,
                pos: 0,
                blocks_end: 8 + blocks * Self::BLOCK_LEN,
                final_hdr: [0x31, le[0], le[1], le[2]],
                final_end: u32::MAX as u64,
                trailing,
                expected_out: blocks * Self::BLOCK_OUT + 1 + u64::from(final_payload),
            }
        }
    }

    impl Read for ExactInputStream<'_> {
        fn read(&mut self, dst: &mut [u8]) -> IoResult<usize> {
            if dst.is_empty() {
                return Ok(0);
            }
            if self.pos < 8 {
                let off = self.pos as usize;
                let n = dst.len().min(8 - off);
                dst[..n].copy_from_slice(&self.header[off..off + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            if self.pos < self.blocks_end {
                let rel = (self.pos - 8) % Self::BLOCK_LEN;
                if rel < 4 {
                    const CHDR: [u8; 4] = [0x31, 0x00, 0x00, 0x10];
                    let off = rel as usize;
                    let n = dst.len().min(4 - off);
                    dst[..n].copy_from_slice(&CHDR[off..off + n]);
                    self.pos += n as u64;
                    return Ok(n);
                }
                let payload_end = 4 + MAX_TOKEN_LEN as u64;
                if rel < payload_end {
                    let rem_in_payload = (payload_end - rel) as usize;
                    let n = dst.len().min(rem_in_payload);
                    dst[..n].fill(b'a');
                    self.pos += n as u64;
                    return Ok(n);
                }
                const NL: [u8; 2] = [0x41, 1];
                let off = (rel - payload_end) as usize;
                let n = dst.len().min(2 - off);
                dst[..n].copy_from_slice(&NL[off..off + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            if self.pos < self.blocks_end + 4 {
                let off = (self.pos - self.blocks_end) as usize;
                let n = dst.len().min(4 - off);
                dst[..n].copy_from_slice(&self.final_hdr[off..off + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            if self.pos < self.final_end {
                let rem = (self.final_end - self.pos) as usize;
                let n = dst.len().min(rem);
                dst[..n].fill(b'z');
                self.pos += n as u64;
                return Ok(n);
            }
            let trail_off = (self.pos - self.final_end) as usize;
            if trail_off < self.trailing.len() {
                let rem = &self.trailing[trail_off..];
                let n = dst.len().min(rem.len());
                dst[..n].copy_from_slice(&rem[..n]);
                self.pos += n as u64;
                return Ok(n);
            }
            Ok(0)
        }
    }

    fn u32max_test_config() -> Config {
        let mut strings = StringRules::new();
        strings
            .insert(AsciiName::try_from_str("s").unwrap(), StringConfig {
                id: u4::with(0),
                delim: delim_from_str("'''").unwrap(),
                limit: Limit::MAX,
                multiline: true,
                newline_unindent: false,
                escape: None,
            })
            .unwrap();
        Config {
            name: LangName::try_from_str("a").unwrap(),
            version: Version::new(1, 0, 0),
            whitespace: WhitespaceConfig::default(),
            strings,
            comments: CommentsConfig {
                singleline: Some(delim_from_str("#").unwrap()),
                doc_singleline: None,
                multiline: None,
                doc_multiline: None,
            },
        }
    }

    #[test]
    fn exact_u32max_output_succeeds() {
        let cfg = u32max_test_config();
        let decoder = Decoder::new(cfg.clone()).unwrap();
        with_token_buf(|buf| {
            let ok_out = decoder
                .decode(ExactOutputStream::new(&cfg, &[]), NullIo, buf)
                .unwrap();
            assert_eq!(ok_out, u64::from(u32::MAX));
        });
    }

    #[test]
    fn u32max_plus_one_output_rejected() {
        let cfg = u32max_test_config();
        let decoder = Decoder::new(cfg.clone()).unwrap();
        with_token_buf(|buf| {
            let err_out = decoder
                .decode(ExactOutputStream::new(&cfg, &[0x41, 1]), NullIo, buf)
                .unwrap_err();
            assert_eq!(
                err_out,
                DecodeStreamError::Io(IoError::from(ConfinedIoError::Oversize {
                    count: U32MAX.saturating_add(1),
                    max: U32MAX,
                }))
            );
        });
    }

    #[test]
    fn exact_u32max_input_succeeds_via_release_probe() {
        let cfg = u32max_test_config();
        let decoder = Decoder::new(cfg.clone()).unwrap();
        with_token_buf(|buf| {
            let exact_in = ExactInputStream::new(&cfg, &[]);
            let expected_exact_out = exact_in.expected_out;
            let written_exact = decoder.decode(exact_in, NullIo, buf).unwrap();
            assert_eq!(written_exact, expected_exact_out);
        });
    }

    #[test]
    fn u32max_plus_one_input_rejected_via_release_probe() {
        let cfg = u32max_test_config();
        let decoder = Decoder::new(cfg.clone()).unwrap();
        with_token_buf(|buf| {
            let err_in = decoder
                .decode(ExactInputStream::new(&cfg, &[0x41]), NullIo, buf)
                .unwrap_err();
            assert_eq!(
                err_in,
                DecodeStreamError::Io(IoError::from(ConfinedIoError::Oversize {
                    count: U32MAX.saturating_add(1),
                    max: U32MAX,
                }))
            );
        });
    }
}
