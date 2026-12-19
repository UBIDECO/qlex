//! Streaming tokenization of UTF-8 source.
//!
//! [`Lexer::new`] compiles a [`Config`] once. Each [`Lexer::lex`] call
//! uses the compiled sentinels to write one complete `.qlex` stream.

mod scanner;
mod unindent;
#[cfg(test)]
mod tests;

use core::num::NonZeroU32;

use amplify::confined::{U8MAX, U16MAX};
#[cfg(feature = "std")]
use amplify::io::StdIo;
use amplify::io::traits::{Read, Write};
use amplify::io::{ConfinedWriter, LargeWriter};
use strict_encoding::{StrictEncode, StrictWriter, WriteRaw};

use self::scanner::LookaheadScanner;
use self::unindent::unindent_in_place;
use crate::config::{Config, Limit, StringConfig};
use crate::error::{ConfigError, LexDiagnostic, LexError, LexFailure, SourceSpan};
use crate::sentinel::{SentinelKind, SentinelTable};
use crate::token::{Comment, Token, Whitespace};
use crate::unicode::is_punct_char;
use crate::{MAX_TOKEN_LEN, TokenBuf};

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

    /// Lexes one UTF-8 stream using the caller's reusable token buffer.
    ///
    /// Calls `report` once per source error, stopping at `max_errors` or EOF.
    /// Use [`NonZeroU32::MIN`] to stop at the first diagnostic. Input and
    /// output failures immediately return [`LexFailure::Fatal`] without a
    /// callback.
    ///
    /// On success, flushes the output and returns its size in bytes. After the
    /// first diagnostic, validation continues without emitting more tokens.
    /// Discard any output on failure, including the header.
    pub fn lex<R: Read, W: Write>(
        &self,
        input: R,
        output: W,
        buf: &mut TokenBuf,
        max_errors: NonZeroU32,
        report: impl FnMut(LexDiagnostic),
    ) -> Result<u64, LexFailure> {
        let mut scan = Scan {
            lexer: self,
            scanner: LookaheadScanner::new(input, self.sentinels.lookahead_chars()),
            report,
            max_errors,
            count: 0,
        };
        let mut writer = StrictWriter::with(LargeWriter::new(output));
        self.config.header().strict_encode(&mut writer)?;
        let mut last_tag = None;

        loop {
            let start = scan.scanner.position();
            let before = scan.count;
            let Some((token, len)) = scan.scan_token(buf)? else {
                if scan.recover_utf8()? {
                    last_tag = None;
                    continue;
                }
                break;
            };

            if scan.count != before {
                // A discarded token separates its neighbors.
                last_tag = None;
                continue;
            }
            let tag = token.tag_byte();
            if last_tag.replace(tag) == Some(tag) {
                let span = SourceSpan {
                    start,
                    end: scan.scanner.position(),
                };
                scan.error(LexError::ConsecutiveSameToken { tag }, span)?;
            }
            if scan.count == 0 {
                self.emit_token(&mut writer, token, &buf[..len])?;
            }
        }

        if scan.count != 0 {
            return Err(LexFailure::Reported {
                count: scan.count,
                limit_reached: false,
            });
        }
        let mut writer = writer.unbox();
        writer.flush()?;
        Ok(u64::from(writer.count_u32()))
    }

    /// Standard I/O adapter with the same diagnostic and output guarantees as
    /// [`Self::lex`].
    #[cfg(feature = "std")]
    #[inline]
    pub fn lex_std<R: std::io::Read, W: std::io::Write>(
        &self,
        input: R,
        output: W,
        buf: &mut TokenBuf,
        max_errors: NonZeroU32,
        report: impl FnMut(LexDiagnostic),
    ) -> Result<u64, LexFailure> {
        self.lex(StdIo::new(input), StdIo::new(output), buf, max_errors, report)
    }

    fn emit_token(
        &self,
        writer: &mut impl WriteRaw,
        token: Token,
        payload: &[u8],
    ) -> Result<(), LexError> {
        token.strict_encode(&mut *writer)?;
        let limit = match token {
            Token::Whitespace(_) => return Ok(()),
            Token::Ident | Token::Punct => Limit::BITS_8,
            Token::Comment(_) => Limit::MAX,
            Token::String { ty } => {
                self.sentinels
                    .rule_for_id(&self.config, ty)
                    .unwrap()
                    .1
                    .limit
            }
        };
        match limit.len_prefix_bytes() {
            1 => writer.write_raw_len::<U8MAX>(payload.len())?,
            2 => writer.write_raw_len::<U16MAX>(payload.len())?,
            3 => writer.write_raw_len::<MAX_TOKEN_LEN>(payload.len())?,
            _ => unreachable!(),
        }
        writer.write_raw::<MAX_TOKEN_LEN>(payload)?;
        Ok(())
    }
}

impl TryFrom<Config> for Lexer {
    type Error = ConfigError;

    #[inline]
    fn try_from(config: Config) -> Result<Self, Self::Error> { Self::new(config) }
}

