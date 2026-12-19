//! Streaming tokenization of UTF-8 source.
//!
//! [`Lexer::new`] compiles a [`Config`] once. Each [`Lexer::lex`] call
//! uses the compiled sentinels to write one complete `.qlex` stream.

mod scanner;
mod unindent;
#[cfg(test)]
mod tests;

use amplify::confined::{U8MAX, U16MAX};
#[cfg(feature = "std")]
use amplify::io::StdIo;
use amplify::io::traits::{Read, Write};
use amplify::io::{ConfinedWriter, LargeWriter};
use amplify::num::u4;
use strict_encoding::{StrictEncode, StrictWriter, WriteRaw};

use self::scanner::LookaheadScanner;
use self::unindent::unindent_in_place;
use crate::MAX_TOKEN_LEN;
use crate::config::{Config, Limit, StringConfig};
use crate::error::{ConfigError, LexError};
use crate::sentinel::{CharPattern, Sentinel, SentinelKind, SentinelTable};
use crate::token::{Comment, Token, Whitespace};
use crate::unicode::is_punct_char;

/// Deterministic, confined, single-pass streaming lexer owning its [`Config`]
/// by value.
///
/// `Lexer` reads source streams up to `U32MAX` bytes via [`LargeReader`](amplify::io::LargeReader),
/// resolves prefix-overlapping delimiters via a config-derived `N`-character
/// lookahead window, stages variable-length payloads in the caller-supplied
/// reusable `&mut [u8; 1 << 20]` buffer, enforces mandatory non-splitting token
/// bounds and the no-consecutive-same-tag invariant, and emits strict-encoded
/// `.qlex` output bounded by `U32MAX` bytes via
/// [`StrictWriter<LargeWriter<W>>`].
#[derive(Clone, PartialEq, Eq, Debug, Getters)]
pub struct Lexer {
    /// Validated language configuration owned by this lexer.
    config: Config,
    /// Precompiled `N`-character sentinel lookup table derived from `config`.
    sentinels: SentinelTable,
}

impl Lexer {
    /// Validates `config`, compiles its `N`-character sentinel table, and
    /// constructs a [`Lexer`] owning `config` by value.
    #[inline]
    pub fn new(config: Config) -> Result<Self, ConfigError> {
        let sentinels = SentinelTable::compile(&config)?;
        Ok(Self { config, sentinels })
    }

    /// Consumes this [`Lexer`] and returns the owned [`Config`].
    #[inline]
    pub fn into_config(self) -> Config { self.config }

    /// Streams UTF-8 source code from `input` and writes a strict-encoded
    /// `.qlex` binary stream (starting with [`QlexHeader`](crate::QlexHeader)) to `output` using the caller-provided
    /// reusable 1 MiB `buf`.
    ///
    /// Flushes `output` on completion and returns the total number of `.qlex`
    /// bytes written.
    pub fn lex<R: Read, W: Write>(
        &self,
        input: R,
        output: W,
        buf: &mut [u8; MAX_TOKEN_LEN],
    ) -> Result<u64, LexError> {
        let mut scanner = LookaheadScanner::new(input, self.sentinels.lookahead_chars());
        let mut writer: StrictWriter<LargeWriter<W>> = StrictWriter::with(LargeWriter::new(output));

        // 1. Emit the strict-encoded .qlex header (LangName + Version) at
        //    offset 0.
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
                        self.scan_horizontal_whitespace(&mut scanner, &mut writer, &mut last_tag)?;
                    }
                    SentinelKind::Newline => {
                        self.scan_newlines(&mut scanner, &mut writer, &mut last_tag)?;
                    }
                    SentinelKind::Comment(kind) => {
                        scanner.consume(sentinel.char_len());
                        self.scan_comment(kind, &mut scanner, &mut writer, &mut last_tag, buf)?;
                    }
                    SentinelKind::String { ty, rule_index } => {
                        scanner.consume(sentinel.char_len());
                        let rule = &self
                            .config
                            .strings
                            .get_index(rule_index.to_u8() as usize)
                            .unwrap_or_else(|| unreachable!())
                            .1;
                        self.scan_string(ty, rule, &mut scanner, &mut writer, &mut last_tag, buf)?;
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

    /// Convenience adapter around [`Self::lex`] accepting arbitrary
    /// [`std::io::Read`] and [`std::io::Write`] streams via [`StdIo`].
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
            emit_token_tag(
                writer,
                last_tag,
                Token::Whitespace(Whitespace::Spaces(total_spaces as u8)),
            )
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
        emit_token_tag(writer, last_tag, Token::Whitespace(Whitespace::Newline(count as u8)))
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
                if window.is_empty() ||
                    self.sentinels.match_sentinel(window).is_some() ||
                    !is_punct_char(window[0])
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
                if window.is_empty() ||
                    self.sentinels.match_sentinel(window).is_some() ||
                    is_punct_char(window[0])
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

                // Resolve prefix precedence between closing delimiter and
                // escape prefix if one is longer than the other; when equal
                // length, `SentinelTable::compile` guarantees `esc_pat !=
                // delim_pat`.
                if let Some(esc) = esc_pat &&
                    esc.matches_prefix(window) &&
                    (esc.char_len() >= delim_pat.char_len() || !delim_pat.matches_prefix(window))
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
    fn try_from(config: Config) -> Result<Self, Self::Error> { Self::new(config) }
}

/// Verifies the no-consecutive-same-tag invariant and writes `token` (`1` byte,
/// or `2` bytes for `Token::Whitespace`) into `writer`.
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

/// Writes the canonical `u8`, `u16` LE, or `u24` LE length prefix selected by
/// `limit` followed by `payload` bytes.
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

/// Appends the UTF-8 encoding of `ch` into `stage`, mapping buffer exhaustion
/// to [`LexError::TokenOversize`].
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
