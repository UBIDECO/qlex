//! Confined `no_std` / `no_alloc` streaming lexical analyzer (`Lexer`).

use amplify::confined::{U16MAX, U8MAX};
use amplify::io::traits::{Read, Write};
use amplify::io::{ConfinedWriter, LargeWriter};
#[cfg(feature = "std")]
use amplify::io::StdIo;
use amplify::num::u4;
use strict_encoding::{StrictEncode, StrictWriter, WriteRaw};

use crate::config::{Config, Limit, StringConfig, WhitespaceConfig, MAX_SENTINEL_CHARS};
use crate::error::{ConfigError, LexError};
use crate::sentinel::{CharPattern, Sentinel, SentinelKind, SentinelTable};
use crate::token::{Comment, Token, Whitespace};
use crate::unicode::{is_punct_char, Utf8StreamReader};
use crate::MAX_TOKEN_LEN;

/// Internal invalid-UTF-8 marker byte (`0xFE`) used by two-pass `newline-unindent` when a line's
/// leading `'\t'` (with zero preceding bytes on that line) expands into `tab_w - indent >= 2`
/// spaces. Valid UTF-8 never contains `0xFE` or `0xFF`.
const UNINDENT_FIRST_TAB_MARKER: u8 = 0xFE;

/// Internal invalid-UTF-8 2-byte marker prefix (`[0xFF, k]`) used by two-pass `newline-unindent`
/// when `>= 2` consumed indentation bytes on a line expand into `k >= 3` spaces.
const UNINDENT_MULTI_WS_MARKER: u8 = 0xFF;

/// Deterministic, confined, single-pass streaming lexer owning its [`Config`] by value.
///
/// `Lexer` reads source streams up to `U32MAX` bytes via [`LargeReader`](amplify::io::LargeReader),
/// resolves prefix-overlapping delimiters via a config-derived `N`-character lookahead window,
/// stages variable-length payloads in the caller-supplied reusable `&mut [u8; 1 << 20]` buffer,
/// enforces mandatory non-splitting token bounds and the no-consecutive-same-tag invariant, and
/// emits strict-encoded `.qlex` output bounded by `U32MAX` bytes via [`StrictWriter<LargeWriter<W>>`].
#[derive(Clone, PartialEq, Eq, Debug, Getters)]
pub struct Lexer {
    /// Validated language configuration owned by this lexer.
    config: Config,
    /// Precompiled `N`-character sentinel lookup table derived from `config`.
    sentinels: SentinelTable,
}

impl Lexer {
    /// Validates `config`, compiles its `N`-character sentinel table, and constructs a [`Lexer`]
    /// owning `config` by value.
    #[inline]
    pub fn new(config: Config) -> Result<Self, ConfigError> {
        let sentinels = SentinelTable::compile(&config)?;
        Ok(Self { config, sentinels })
    }

    /// Consumes this [`Lexer`] and returns the owned [`Config`].
    #[inline]
    pub fn into_config(self) -> Config {
        self.config
    }