/// State for one invocation. Recovery happens inside the current token so
/// its usual delimiter, escape and longest-match rules still apply.
struct Scan<'a, R, F> {
    lexer: &'a Lexer,
    scanner: LookaheadScanner<R>,
    report: F,
    max_errors: NonZeroU32,
    count: u32,
}

impl<R: Read, F: FnMut(LexDiagnostic)> Scan<'_, R, F> {
    fn error(&mut self, error: LexError, span: SourceSpan) -> Result<(), LexFailure> {
        self.count += 1;
        (self.report)(LexDiagnostic { error, span });
        if self.count == self.max_errors.get() {
            return Err(LexFailure::Reported {
                count: self.count,
                limit_reached: true,
            });
        }
        Ok(())
    }

    /// An empty lookahead can mean either invalid UTF-8 or EOF.
    fn recover_utf8(&mut self) -> Result<bool, LexFailure> {
        let Some(span) = self.scanner.take_invalid() else {
            return Ok(false);
        };
        self.error(LexError::InvalidUtf8, span)?;
        Ok(true)
    }

    fn scan_token(&mut self, buf: &mut TokenBuf) -> Result<Option<(Token, usize)>, LexFailure> {
        let window = self.scanner.fill()?;
        let Some(&first) = window.first() else {
            return Ok(None);
        };
        let Some(sentinel) = self.lexer.sentinels.match_sentinel(window) else {
            let token = if is_punct_char(first) {
                Token::Punct
            } else {
                Token::Ident
            };
            return Ok(Some((token, self.scan_run(token, buf)?)));
        };
        let scanned = match sentinel.kind() {
            kind @ (SentinelKind::Space | SentinelKind::Tab | SentinelKind::Newline) => {
                (self.scan_whitespace(kind)?, 0)
            }
            SentinelKind::Comment(kind) => {
                let opening = self.scanner.consume(sentinel.char_len());
                (Token::Comment(kind), self.scan_comment(kind, opening, buf)?)
            }
            SentinelKind::String { ty, rule_index } => {
                let opening = self.scanner.consume(sentinel.char_len());
                let rule = &self
                    .lexer
                    .config
                    .strings
                    .get_index(rule_index.to_u8() as usize)
                    .unwrap()
                    .1;
                (Token::String { ty }, self.scan_string(rule, opening, buf)?)
            }
        };
        Ok(Some(scanned))
    }

    fn scan_whitespace(&mut self, first: SentinelKind) -> Result<Token, LexFailure> {
        let tab = self.lexer.config.whitespace.tab;
        let normalize = |kind| match kind {
            SentinelKind::Tab if tab.join => SentinelKind::Space,
            other => other,
        };
        let first = normalize(first);
        let make_token = |count| {
            Token::Whitespace(match first {
                SentinelKind::Space => Whitespace::Spaces(count),
                SentinelKind::Tab => Whitespace::Tabs(count),
                SentinelKind::Newline => Whitespace::Newline(count),
                _ => unreachable!(),
            })
        };
        let mut count = 0usize;
        while let Some(s) = self.lexer.sentinels.match_sentinel(self.scanner.fill()?) {
            if normalize(s.kind()) != first {
                break;
            }
            let span = self.scanner.consume(s.char_len());
            if count <= U8MAX {
                count += if s.kind() == SentinelKind::Tab && tab.join {
                    usize::from(tab.spaces)
                } else {
                    1
                };
                if count > U8MAX {
                    self.error(
                        LexError::TokenOversize {
                            tag: make_token(1).tag_byte(),
                            max: U8MAX,
                        },
                        span,
                    )?;
                }
            }
        }
        Ok(make_token(count.min(U8MAX) as u8))
    }

    fn scan_run(&mut self, token: Token, buf: &mut TokenBuf) -> Result<usize, LexFailure> {
        let punct = token == Token::Punct;
        let limit = if punct { Token::MAX_PUNCT_BYTES } else { U8MAX };
        let mut payload = Payload::new(token, &mut buf[..limit]);
        loop {
            let window = self.scanner.fill()?;
            let Some(&ch) = window.first() else { break };
            if self.lexer.sentinels.match_sentinel(window).is_some() || is_punct_char(ch) != punct {
                break;
            }
            self.stage(&mut payload, ch)?;
        }
        Ok(payload.writer.count())
    }

    fn scan_comment(
        &mut self,
        kind: Comment,
        opening: SourceSpan,
        buf: &mut TokenBuf,
    ) -> Result<usize, LexFailure> {
        let before = self.count;
        let table = &self.lexer.sentinels;
        let end = table.comment_end(kind);
        let mut payload = Payload::new(Token::Comment(kind), buf);
        loop {
            let window = self.scanner.fill()?;
            let Some(&ch) = window.first() else {
                if self.recover_utf8()? {
                    continue;
                }
                // An earlier error in the same token has already marked it
                // invalid. Avoid a follow-up pointing back to its opener.
                if end.is_some() && self.count == before {
                    self.error(LexError::UnterminatedComment { kind }, opening)?;
                }
                break;
            };
            if let Some(end) = end {
                if end.matches_prefix(window) {
                    self.scanner.consume(end.char_len());
                    break;
                }
            } else if table.match_newline(window).is_some() {
                break;
            }
            self.stage(&mut payload, ch)?;
        }
        Ok(payload.writer.count())
    }

    fn scan_string(
        &mut self,
        rule: &StringConfig,
        opening: SourceSpan,
        buf: &mut TokenBuf,
    ) -> Result<usize, LexFailure> {
        let before = self.count;
        let ty = rule.id;
        let token = Token::String { ty };
        let max = rule.limit.as_usize();
        let table = &self.lexer.sentinels;
        let delim = table.string_delim(ty).unwrap();
        let mut remaining = rule.max_len.map_or(usize::MAX, |bound| bound.chars);
        let payload_start = self.scanner.cursor();
        let mut payload = Payload::new(token, &mut buf[..max]);
        let mut escaped = false;
        loop {
            let window = self.scanner.fill()?;
            let Some(&ch) = window.first() else {
                if self.recover_utf8()? {
                    escaped = false;
                    continue;
                }
                if self.count == before {
                    self.error(LexError::UnterminatedString { ty }, opening)?;
                }
                return Ok(0);
            };

            let escape = if escaped {
                None
            } else {
                table.match_escape(ty, window)
            };
            if !escaped && escape.is_none() && delim.matches_prefix(window) {
                self.scanner.consume(delim.char_len());
                break;
            }
            let newline = table.match_newline(window);
            if escape.is_none() &&
                !rule.multiline &&
                let Some(nl) = newline
            {
                let span = self.scanner.span(nl.char_len());
                self.error(LexError::NewlineInSingleLineString { ty }, span)?;
                // Leave the newline to the normal whitespace scanner.
                return Ok(0);
            }
            if !escaped {
                // Charge the entire escape at its prefix. A paired newline
                // contributes two scalars even though it matches as one marker.
                let width = if escape.is_some() {
                    1
                } else {
                    newline.map_or(1, |nl| nl.char_len())
                };
                if width > remaining && !payload.oversized {
                    let span = self.scanner.span_at(remaining);
                    payload.oversized = true;
                    self.error(
                        LexError::StringTooLong {
                            ty,
                            max: rule.max_len.unwrap().chars,
                        },
                        span,
                    )?;
                }
                remaining = remaining.saturating_sub(width);
                if let Some(pattern) = escape.or(newline) {
                    for &c in pattern.chars() {
                        self.stage(&mut payload, c)?;
                    }
                    escaped = escape.is_some();
                    continue;
                }
            }
            self.stage(&mut payload, ch)?;
            escaped = false;
        }

        let len = payload.writer.count();
        if rule.newline_unindent && self.count == before {
            let ws = &self.lexer.config.whitespace;
            match unindent_in_place(buf, len, max, ws) {
                Ok(len) => {
                    // A partially stripped tab can expand into several spaces.
                    if let Some(bound) = rule.max_len &&
                        rule.excess_char_offset(core::str::from_utf8(&buf[..len]).unwrap())
                            .is_some()
                    {
                        self.error(
                            LexError::StringTooLong {
                                ty,
                                max: bound.chars,
                            },
                            opening,
                        )?;
                    }
                    return Ok(len);
                }
                Err(offset) => {
                    let span = payload_start.span_at(&buf[..len], offset);
                    self.error(
                        LexError::TokenOversize {
                            tag: token.tag_byte(),
                            max,
                        },
                        span,
                    )?;
                }
            }
        }
        Ok(len)
    }

    /// Consume even after overflow, without staging or reporting the run again.
    fn stage(&mut self, payload: &mut Payload<'_>, ch: char) -> Result<(), LexFailure> {
        let span = self.scanner.consume(1);
        if payload.oversized {
            return Ok(());
        }
        let mut utf8 = [0; 4];
        let bytes = ch.encode_utf8(&mut utf8).as_bytes();
        let size = if payload.tag == Token::TAG_PUNCT {
            1
        } else {
            bytes.len()
        };
        if size > payload.remaining {
            payload.oversized = true;
            self.error(
                LexError::TokenOversize {
                    tag: payload.tag,
                    max: payload.max,
                },
                span,
            )?;
        } else {
            payload.remaining -= size;
            payload.writer.write_all(bytes)?;
        }
        Ok(())
    }
}

/// Punctuation is limited in scalars. All other payload limits count UTF-8
/// bytes.
struct Payload<'a> {
    writer: ConfinedWriter<&'a mut [u8], 0, MAX_TOKEN_LEN>,
    tag: u8,
    max: usize,
    remaining: usize,
    oversized: bool,
}

impl<'a> Payload<'a> {
    fn new(token: Token, buf: &'a mut [u8]) -> Self {
        let max = if token == Token::Punct {
            Token::MAX_PUNCT_CHARS
        } else {
            buf.len()
        };
        Self {
            writer: ConfinedWriter::new(buf),
            tag: token.tag_byte(),
            max,
            remaining: max,
            oversized: false,
        }
    }
}
