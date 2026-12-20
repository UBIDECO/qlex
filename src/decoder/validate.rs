//! Checks that decoded payloads respect the active lexical rules.

use amplify::num::u4;
use strict_encoding::ReadRaw;

use crate::config::{Config, Limit, StringConfig, WhitespaceConfig};
use crate::error::DecodeStreamError;
use crate::sentinel::SentinelTable;
use crate::token::{Comment, Text, Token, Whitespace};
use crate::unicode::{is_ident_char, is_punct_char};
use crate::{MAX_TOKEN_LEN, TokenBuf};

/// Delimiters are implicit in length-prefixed records. Both the decoder and
/// the post-processor's position tracker need the same text on either side.
pub(crate) fn payload_markers<'a>(
    token: Token,
    config: &'a Config,
    sentinels: &SentinelTable,
) -> Result<(&'a str, &'a str), DecodeStreamError> {
    match token {
        Token::String { ty } => {
            let delimiter = string_rule(ty, config, sentinels)?.delim.as_str();
            Ok((delimiter, delimiter))
        }
        Token::Comment(kind) => {
            let (start, end) = comment_markers(kind, config)?;
            Ok((start, end.unwrap_or_default()))
        }
        _ => Ok(("", "")),
    }
}

fn string_rule<'a>(
    ty: u4,
    config: &'a Config,
    sentinels: &SentinelTable,
) -> Result<&'a StringConfig, DecodeStreamError> {
    sentinels
        .rule_for_id(config, ty)
        .map(|(_, rule)| rule)
        .ok_or(DecodeStreamError::UnknownStringType { ty })
}

fn comment_markers(
    kind: Comment,
    config: &Config,
) -> Result<(&str, Option<&str>), DecodeStreamError> {
    config
        .comments
        .markers(kind)
        .ok_or(DecodeStreamError::UnconfiguredComment { kind })
}

fn read_text<'a>(
    reader: &mut impl ReadRaw,
    buf: &'a mut TokenBuf,
    tag: u8,
    limit: Limit,
) -> Result<&'a str, DecodeStreamError> {
    let len = Text::read_len(limit, reader)?;
    let max = limit.as_usize();
    if len > max {
        return Err(DecodeStreamError::TokenOversize { tag, len, max });
    }
    reader.read_raw_buf::<MAX_TOKEN_LEN>(&mut buf[..len])?;
    Ok(core::str::from_utf8(&buf[..len])?)
}

/// Returns the length of the validated payload staged in `buf`.
pub(super) fn read_payload(
    token: Token,
    reader: &mut impl ReadRaw,
    config: &Config,
    sentinels: &SentinelTable,
    buf: &mut TokenBuf,
) -> Result<usize, DecodeStreamError> {
    let tag = token.tag_byte();
    let ws = &config.whitespace;
    let invalid = |reason| DecodeStreamError::InvalidTokenPayload { tag, reason };
    match token {
        Token::Whitespace(Whitespace::Tabs(_)) if ws.tab.join => {
            Err(DecodeStreamError::UnexpectedTabs)
        }
        Token::Whitespace(Whitespace::Newline(_)) if ws.canonical_newline().is_none() => {
            Err(DecodeStreamError::NoNewlineConfigured)
        }
        Token::Whitespace(_) => Ok(0),
        Token::Ident => {
            let text = read_text(reader, buf, tag, Limit::BITS_8)?;
            if text.is_empty() {
                return Err(DecodeStreamError::TokenUndersize {
                    tag,
                    len: 0,
                    min: 1,
                });
            }
            if text
                .chars()
                .any(|ch| !is_ident_char(ch) || ch == ' ' || ch == '\t')
            {
                return Err(invalid("contains punctuation, a space or a tab"));
            }
            if contains_top_sentinel(text, sentinels) {
                return Err(invalid("contains a delimiter, comment marker or line break"));
            }
            Ok(text.len())
        }
        Token::Punct(ch) => {
            if !is_punct_char(ch) {
                return Err(invalid(
                    "contains a character outside the punctuation and symbol classes",
                ));
            }
            if sentinels.match_sentinel(&[ch]).is_some() {
                return Err(invalid("contains a delimiter, comment marker or line break"));
            }
            Ok(0)
        }
        Token::Comment(kind) => {
            let (_, end) = comment_markers(kind, config)?;
            let text = read_text(reader, buf, tag, Limit::MAX)?;
            if let Some(end) = end {
                if text.contains(end) {
                    return Err(invalid("contains the closing delimiter"));
                }
            } else if has_enabled_newline(text, ws) {
                return Err(invalid("contains a line break"));
            }
            Ok(text.len())
        }
        Token::String { ty } => {
            let rule = string_rule(ty, config, sentinels)?;
            let text = read_text(reader, buf, tag, rule.limit)?;
            validate_string_payload(text, rule, ws, tag)?;
            Ok(text.len())
        }
    }
}

/// Returns `true` if `text` contains any enabled line-ending sequence in `ws`.
#[inline]
fn has_enabled_newline(text: &str, ws: &WhitespaceConfig) -> bool {
    (ws.lf && text.contains('\n')) ||
        (ws.cr && text.contains('\r')) ||
        (ws.lfcr && text.contains("\n\r")) ||
        (ws.crlf && text.contains("\r\n"))
}

/// Check markers wholly contained in an identifier run (`1..=255` bytes).
fn contains_top_sentinel(text: &str, table: &SentinelTable) -> bool {
    let mut chars = ['\0'; u8::MAX as usize];
    let mut n = 0;
    for ch in text.chars() {
        chars[n] = ch;
        n += 1;
    }
    (0..n).any(|i| table.match_sentinel(&chars[i..n]).is_some())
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
            reason: "contains a line break",
        });
    }

    if rule.excess_char_offset(text).is_some() {
        return Err(DecodeStreamError::InvalidTokenPayload {
            tag,
            reason: "exceeds the configured character limit",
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
                reason: "contains an unescaped closing delimiter",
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
                    reason: "ends with an incomplete escape sequence",
                });
            };
            rem = &rem[escaped_ch.len_utf8()..];
        } else if rem.starts_with(delim) {
            return Err(DecodeStreamError::InvalidTokenPayload {
                tag,
                reason: "contains an unescaped closing delimiter",
            });
        } else {
            let ch = rem.chars().next().unwrap_or_else(|| unreachable!());
            rem = &rem[ch.len_utf8()..];
        }
    }

    Ok(())
}