    /// Streams UTF-8 source code from `input` and writes a strict-encoded `.qlex` binary stream
    /// (starting with [`QlexHeader`](crate::QlexHeader)) to `output` using the caller-provided
    /// reusable 1 MiB `buf`.
    ///
    /// Flushes `output` on completion and returns the total number of `.qlex` bytes written.
    pub fn lex<R: Read, W: Write>(
        &self,
        input: R,
        output: W,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<u64, LexError> {
        let mut scanner = LookaheadScanner::new(input, self.sentinels.lookahead_chars());
        let mut writer: StrictWriter<LargeWriter<W>> = StrictWriter::with(LargeWriter::new(output));

        // 1. Emit the strict-encoded .qlex header (LangName + Version) at offset 0.
        self.config.header().strict_encode(&mut writer)?;

        let mut last_tag: Option<u8> = None;

        // 2. Classify and emit tokens until clean EOF.
        loop {
            let window = scanner.fill()?;
            if window.is_empty() {
                break;
            }

            if let Some(sentinel) = self.sentinels.match_sentinel(window).copied() {
                match sentinel.kind() {
                    SentinelKind::Space | SentinelKind::Tab => {
                        self.scan_horizontal_whitespace(
                            &mut scanner,
                            &mut writer,
                            &mut last_tag,
                        )?;
                    }
                    SentinelKind::Newline => {
                        self.scan_newlines(&mut scanner, &mut writer, &mut last_tag)?;
                    }
                    SentinelKind::Comment(kind) => {
                        scanner.consume(sentinel.char_len());
                        self.scan_comment(
                            kind,
                            &mut scanner,
                            &mut writer,
                            &mut last_tag,
                            buf,
                        )?;
                    }
                    SentinelKind::String { ty, rule_index } => {
                        scanner.consume(sentinel.char_len());
                        let rule = &self
                            .config
                            .strings
                            .get_index(rule_index.to_u8() as usize)
                            .unwrap_or_else(|| unreachable!())
                            .1;
                        self.scan_string(
                            ty,
                            rule,
                            &mut scanner,
                            &mut writer,
                            &mut last_tag,
                            buf,
                        )?;
                    }
                }
            } else if is_punct_char(window[0]) {
                self.scan_punct(&mut scanner, &mut writer, &mut last_tag, buf)?;
            } else {
                self.scan_ident(&mut scanner, &mut writer, &mut last_tag, buf)?;
            }
        }

        let mut large_writer = writer.unbox();
        large_writer.flush()?;
        Ok(large_writer.count_u32() as u64)
    }

    /// Convenience adapter around [`Self::lex`] accepting arbitrary [`std::io::Read`] and
    /// [`std::io::Write`] streams via [`StdIo`].
    #[cfg(feature = "std")]
    #[inline]
    pub fn lex_std<R: std::io::Read, W: std::io::Write>(
        &self,
        input: R,
        output: W,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<u64, LexError> {
        self.lex(StdIo::new(input), StdIo::new(output), buf)
    }

    fn scan_horizontal_whitespace<R: Read, W: WriteRaw>(
        &self,
        scanner: &mut LookaheadScanner<R>,
        writer: &mut W,
        last_tag: &mut Option<u8>,
    ) -> Result<(), LexError> {
        let tab_cfg = self.config.whitespace.tab;
        if tab_cfg.join {
            let tag = Token::Whitespace(Whitespace::Spaces(1)).tag_byte();
            let tab_spaces = tab_cfg.spaces as usize;
            let mut total_spaces = 0usize;
            loop {
                let window = scanner.fill()?;
                let Some(s) = self.sentinels.match_sentinel(window) else {
                    break;
                };
                match s.kind() {
                    SentinelKind::Space => {
                        let step = s.char_len();
                        scanner.consume(step);
                        total_spaces += 1;
                    }
                    SentinelKind::Tab => {
                        let step = s.char_len();
                        scanner.consume(step);
                        total_spaces += tab_spaces;
                    }
                    _ => break,
                }
                if total_spaces > U8MAX {
                    return Err(LexError::TokenOversize { tag, max: U8MAX });
                }
            }
            emit_token_tag(writer, last_tag, Token::Whitespace(Whitespace::Spaces(total_spaces as u8)))
        } else {
            let first = self
                .sentinels
                .match_sentinel(scanner.fill()?)
                .map(Sentinel::kind)
                .unwrap_or_else(|| unreachable!());
            match first {
                SentinelKind::Space => {
                    let tag = Token::Whitespace(Whitespace::Spaces(1)).tag_byte();
                    let mut count = 0usize;
                    loop {
                        let window = scanner.fill()?;
                        match self.sentinels.match_sentinel(window) {
                            Some(s) if s.kind() == SentinelKind::Space => {
                                let step = s.char_len();
                                scanner.consume(step);
                                count += 1;
                                if count > U8MAX {
                                    return Err(LexError::TokenOversize { tag, max: U8MAX });
                                }
                            }
                            _ => break,
                        }
                    }
                    emit_token_tag(
                        writer,
                        last_tag,
                        Token::Whitespace(Whitespace::Spaces(count as u8)),
                    )
                }
                SentinelKind::Tab => {
                    let tag = Token::Whitespace(Whitespace::Tabs(1)).tag_byte();
                    let mut count = 0usize;
                    loop {
                        let window = scanner.fill()?;
                        match self.sentinels.match_sentinel(window) {
                            Some(s) if s.kind() == SentinelKind::Tab => {
                                let step = s.char_len();
                                scanner.consume(step);
                                count += 1;
                                if count > U8MAX {
                                    return Err(LexError::TokenOversize { tag, max: U8MAX });
                                }
                            }
                            _ => break,
                        }
                    }
                    emit_token_tag(
                        writer,
                        last_tag,
                        Token::Whitespace(Whitespace::Tabs(count as u8)),
                    )
                }
                _ => unreachable!(),
            }
        }
    }

    fn scan_newlines<R: Read, W: WriteRaw>(
        &self,
        scanner: &mut LookaheadScanner<R>,
        writer: &mut W,
        last_tag: &mut Option<u8>,
    ) -> Result<(), LexError> {
        let tag = Token::Whitespace(Whitespace::Newline(1)).tag_byte();
        let mut count = 0usize;
        loop {
            let window = scanner.fill()?;
            match self.sentinels.match_sentinel(window) {
                Some(s) if s.kind() == SentinelKind::Newline => {
                    let step = s.char_len();
                    scanner.consume(step);
                    count += 1;
                    if count > U8MAX {
                        return Err(LexError::TokenOversize { tag, max: U8MAX });
                    }
                }
                _ => break,
            }
        }
        emit_token_tag(
            writer,
            last_tag,
            Token::Whitespace(Whitespace::Newline(count as u8)),
        )
    }

    fn scan_punct<R: Read, W: WriteRaw>(
        &self,
        scanner: &mut LookaheadScanner<R>,
        writer: &mut W,
        last_tag: &mut Option<u8>,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<(), LexError> {
        let tag = Token::TAG_PUNCT;
        let mut char_count = 0usize;
        let byte_len = {
            let mut stage: ConfinedWriter<&mut [u8], 0, MAX_TOKEN_LEN> =
                ConfinedWriter::new(&mut buf[..Token::MAX_PUNCT_BYTES]);
            loop {
                let window = scanner.fill()?;
                if window.is_empty()
                    || self.sentinels.match_sentinel(window).is_some()
                    || !is_punct_char(window[0])
                {
                    break;
                }
                if char_count == Token::MAX_PUNCT_CHARS {
                    return Err(LexError::TokenOversize {
                        tag,
                        max: Token::MAX_PUNCT_CHARS,
                    });
                }
                let ch = window[0];
                scanner.consume(1);
                char_count += 1;
                stage_char(&mut stage, ch, tag, Token::MAX_PUNCT_CHARS)?;
            }
            stage.count()
        };

        emit_token_tag(writer, last_tag, Token::Punct)?;
        writer.write_raw_len::<{ Token::MAX_PUNCT_BYTES }>(byte_len)?;
        writer.write_raw::<{ Token::MAX_PUNCT_BYTES }>(&buf[..byte_len])?;
        Ok(())
    }

    fn scan_ident<R: Read, W: WriteRaw>(
        &self,
        scanner: &mut LookaheadScanner<R>,
        writer: &mut W,
        last_tag: &mut Option<u8>,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<(), LexError> {
        let tag = Token::TAG_IDENT;
        let byte_len = {
            let mut stage: ConfinedWriter<&mut [u8], 0, MAX_TOKEN_LEN> =
                ConfinedWriter::new(&mut buf[..U8MAX]);
            loop {
                let window = scanner.fill()?;
                if window.is_empty()
                    || self.sentinels.match_sentinel(window).is_some()
                    || is_punct_char(window[0])
                {
                    break;
                }
                let ch = window[0];
                scanner.consume(1);
                stage_char(&mut stage, ch, tag, U8MAX)?;
            }
            stage.count()
        };

        emit_token_tag(writer, last_tag, Token::Ident)?;
        writer.write_raw_len::<U8MAX>(byte_len)?;
        writer.write_raw::<U8MAX>(&buf[..byte_len])?;
        Ok(())
    }

    fn scan_comment<R: Read, W: WriteRaw>(
        &self,
        kind: Comment,
        scanner: &mut LookaheadScanner<R>,
        writer: &mut W,
        last_tag: &mut Option<u8>,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<(), LexError> {
        let token = Token::Comment(kind);
        let tag = token.tag_byte();
        let byte_len = {
            let mut stage: ConfinedWriter<&mut [u8], 0, MAX_TOKEN_LEN> =
                ConfinedWriter::new(&mut buf[..]);
            match kind {
                Comment::SingleLine | Comment::DocSingleLine => loop {
                    let window = scanner.fill()?;
                    if window.is_empty() || self.sentinels.match_newline(window).is_some() {
                        break;
                    }
                    let ch = window[0];
                    scanner.consume(1);
                    stage_char(&mut stage, ch, tag, MAX_TOKEN_LEN)?;
                },
                Comment::MultiLine | Comment::DocMultiLine => {
                    let end_pat = self
                        .sentinels
                        .comment_end(kind)
                        .unwrap_or_else(|| unreachable!());
                    loop {
                        let window = scanner.fill()?;
                        if window.is_empty() {
                            return Err(LexError::UnterminatedComment { kind });
                        }
                        if end_pat.matches_prefix(window) {
                            scanner.consume(end_pat.char_len());
                            break;
                        }
                        let ch = window[0];
                        scanner.consume(1);
                        stage_char(&mut stage, ch, tag, MAX_TOKEN_LEN)?;
                    }
                }
            }
            stage.count()
        };

        emit_token_tag(writer, last_tag, token)?;
        writer.write_raw_len::<MAX_TOKEN_LEN>(byte_len)?;
        writer.write_raw::<MAX_TOKEN_LEN>(&buf[..byte_len])?;
        Ok(())
    }

    fn scan_string<R: Read, W: WriteRaw>(
        &self,
        ty: u4,
        rule: &StringConfig,
        scanner: &mut LookaheadScanner<R>,
        writer: &mut W,
        last_tag: &mut Option<u8>,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<(), LexError> {
        let token = Token::String { ty };
        let tag = token.tag_byte();
        let max_bytes = rule.limit.as_usize();
        let delim_pat = self
            .sentinels
            .string_delim(ty)
            .unwrap_or_else(|| unreachable!());
        let esc_pat = self.sentinels.string_escape(ty);

        let raw_len = {
            let mut stage: ConfinedWriter<&mut [u8], 0, MAX_TOKEN_LEN> =
                ConfinedWriter::new(&mut buf[..max_bytes]);
            loop {
                let window = scanner.fill()?;
                if window.is_empty() {
                    return Err(LexError::UnterminatedString { ty });
                }

                // Resolve prefix precedence between closing delimiter and escape prefix if one is
                // longer than the other; when equal length, `SentinelTable::compile` guarantees
                // `esc_pat != delim_pat`.
                if let Some(esc) = esc_pat
                    && esc.matches_prefix(window)
                    && (esc.char_len() >= delim_pat.char_len()
                        || !delim_pat.matches_prefix(window))
                {
                    stage_pattern(&mut stage, esc, tag, max_bytes)?;
                    scanner.consume(esc.char_len());

                    let after = scanner.fill()?;
                    if after.is_empty() {
                        return Err(LexError::UnterminatedString { ty });
                    }
                    if !rule.multiline && self.sentinels.match_newline(after).is_some() {
                        return Err(LexError::NewlineInSingleLineString { ty });
                    }
                    let escaped = after[0];
                    scanner.consume(1);
                    stage_char(&mut stage, escaped, tag, max_bytes)?;
                    continue;
                }

                if delim_pat.matches_prefix(window) {
                    scanner.consume(delim_pat.char_len());
                    break;
                }

                if let Some(nl) = self.sentinels.match_newline(window).copied() {
                    if !rule.multiline {
                        return Err(LexError::NewlineInSingleLineString { ty });
                    }
                    stage_pattern(&mut stage, &nl, tag, max_bytes)?;
                    scanner.consume(nl.char_len());
                    continue;
                }

                let ch = window[0];
                scanner.consume(1);
                stage_char(&mut stage, ch, tag, max_bytes)?;
            }
            stage.count()
        };

        let final_len = if rule.newline_unindent {
            unindent_in_place(
                buf,
                raw_len,
                max_bytes,
                self.config.whitespace.tab.spaces,
                &self.config.whitespace,
                tag,
            )?
        } else {
            raw_len
        };

        emit_token_tag(writer, last_tag, token)?;
        emit_string_payload(writer, rule.limit, &buf[..final_len])?;
        Ok(())
    }
}

impl TryFrom<Config> for Lexer {
    type Error = ConfigError;

    #[inline]
    fn try_from(config: Config) -> Result<Self, Self::Error> {
        Self::new(config)
    }
}

/// Fixed-capacity `N`-character Unicode scalar lookahead window (`1 <= N <= 16`) over
/// [`Utf8StreamReader<R>`].
struct LookaheadScanner<R> {
    stream: Utf8StreamReader<R>,
    window: [char; MAX_SENTINEL_CHARS],
    window_len: usize,
    lookahead: usize,
    eof: bool,
}

impl<R: Read> LookaheadScanner<R> {
    #[inline]
    const fn new(input: R, lookahead: usize) -> Self {
        Self {
            stream: Utf8StreamReader::new(input),
            window: ['\0'; MAX_SENTINEL_CHARS],
            window_len: 0,
            lookahead,
            eof: false,
        }
    }

    #[inline]
    fn fill(&mut self) -> Result<&[char], LexError> {
        while self.window_len < self.lookahead && !self.eof {
            match self.stream.next_char()? {
                Some(ch) => {
                    self.window[self.window_len] = ch;
                    self.window_len += 1;
                }
                None => {
                    self.eof = true;
                }
            }
        }
        Ok(&self.window[..self.window_len])
    }

    #[inline]
    fn consume(&mut self, count: usize) {
        debug_assert!(count <= self.window_len);
        if count < self.window_len {
            self.window.copy_within(count..self.window_len, 0);
        }
        self.window_len -= count;
    }
}

/// Verifies the no-consecutive-same-tag invariant and writes `token` (`1` byte, or `2` bytes for
/// `Token::Whitespace`) into `writer`.
#[inline]
fn emit_token_tag<W: WriteRaw>(
    writer: &mut W,
    last_tag: &mut Option<u8>,
    token: Token,
) -> Result<(), LexError> {
    let tag = token.tag_byte();
    if *last_tag == Some(tag) {
        return Err(LexError::ConsecutiveSameToken { tag });
    }
    *last_tag = Some(tag);
    token.strict_encode(writer)?;
    Ok(())
}

/// Writes the canonical `u8`, `u16` LE, or `u24` LE length prefix selected by `limit` followed by
/// `payload` bytes.
#[inline]
fn emit_string_payload<W: WriteRaw>(
    writer: &mut W,
    limit: Limit,
    payload: &[u8],
) -> Result<(), LexError> {
    let len = payload.len();
    match limit.len_prefix_bytes() {
        1 => {
            writer.write_raw_len::<U8MAX>(len)?;
            writer.write_raw::<U8MAX>(payload)?;
        }
        2 => {
            writer.write_raw_len::<U16MAX>(len)?;
            writer.write_raw::<U16MAX>(payload)?;
        }
        3 => {
            writer.write_raw_len::<MAX_TOKEN_LEN>(len)?;
            writer.write_raw::<MAX_TOKEN_LEN>(payload)?;
        }
        _ => unreachable!(),
    }
    Ok(())
}

/// Appends the UTF-8 encoding of `ch` into `stage`, mapping buffer exhaustion to
/// [`LexError::TokenOversize`].
#[inline]
fn stage_char(
    stage: &mut ConfinedWriter<&mut [u8], 0, MAX_TOKEN_LEN>,
    ch: char,
    tag: u8,
    max: usize,
) -> Result<(), LexError> {
    let mut utf8 = [0u8; 4];
    let bytes = ch.encode_utf8(&mut utf8).as_bytes();
    stage
        .write_all(bytes)
        .map_err(|_| LexError::TokenOversize { tag, max })
}

/// Appends all characters of `pat` into `stage`, mapping buffer exhaustion to
/// [`LexError::TokenOversize`].
#[inline]
fn stage_pattern(
    stage: &mut ConfinedWriter<&mut [u8], 0, MAX_TOKEN_LEN>,
    pat: &CharPattern,
    tag: u8,
    max: usize,
) -> Result<(), LexError> {
    for &ch in pat.chars() {
        stage_char(stage, ch, tag, max)?;
    }
    Ok(())
}

/// Matches the longest enabled line-ending sequence at the start of `bytes` (`"\n\r"`, `"\r\n"`,
/// `"\n"`, or `"\r"`).
#[inline]
fn match_newline_bytes(bytes: &[u8], ws: &WhitespaceConfig) -> Option<usize> {
    if bytes.len() >= 2 {
        if ws.lfcr && bytes[0] == b'\n' && bytes[1] == b'\r' {
            return Some(2);
        }
        if ws.crlf && bytes[0] == b'\r' && bytes[1] == b'\n' {
            return Some(2);
        }
    }
    if !bytes.is_empty() {
        if ws.lf && bytes[0] == b'\n' {
            return Some(1);
        }
        if ws.cr && bytes[0] == b'\r' {
            return Some(1);
        }
    }
    None
}

/// Advances to the end of the current line (returning `Some(offset_after_newline)` or `None` at
/// `end`).
#[inline]
fn next_line_start(bytes: &[u8], from: usize, ws: &WhitespaceConfig) -> Option<usize> {
    let mut p = from;
    while p < bytes.len() {
        if let Some(nl_len) = match_newline_bytes(&bytes[p..], ws) {
            return Some(p + nl_len);
        }
        p += 1;
    }
    None
}

/// Strips the minimum common leading horizontal indentation (`' '` = 1 column, `'\t'` =
/// `tab_spaces` columns) across non-blank lines following the first enabled newline in
/// `buf[..raw_len]` without heap allocation.
fn unindent_in_place(
    buf: &mut [u8; MAX_TOKEN_LEN],
    raw_len: usize,
    max_bytes: usize,
    tab_spaces: u8,
    ws: &WhitespaceConfig,
    tag: u8,
) -> Result<usize, LexError> {
    let src = &buf[..raw_len];
    let Some(first_after_nl) = next_line_start(src, 0, ws) else {
        return Ok(raw_len);
    };

    let tab_w = tab_spaces as usize;
    let mut min_indent: Option<usize> = None;
    let mut line_start = first_after_nl;

    loop {
        let mut cols = 0usize;
        let mut p = line_start;
        while p < raw_len {
            match src[p] {
                b' ' => {
                    cols += 1;
                    p += 1;
                }
                b'\t' => {
                    cols += tab_w;
                    p += 1;
                }
                _ => break,
            }
        }
        // Only lines with non-indentation content contribute to `min_indent`; blank or
        // trailing-delimiter whitespace-only lines do not force `min_indent` to 0.
        if p < raw_len && match_newline_bytes(&src[p..], ws).is_none() {
            min_indent = Some(match min_indent {
                Some(cur) if cur <= cols => cur,
                _ => cols,
            });
        }
        match next_line_start(src, p, ws) {
            Some(next) => line_start = next,
            None => break,
        }
    }

    let Some(indent) = min_indent else {
        return Ok(raw_len);
    };
    if indent == 0 {
        return Ok(raw_len);
    }

    // Pass A: strip whole indentation bytes in-place (`write <= read` everywhere). If a straddling
    // `'\t'` requires more replacement `' '` bytes than the indentation bytes consumed on that
    // line, emit a 1- or 2-byte non-UTF-8 marker (`0xFE` or `[0xFF, k]`) and expand in Pass B.
    let mut write = first_after_nl;
    let mut deferred_extra = 0usize;
    let mut needs_pass_b = false;
    let mut cur_line = first_after_nl;

    loop {
        let mut rem = indent;
        let mut p = cur_line;
        let mut extra_spaces = 0usize;
        while rem > 0 && p < raw_len {
            match buf[p] {
                b' ' => {
                    rem -= 1;
                    p += 1;
                }
                b'\t' => {
                    if tab_w <= rem {
                        rem -= tab_w;
                        p += 1;
                    } else {
                        extra_spaces = tab_w - rem;
                        rem = 0;
                        p += 1;
                    }
                }
                _ => break,
            }
        }
        let consumed = p - cur_line;
        let line_end = next_line_start(&buf[..raw_len], p, ws).unwrap_or(raw_len);

        if extra_spaces <= consumed {
            if extra_spaces > 0 {
                buf[write..write + extra_spaces].fill(b' ');
                write += extra_spaces;
            }
        } else {
            needs_pass_b = true;
            if consumed == 1 {
                // `consumed == 1` means the very first byte of the line was `'\t'`, so
                // `extra_spaces == tab_w - indent >= 2`.
                buf[write] = UNINDENT_FIRST_TAB_MARKER;
                write += 1;
                deferred_extra += extra_spaces - 1;
            } else {
                // `consumed >= 2` and `extra_spaces > consumed` implies `3 <= extra_spaces <= 254`.
                buf[write] = UNINDENT_MULTI_WS_MARKER;
                buf[write + 1] = extra_spaces as u8;
                write += 2;
                deferred_extra += extra_spaces - 2;
            }
        }

        let rest_len = line_end - p;
        if rest_len > 0 {
            if write != p {
                buf.copy_within(p..line_end, write);
            }
            write += rest_len;
        }

        if line_end >= raw_len {
            break;
        }
        cur_line = line_end;
    }

    let mid_len = write;
    let final_len = mid_len
        .checked_add(deferred_extra)
        .filter(|&len| len <= max_bytes)
        .ok_or(LexError::TokenOversize {
            tag,
            max: max_bytes,
        })?;

    if !needs_pass_b {
        return Ok(final_len);
    }

    // Pass B: shift `buf[..mid_len]` to the end of `buf` (`MAX_TOKEN_LEN - mid_len..MAX_TOKEN_LEN`)
    // and expand markers forward into `0..final_len`. Because every remaining step strictly
    // expands or preserves byte length and `final_len <= max_bytes <= MAX_TOKEN_LEN`, `w <= r`
    // holds at every byte.
    let tail_start = MAX_TOKEN_LEN - mid_len;
    if tail_start > 0 {
        buf.copy_within(0..mid_len, tail_start);
    }
    let mut r = tail_start;
    let mut w = 0usize;
    while r < MAX_TOKEN_LEN {
        let b = buf[r];
        if b == UNINDENT_FIRST_TAB_MARKER {
            // Only this marker guarantees the indent ends inside the first tab.
            let first_tab_spaces = tab_w - indent;
            buf[w..w + first_tab_spaces].fill(b' ');
            w += first_tab_spaces;
            r += 1;
        } else if b == UNINDENT_MULTI_WS_MARKER {
            let k = buf[r + 1] as usize;
            buf[w..w + k].fill(b' ');
            w += k;
            r += 2;
        } else {
            buf[w] = b;
            w += 1;
            r += 1;
        }
    }
    debug_assert_eq!(w, final_len);
    Ok(final_len)
}

#[cfg(test)]
mod tests {
    use amplify::confined::{U16MAX, U32MAX, U8MAX};
    use amplify::io::traits::Read;
    use amplify::io::{ConfinedIoError, IoResult};
    use amplify::num::u4;
    use strict_encoding::{ReadRaw, StrictDecode, StrictReader};

    use super::Lexer;
    use crate::config::tests::build_parseltongue_config;
    use crate::config::{
        delim_from_str, CommentsConfig, Config, DelimPair, Limit, StringConfig, StringRules,
        TabConfig, WhitespaceConfig,
    };
    use crate::error::{ConfigError, LexError};
    use crate::header::{AsciiName, LangName, QlexHeader, Version};
    use crate::token::{Comment, Token, Whitespace};
    use crate::{TokenBuf, MAX_TOKEN_LEN};

    /// Runs `f` with a reusable `&mut TokenBuf` (`[u8; 1 << 20]`): heap-allocated when `alloc` is
    /// enabled (avoiding stack pressure across parallel test threads) and stack-backed in pure
    /// `no_std` + `no_alloc` builds.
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

    /// Decoded token entry borrowing payload slices directly from the `.qlex` byte buffer for
    /// zero-allocation test assertions.
    #[derive(Copy, Clone, PartialEq, Eq, Debug)]
    struct DecodedItem<'a> {
        token: Token,
        payload: &'a [u8],
    }

    impl<'a> DecodedItem<'a> {
        const fn ws(ws: Whitespace) -> Self {
            Self {
                token: Token::Whitespace(ws),
                payload: &[],
            }
        }

        const fn ident(s: &'a str) -> Self {
            Self {
                token: Token::Ident,
                payload: s.as_bytes(),
            }
        }

        const fn punct(s: &'a str) -> Self {
            Self {
                token: Token::Punct,
                payload: s.as_bytes(),
            }
        }

        const fn comment(kind: Comment, s: &'a str) -> Self {
            Self {
                token: Token::Comment(kind),
                payload: s.as_bytes(),
            }
        }

        const fn string(ty: u8, s: &'a str) -> Self {
            Self {
                token: Token::String { ty: u4::with(ty) },
                payload: s.as_bytes(),
            }
        }
    }

    /// Parses a `.qlex` byte slice into `(QlexHeader, items, count)` without heap allocation.
    fn parse_qlex<'a, const CAP: usize>(
        config: &Config,
        qlex: &'a [u8],
    ) -> (QlexHeader, [DecodedItem<'a>; CAP], usize) {
        let mut out_items = [DecodedItem::ws(Whitespace::Spaces(1)); CAP];
        let mut reader = StrictReader::in_memory::<{ U32MAX }>(qlex);
        let header = QlexHeader::strict_decode(&mut reader).unwrap();
        let mut cursor_pos = qlex.len() - reader.into_cursor().remaining_slice().len();

        let mut count = 0usize;
        while cursor_pos < qlex.len() {
            let rem = &qlex[cursor_pos..];
            let mut r = StrictReader::in_memory::<{ U32MAX }>(rem);
            let token = Token::strict_decode(&mut r).unwrap();
            let payload_len = match token {
                Token::Whitespace(_) => 0,
                Token::Ident => r.read_raw_len::<U8MAX>().unwrap(),
                Token::Punct => r.read_raw_len::<{ Token::MAX_PUNCT_BYTES }>().unwrap(),
                Token::Comment(_) => r.read_raw_len::<MAX_TOKEN_LEN>().unwrap(),
                Token::String { ty } => {
                    let rule = &config.strings.get_by_id(ty).unwrap().1;
                    match rule.limit.len_prefix_bytes() {
                        1 => r.read_raw_len::<U8MAX>().unwrap(),
                        2 => r.read_raw_len::<U16MAX>().unwrap(),
                        3 => r.read_raw_len::<MAX_TOKEN_LEN>().unwrap(),
                        _ => unreachable!(),
                    }
                }
            };
            let after_prefix = rem.len() - r.into_cursor().remaining_slice().len();
            let payload_start = cursor_pos + after_prefix;
            let payload_end = payload_start + payload_len;
            out_items[count] = DecodedItem {
                token,
                payload: &qlex[payload_start..payload_end],
            };
            count += 1;
            cursor_pos = payload_end;
        }
        (header, out_items, count)
    }

    /// Streaming reader yielding `step` bytes at a time from an in-memory slice.
    struct StepReader<'a> {
        src: &'a [u8],
        step: usize,
    }

    impl Read for StepReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
            if self.src.is_empty() || buf.is_empty() {
                return Ok(0);
            }
            let n = buf.len().min(self.step).min(self.src.len());
            buf[..n].copy_from_slice(&self.src[..n]);
            self.src = &self.src[n..];
            Ok(n)
        }
    }

    /// Synthetic `Read` repeating `byte` `total` times without allocating memory.
    struct RepeatBytes {
        prefix: &'static [u8],
        byte: u8,
        repeat_rem: usize,
        suffix: &'static [u8],
    }

    impl RepeatBytes {
        const fn new(prefix: &'static [u8], byte: u8, repeat: usize, suffix: &'static [u8]) -> Self {
            Self {
                prefix,
                byte,
                repeat_rem: repeat,
                suffix,
            }
        }
    }

    impl Read for RepeatBytes {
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
                buf[..n].fill(self.byte);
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
    fn lexer_owns_config_by_value_and_validates_on_construction() {
        let cfg = build_parseltongue_config();
        let lexer = Lexer::try_from(cfg.clone()).unwrap();
        assert_eq!(lexer.config(), &cfg);
        assert_eq!(lexer.sentinels().lookahead_chars(), 3);
        assert_eq!(lexer.into_config(), cfg);

        let mut bad_cfg = build_parseltongue_config();
        bad_cfg.whitespace.tab = TabConfig::new(0, true);
        assert_eq!(Lexer::new(bad_cfg), Err(ConfigError::ZeroTabSpaces));
    }

    #[test]
    fn exact_wire_bytes_for_header_and_all_token_kinds() {
        let cfg = build_parseltongue_config();
        let lexer = Lexer::new(cfg.clone()).unwrap();

        with_token_buf(|buf| {
            // Empty source emits only the 19-byte ParselTongue header.
            let mut empty_out = [0u8; 32];
            let n = lexer.lex(&b""[..], &mut empty_out[..], buf).unwrap() as usize;
            assert_eq!(
                &empty_out[..n],
                &[
                    12, b'P', b'a', b'r', b's', b'e', b'l', b'T', b'o', b'n', b'g', b'u', b'e',
                    1, 0, 0, 0, 0, 0,
                ]
            );

            // Exact wire check: `fn` + ` ` + `=` + `'x'` + `"y"` + `{-c-}` + `\n`
            let src = b"fn ='x'\"y\"{-c-}\n";
            let mut out = [0u8; 128];
            let written = lexer.lex(&src[..], &mut out[..], buf).unwrap() as usize;

            let expected: &[u8] = &[
                // Header: "ParselTongue" 1.0.0 (19 bytes)
                12, b'P', b'a', b'r', b's', b'e', b'l', b'T', b'o', b'n', b'g', b'u', b'e',
                1, 0, 0, 0, 0, 0,
                // Ident "fn" -> 0x10, u8 len 2, "fn"
                0x10, 2, b'f', b'n',
                // Whitespace::Spaces(1) -> [0x42, 1]
                0x42, 1,
                // Punct "=" -> 0x20, u8 len 1, "="
                0x20, 1, b'=',
                // String { ty: 0 } ('single', 8bit -> u8 len 1) -> 0x50, 1, "x"
                0x50, 1, b'x',
                // String { ty: 1 } ('double', 16bit -> u16 LE len 1) -> 0x51, 1, 0, "y"
                0x51, 1, 0, b'y',
                // Comment::MultiLine -> 0x32, u24 LE len 1, "c"
                0x32, 1, 0, 0, b'c',
                // Whitespace::Newline(1) -> [0x41, 1]
                0x41, 1,
            ];
            assert_eq!(&out[..written], expected);
        });
    }

    #[test]
    fn parseltongue_sentinels_comments_strings_unicode_and_chunked_reads() {
        let cfg = build_parseltongue_config();
        let lexer = Lexer::new(cfg.clone()).unwrap();

        let src = concat!(
            "--- doc line\n",
            "-- regular line\n\r",
            "{-- doc block --} {- block -}\n",
            "let _λ1 = 'a\\'b' + \"c\\\"d\\\\\" + `raw\\`bt` + \"\"\"triple \\\"\"\" end\"\"\"\n",
            "foo--inline\n",
            "a+-{--adj--}b x\"str\"y '' \"\" \"\"\"\"\"\" {- -} --"
        );

        with_token_buf(|buf| {
            let mut out_full = [0u8; 512];
            let len_full = lexer
                .lex(src.as_bytes(), &mut out_full[..], buf)
                .unwrap() as usize;

            // 1-byte-at-a-time streaming must produce byte-for-byte identical .qlex output.
            let mut out_step1 = [0u8; 512];
            let len_step1 = lexer
                .lex(
                    StepReader {
                        src: src.as_bytes(),
                        step: 1,
                    },
                    &mut out_step1[..],
                    buf,
                )
                .unwrap() as usize;
            assert_eq!(&out_step1[..len_step1], &out_full[..len_full]);

            #[cfg(feature = "std")]
            {
                let mut std_vec = std::vec::Vec::new();
                let len_std = lexer
                    .lex_std(std::io::Cursor::new(src.as_bytes()), &mut std_vec, buf)
                    .unwrap() as usize;
                assert_eq!(len_std, len_full);
                assert_eq!(std_vec.as_slice(), &out_full[..len_full]);
            }

            let (hdr, items, count) = parse_qlex::<64>(&cfg, &out_full[..len_full]);
            assert_eq!(hdr, cfg.header());

            let expected = [
                DecodedItem::comment(Comment::DocSingleLine, " doc line"),
                DecodedItem::ws(Whitespace::Newline(1)),
                DecodedItem::comment(Comment::SingleLine, " regular line"),
                DecodedItem::ws(Whitespace::Newline(1)), // `\n\r` coalesced as 1 lfcr newline
                DecodedItem::comment(Comment::DocMultiLine, " doc block "),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::comment(Comment::MultiLine, " block "),
                DecodedItem::ws(Whitespace::Newline(1)),
                DecodedItem::ident("let"),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::ident("_λ1"),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::punct("="),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::string(0, "a\\'b"),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::punct("+"),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::string(1, "c\\\"d\\\\"),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::punct("+"),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::string(3, "raw\\`bt"),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::punct("+"),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::string(2, "triple \\\"\"\" end"),
                DecodedItem::ws(Whitespace::Newline(1)),
                // `foo--inline\n`
                DecodedItem::ident("foo"),
                DecodedItem::comment(Comment::SingleLine, "inline"),
                DecodedItem::ws(Whitespace::Newline(1)),
                // `a+-{--adj--}b x"str"y '' "" """""" {- -} --`
                DecodedItem::ident("a"),
                DecodedItem::punct("+-"),
                DecodedItem::comment(Comment::DocMultiLine, "adj"),
                DecodedItem::ident("b"),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::ident("x"),
                DecodedItem::string(1, "str"),
                DecodedItem::ident("y"),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::string(0, ""),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::string(1, ""),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::string(2, ""),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::comment(Comment::MultiLine, " "),
                DecodedItem::ws(Whitespace::Spaces(1)),
                DecodedItem::comment(Comment::SingleLine, ""),
            ];
            assert_eq!(&items[..count], &expected[..]);
        });
    }

    #[test]
    fn tab_join_true_vs_false_and_newline_coalescing() {
        with_token_buf(|buf| {
            // 1. tab.join == true, spaces == 4: "  \t " -> Spaces(7), zero Tabs tokens.
            let cfg_join = build_parseltongue_config();
            let lex_join = Lexer::new(cfg_join.clone()).unwrap();
            let mut out = [0u8; 64];
            let n = lex_join.lex(&b"  \t "[..], &mut out[..], buf).unwrap() as usize;
            let (_, items, count) = parse_qlex::<8>(&cfg_join, &out[..n]);
            assert_eq!(&items[..count], &[DecodedItem::ws(Whitespace::Spaces(7))]);

            // 2. tab.join == false, spaces == 4: "  \t\t " -> Spaces(2), Tabs(2), Spaces(1).
            let mut cfg_nojoin = build_parseltongue_config();
            cfg_nojoin.whitespace.tab = TabConfig::new(4, false);
            let lex_nojoin = Lexer::new(cfg_nojoin.clone()).unwrap();
            let n2 = lex_nojoin
                .lex(&b"  \t\t "[..], &mut out[..], buf)
                .unwrap() as usize;
            let (_, items2, count2) = parse_qlex::<8>(&cfg_nojoin, &out[..n2]);
            assert_eq!(
                &items2[..count2],
                &[
                    DecodedItem::ws(Whitespace::Spaces(2)),
                    DecodedItem::ws(Whitespace::Tabs(2)),
                    DecodedItem::ws(Whitespace::Spaces(1)),
                ]
            );

            // 3. Newline coalescing: "\n\r" (1 lfcr) + "\r" (1 cr) + "\n" (1 lf) = Newline(3)
            let n3 = lex_join
                .lex(&b"\n\r\r\n"[..], &mut out[..], buf)
                .unwrap() as usize;
            let (_, items3, count3) = parse_qlex::<8>(&cfg_join, &out[..n3]);
            assert_eq!(&items3[..count3], &[DecodedItem::ws(Whitespace::Newline(3))]);

            // With crlf = true and lfcr = false: "\r\n\r\n" = Newline(2)
            let mut cfg_crlf = build_parseltongue_config();
            cfg_crlf.whitespace.lfcr = false;
            cfg_crlf.whitespace.crlf = true;
            let lex_crlf = Lexer::new(cfg_crlf.clone()).unwrap();
            let n4 = lex_crlf
                .lex(&b"\r\n\r\n"[..], &mut out[..], buf)
                .unwrap() as usize;
            let (_, items4, count4) = parse_qlex::<8>(&cfg_crlf, &out[..n4]);
            assert_eq!(&items4[..count4], &[DecodedItem::ws(Whitespace::Newline(2))]);
        });
    }

    #[test]
    fn newline_unindent_strips_common_indent_and_handles_tabs_and_lfcr() {
        let mut cfg = build_parseltongue_config();
        // Add an extra small-limit unindented string rule to test straddling-tab Pass B and limit
        // enforcement after unindent.
        cfg.strings
            .insert(
                AsciiName::try_from_str("small_unindent").unwrap(),
                StringConfig {
                    id: u4::with(4),
                    delim: delim_from_str("'''").unwrap(),
                    limit: Limit::try_from_u32(64).unwrap(),
                    multiline: true,
                    newline_unindent: true,
                    escape: Some(delim_from_str("\\").unwrap()),
                },
            )
            .unwrap();
        let lexer = Lexer::new(cfg.clone()).unwrap();

        with_token_buf(|buf| {
            let mut out = [0u8; 256];

            // Case 1: Standard multiline block with blank middle line and indented closing `"""`
            let src1 = "\"\"\"\n    alpha\n        beta\n\n    gamma\n    \"\"\"";
            let n1 = lexer.lex(src1.as_bytes(), &mut out[..], buf).unwrap() as usize;
            let (_, items1, c1) = parse_qlex::<4>(&cfg, &out[..n1]);
            assert_eq!(
                &items1[..c1],
                &[DecodedItem::string(2, "\nalpha\n    beta\n\ngamma\n")]
            );

            // Case 2: Non-empty first line preserved verbatim; `\n\r` line endings respected
            let src2 = "\"\"\"header\n\r    line1\n\r      line2\"\"\"";
            let n2 = lexer.lex(src2.as_bytes(), &mut out[..], buf).unwrap() as usize;
            let (_, items2, c2) = parse_qlex::<4>(&cfg, &out[..n2]);
            assert_eq!(
                &items2[..c2],
                &[DecodedItem::string(2, "header\n\rline1\n\r  line2")]
            );

            // Case 3: Mixed spaces and straddling tabs (`tab.spaces = 4`):
            // Line 1: "  a" (2 cols) -> "a" (shrinks by 2 bytes)
            // Line 2: "\tb" (4 cols, 1-byte '\t' straddles min_indent=2) -> "  b" (expands 1 -> 2 bytes via 0xFE!)
            // Line 3: " \tc" (5 cols, 2 bytes " \t" straddle min_indent=2 -> 3 spaces via [0xFF, 3]!)
            let src3 = "'''\n  a\n\tb\n \tc'''";
            let n3 = lexer.lex(src3.as_bytes(), &mut out[..], buf).unwrap() as usize;
            let (_, items3, c3) = parse_qlex::<4>(&cfg, &out[..n3]);
            assert_eq!(&items3[..c3], &[DecodedItem::string(4, "\na\n  b\n   c")]);

            // A five-column indent straddles the second tab, never the first.
            let deep = "'''\n     a\n\t\tb'''";
            let n = lexer.lex(deep.as_bytes(), &mut out[..], buf).unwrap() as usize;
            let (_, items, count) = parse_qlex::<4>(&cfg, &out[..n]);
            assert_eq!(&items[..count], &[DecodedItem::string(4, "\na\n   b")]);

            // Case 4: Multi-byte UTF-8 and escaped delimiter sequences inside newline-unindent
            let src4 = "\"\"\"\n    λ = \\\"\"\"\n      🦀漢\"\"\"";
            let n4 = lexer.lex(src4.as_bytes(), &mut out[..], buf).unwrap() as usize;
            let (_, items4, c4) = parse_qlex::<4>(&cfg, &out[..n4]);
            assert_eq!(
                &items4[..c4],
                &[DecodedItem::string(2, "\nλ = \\\"\"\"\n  🦀漢")]
            );
        });

        // Case 5: Post-unindent straddling-tab expansion exceeding `rule.limit` fails with TokenOversize!
        let mut tight_strings = StringRules::new();
        tight_strings
            .insert(
                AsciiName::try_from_str("tight").unwrap(),
                StringConfig {
                    id: u4::with(0),
                    delim: delim_from_str("'''").unwrap(),
                    limit: Limit::try_from_u32(10).unwrap(),
                    multiline: true,
                    newline_unindent: true,
                    escape: None,
                },
            )
            .unwrap();
        let tight_cfg = Config {
            name: LangName::try_from_str("tight").unwrap(),
            version: Version::new(1, 0, 0),
            whitespace: WhitespaceConfig {
                cr: false,
                lf: true,
                lfcr: false,
                crlf: false,
                tab: TabConfig::new(8, false),
            },
            strings: tight_strings,
            comments: CommentsConfig::default(),
        };
        let tight_lexer = Lexer::new(tight_cfg).unwrap();
        with_token_buf(|buf| {
            let mut out = [0u8; 64];
            // Raw payload is 9 bytes <= 10 ("\n a\n\tb\n\tc"), but unindenting by 1 col expands
            // each '\t' (8 cols) into 7 spaces -> 20 bytes > 10!
            assert_eq!(
                tight_lexer.lex(&b"'''\n a\n\tb\n\tc'''"[..], &mut out[..], buf),
                Err(LexError::TokenOversize { tag: 0x50, max: 10 })
            );
        });
    }

    #[test]
    fn sixteen_char_unicode_sentinel_lookahead_stops_punct_exactly() {
        let sixteen_crabs = "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀";
        let fifteen_crabs = "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀";
        let mut strings = StringRules::new();
        strings
            .insert(
                AsciiName::try_from_str("crab16").unwrap(),
                StringConfig {
                    id: u4::with(7),
                    delim: delim_from_str(sixteen_crabs).unwrap(),
                    limit: Limit::BITS_8,
                    multiline: false,
                    newline_unindent: false,
                    escape: None,
                },
            )
            .unwrap();
        let cfg = Config {
            name: LangName::try_from_str("crab-lang").unwrap(),
            version: Version::new(1, 0, 0),
            whitespace: WhitespaceConfig::default(),
            strings,
            comments: CommentsConfig::default(),
        };
        let lexer = Lexer::new(cfg.clone()).unwrap();
        assert_eq!(lexer.sentinels().lookahead_chars(), 16);

        let src = concat!(
            "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀 ",
            "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀ok🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀"
        );
        with_token_buf(|buf| {
            let mut out = [0u8; 256];
            let n = lexer.lex(src.as_bytes(), &mut out[..], buf).unwrap() as usize;
            let (_, items, count) = parse_qlex::<8>(&cfg, &out[..n]);
            assert_eq!(
                &items[..count],
                &[
                    DecodedItem::punct(fifteen_crabs),
                    DecodedItem::ws(Whitespace::Spaces(1)),
                    DecodedItem::string(7, "ok"),
                ]
            );
        });
    }

    #[cfg(feature = "cli")]
    #[test]
    fn root_parseltongue_toml_file_loads_into_lexer_and_lexes_program() {
        let cfg: Config = toml::from_str(include_str!("../parseltongue.toml")).unwrap();
        let lexer = Lexer::new(cfg.clone()).unwrap();

        let program = concat!(
            "--- Module docs\n",
            "def greet(name) =\n",
            "\t-- join tab (4) + 2 spaces = 6 spaces\n",
            "  \t\"\"\"\n",
            "    Hello, \\\"world\\\"!\n",
            "    \"\"\"\n"
        );

        with_token_buf(|buf| {
            let mut out = [0u8; 512];
            let n = lexer
                .lex(program.as_bytes(), &mut out[..], buf)
                .unwrap() as usize;
            let (hdr, items, count) = parse_qlex::<32>(&cfg, &out[..n]);
            assert_eq!(hdr.name.as_str(), "ParselTongue");
            assert_eq!(hdr.version, Version::new(1, 0, 0));
            assert_eq!(
                &items[..count],
                &[
                    DecodedItem::comment(Comment::DocSingleLine, " Module docs"),
                    DecodedItem::ws(Whitespace::Newline(1)),
                    DecodedItem::ident("def"),
                    DecodedItem::ws(Whitespace::Spaces(1)),
                    DecodedItem::ident("greet"),
                    DecodedItem::punct("("),
                    DecodedItem::ident("name"),
                    DecodedItem::punct(")"),
                    DecodedItem::ws(Whitespace::Spaces(1)),
                    DecodedItem::punct("="),
                    DecodedItem::ws(Whitespace::Newline(1)),
                    DecodedItem::ws(Whitespace::Spaces(4)),
                    DecodedItem::comment(
                        Comment::SingleLine,
                        " join tab (4) + 2 spaces = 6 spaces"
                    ),
                    DecodedItem::ws(Whitespace::Newline(1)),
                    DecodedItem::ws(Whitespace::Spaces(6)),
                    DecodedItem::string(2, "\nHello, \\\"world\\\"!\n"),
                    DecodedItem::ws(Whitespace::Newline(1)),
                ]
            );
        });
    }

    #[test]
    fn custom_numeric_limits_select_canonical_wire_prefix_and_enforce_exact_bounds() {
        let mut strings = StringRules::new();
        // Rule 0: limit = 5 (u8 prefix)
        strings
            .insert(
                AsciiName::try_from_str("lim5").unwrap(),
                StringConfig {
                    id: u4::with(0),
                    delim: delim_from_str("'").unwrap(),
                    limit: Limit::try_from_u32(5).unwrap(),
                    multiline: false,
                    newline_unindent: false,
                    escape: None,
                },
            )
            .unwrap();
        // Rule 1: limit = 256 (u16 LE prefix, just above U8MAX)
        strings
            .insert(
                AsciiName::try_from_str("lim256").unwrap(),
                StringConfig {
                    id: u4::with(1),
                    delim: delim_from_str("\"").unwrap(),
                    limit: Limit::try_from_u32(256).unwrap(),
                    multiline: false,
                    newline_unindent: false,
                    escape: None,
                },
            )
            .unwrap();
        // Rule 2: limit = 65536 (u24 LE prefix, just above U16MAX)
        strings
            .insert(
                AsciiName::try_from_str("lim65536").unwrap(),
                StringConfig {
                    id: u4::with(2),
                    delim: delim_from_str("`").unwrap(),
                    limit: Limit::try_from_u32(65_536).unwrap(),
                    multiline: false,
                    newline_unindent: false,
                    escape: None,
                },
            )
            .unwrap();
        // Rule 3: limit = MAX_TOKEN_LEN (1 << 20 = 1,048,576, u24 LE prefix)
        strings
            .insert(
                AsciiName::try_from_str("lim_max").unwrap(),
                StringConfig {
                    id: u4::with(3),
                    delim: delim_from_str("~").unwrap(),
                    limit: Limit::MAX,
                    multiline: false,
                    newline_unindent: false,
                    escape: None,
                },
            )
            .unwrap();

        let cfg = Config {
            name: LangName::try_from_str("lim").unwrap(),
            version: Version::new(1, 0, 0),
            whitespace: WhitespaceConfig::default(),
            strings,
            comments: CommentsConfig {
                singleline: None,
                doc_singleline: None,
                multiline: Some(DelimPair::try_from_strs("/*", "*/").unwrap()),
                doc_multiline: None,
            },
        };
        let hdr_len = 1 + 3 + 6; // [3, 'l', 'i', 'm', 1,0, 0,0, 0,0] = 10 bytes
        let lexer = Lexer::new(cfg).unwrap();

        with_token_buf(|buf| {
            let mut out = [0u8; 512];

            // limit = 5: 5 bytes succeeds (1-byte u8 prefix), 6 bytes fails
            let n5 = lexer.lex(&b"'abcde'"[..], &mut out[..], buf).unwrap() as usize;
            assert_eq!(&out[hdr_len..n5], &[0x50, 5, b'a', b'b', b'c', b'd', b'e']);
            assert_eq!(
                lexer.lex(&b"'abcdef'"[..], &mut out[..], buf),
                Err(LexError::TokenOversize { tag: 0x50, max: 5 })
            );

            // limit = 256: uses 2-byte u16 LE prefix; 256 succeeds, 257 fails
            let n256 = lexer
                .lex(RepeatBytes::new(b"\"", b'a', 256, b"\""), &mut out[..], buf)
                .unwrap() as usize;
            assert_eq!(&out[hdr_len..hdr_len + 3], &[0x51, 0x00, 0x01]); // 256 in u16 LE
            assert_eq!(n256, hdr_len + 1 + 2 + 256);
            assert_eq!(
                lexer.lex(RepeatBytes::new(b"\"", b'a', 257, b"\""), &mut out[..], buf),
                Err(LexError::TokenOversize {
                    tag: 0x51,
                    max: 256,
                })
            );

            // limit = 65536: uses 3-byte u24 LE prefix
            let n_u24_short = lexer
                .lex(&b"`xy`"[..], &mut out[..], buf)
                .unwrap() as usize;
            assert_eq!(&out[hdr_len..n_u24_short], &[0x52, 2, 0, 0, b'x', b'y']);

            // limit = MAX_TOKEN_LEN (1 << 20): exact 1 MiB string succeeds; 1 MiB + 1 fails!
            let written_max_str = lexer
                .lex(
                    RepeatBytes::new(b"~", b'z', MAX_TOKEN_LEN, b"~"),
                    amplify::io::NullIo,
                    buf,
                )
                .unwrap();
            assert_eq!(written_max_str as usize, hdr_len + 1 + 3 + MAX_TOKEN_LEN);
            assert_eq!(
                lexer.lex(
                    RepeatBytes::new(b"~", b'z', MAX_TOKEN_LEN + 1, b"~"),
                    amplify::io::NullIo,
                    buf,
                ),
                Err(LexError::TokenOversize {
                    tag: 0x53,
                    max: MAX_TOKEN_LEN,
                })
            );

            // Comment at exact MAX_TOKEN_LEN (1 << 20) succeeds; 1 MiB + 1 fails!
            let written_max_comm = lexer
                .lex(
                    RepeatBytes::new(b"/*", b'c', MAX_TOKEN_LEN, b"*/"),
                    amplify::io::NullIo,
                    buf,
                )
                .unwrap();
            assert_eq!(written_max_comm as usize, hdr_len + 1 + 3 + MAX_TOKEN_LEN);
            assert_eq!(
                lexer.lex(
                    RepeatBytes::new(b"/*", b'c', MAX_TOKEN_LEN + 1, b"*/"),
                    amplify::io::NullIo,
                    buf,
                ),
                Err(LexError::TokenOversize {
                    tag: 0x32,
                    max: MAX_TOKEN_LEN,
                })
            );
        });
    }

    #[test]
    fn mandatory_non_splitting_limits_for_whitespace_ident_and_punct() {
        let cfg_join = build_parseltongue_config();
        let lex_join = Lexer::new(cfg_join).unwrap();

        let mut cfg_nojoin = build_parseltongue_config();
        cfg_nojoin.whitespace.tab = TabConfig::new(4, false);
        let lex_nojoin = Lexer::new(cfg_nojoin).unwrap();

        with_token_buf(|buf| {
            let mut out = [0u8; 512];

            // 1. Spaces: 255 succeeds; 256 fails; 254 spaces + '\t' (spaces=4, join=true -> 258) fails!
            let n_sp = lex_join
                .lex(RepeatBytes::new(b"", b' ', 255, b""), &mut out[..], buf)
                .unwrap() as usize;
            assert_eq!(&out[n_sp - 2..n_sp], &[0x42, 255]);
            assert_eq!(
                lex_join.lex(RepeatBytes::new(b"", b' ', 256, b""), &mut out[..], buf),
                Err(LexError::TokenOversize {
                    tag: 0x42,
                    max: 255,
                })
            );
            assert_eq!(
                lex_join.lex(RepeatBytes::new(b"", b' ', 254, b"\t"), &mut out[..], buf),
                Err(LexError::TokenOversize {
                    tag: 0x42,
                    max: 255,
                })
            );

            // 2. Tabs (join = false): 255 succeeds; 256 fails!
            let n_tb = lex_nojoin
                .lex(RepeatBytes::new(b"", b'\t', 255, b""), &mut out[..], buf)
                .unwrap() as usize;
            assert_eq!(&out[n_tb - 2..n_tb], &[0x43, 255]);
            assert_eq!(
                lex_nojoin.lex(RepeatBytes::new(b"", b'\t', 256, b""), &mut out[..], buf),
                Err(LexError::TokenOversize {
                    tag: 0x43,
                    max: 255,
                })
            );

            // 3. Newlines: 255 succeeds; 256 fails!
            let n_nl = lex_join
                .lex(RepeatBytes::new(b"", b'\n', 255, b""), &mut out[..], buf)
                .unwrap() as usize;
            assert_eq!(&out[n_nl - 2..n_nl], &[0x41, 255]);
            assert_eq!(
                lex_join.lex(RepeatBytes::new(b"", b'\n', 256, b""), &mut out[..], buf),
                Err(LexError::TokenOversize {
                    tag: 0x41,
                    max: 255,
                })
            );

            // 4. Ident: 255 ASCII bytes succeeds; 256 ASCII bytes fails!
            let n_id = lex_join
                .lex(RepeatBytes::new(b"", b'x', 255, b""), &mut out[..], buf)
                .unwrap() as usize;
            assert_eq!(&out[19..21], &[0x10, 255]);
            assert_eq!(n_id, 19 + 2 + 255);
            assert_eq!(
                lex_join.lex(RepeatBytes::new(b"", b'x', 256, b""), &mut out[..], buf),
                Err(LexError::TokenOversize {
                    tag: 0x10,
                    max: 255,
                })
            );
            // Multi-byte Ident: 85 * '漢' (3 bytes each) = 255 bytes succeeds; 86 * '漢' = 258 bytes fails!
            let mut utf8_id = [0u8; 258];
            for i in 0..86 {
                utf8_id[i * 3..i * 3 + 3].copy_from_slice("漢".as_bytes());
            }
            assert!(lex_join.lex(&utf8_id[..255], &mut out[..], buf).is_ok());
            assert_eq!(
                lex_join.lex(&utf8_id[..258], &mut out[..], buf),
                Err(LexError::TokenOversize {
                    tag: 0x10,
                    max: 255,
                })
            );

            // 5. Punct: 32 chars succeeds (including 32 * 4-byte '🦀' = 128 bytes); 33 chars fails!
            assert!(lex_join
                .lex(RepeatBytes::new(b"", b'+', 32, b""), &mut out[..], buf)
                .is_ok());
            assert_eq!(
                lex_join.lex(RepeatBytes::new(b"", b'+', 33, b""), &mut out[..], buf),
                Err(LexError::TokenOversize { tag: 0x20, max: 32 })
            );

            let mut crabs = [0u8; 33 * 4];
            for i in 0..33 {
                crabs[i * 4..i * 4 + 4].copy_from_slice("🦀".as_bytes());
            }
            let n_crabs = lex_join
                .lex(&crabs[..32 * 4], &mut out[..], buf)
                .unwrap() as usize;
            assert_eq!(&out[19..21], &[0x20, 128]);
            assert_eq!(n_crabs, 19 + 2 + 128);
            assert_eq!(
                lex_join.lex(&crabs[..33 * 4], &mut out[..], buf),
                Err(LexError::TokenOversize { tag: 0x20, max: 32 })
            );
        });
    }

    #[test]
    fn rejects_consecutive_same_type_and_subtype_and_malformed_inputs() {
        let lexer = Lexer::new(build_parseltongue_config()).unwrap();

        with_token_buf(|buf| {
            let mut out = [0u8; 256];

            // Disallowed consecutive same (type, subtype)
            for (bad_src, expected_tag) in [
                ("'a''b'", 0x50u8),
                ("\"a\"\"b\"", 0x51),
                ("\"\"\"a\"\"\"\"\"\"b\"\"\"", 0x52),
                ("`a``b`", 0x53),
                ("{-a-}{-b-}", 0x32),
                ("{--a--}{--b--}", 0x34),
            ] {
                assert_eq!(
                    lexer.lex(bad_src.as_bytes(), &mut out[..], buf),
                    Err(LexError::ConsecutiveSameToken { tag: expected_tag }),
                    "expected ConsecutiveSameToken on {bad_src:?}"
                );
            }

            // Distinct subtypes back-to-back remain valid
            for valid_src in ["'a'\"b\"", "{-a-}{--b--}", "\n    "] {
                assert!(
                    lexer.lex(valid_src.as_bytes(), &mut out[..], buf).is_ok(),
                    "expected distinct-subtype sequence {valid_src:?} to succeed"
                );
            }

            // Unterminated strings & trailing escape at EOF
            assert_eq!(
                lexer.lex(&b"'unterminated"[..], &mut out[..], buf),
                Err(LexError::UnterminatedString { ty: u4::with(0) })
            );
            assert_eq!(
                lexer.lex(&b"'trailing\\"[..], &mut out[..], buf),
                Err(LexError::UnterminatedString { ty: u4::with(0) })
            );

            // Raw newline inside multiline = false string (both unescaped and after escape prefix)
            assert_eq!(
                lexer.lex(&b"'line1\nline2'"[..], &mut out[..], buf),
                Err(LexError::NewlineInSingleLineString { ty: u4::with(0) })
            );
            assert_eq!(
                lexer.lex(&b"'line1\\\nline2'"[..], &mut out[..], buf),
                Err(LexError::NewlineInSingleLineString { ty: u4::with(0) })
            );

            // Unterminated multiline comments
            assert_eq!(
                lexer.lex(&b"{- unterminated"[..], &mut out[..], buf),
                Err(LexError::UnterminatedComment {
                    kind: Comment::MultiLine,
                })
            );
            assert_eq!(
                lexer.lex(&b"{-- unterminated -}"[..], &mut out[..], buf),
                Err(LexError::UnterminatedComment {
                    kind: Comment::DocMultiLine,
                })
            );

            // Invalid UTF-8
            assert_eq!(
                lexer.lex(&[b'x', 0xFF, b'y'][..], &mut out[..], buf),
                Err(LexError::InvalidUtf8)
            );

            // Output buffer too small -> LexError::Io
            let mut tiny_out = [0u8; 4];
            assert!(matches!(
                lexer.lex(&b"abc"[..], &mut tiny_out[..], buf),
                Err(LexError::Io(_))
            ));
            let _ = ConfinedIoError::Oversize { count: 1, max: 0 };
        });
    }
}
