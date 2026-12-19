//! Checks that decoded payloads respect the active lexical rules.

use crate::config::{StringConfig, WhitespaceConfig};
use crate::error::DecodeStreamError;
use crate::sentinel::SentinelTable;

/// Returns `true` if `text` contains any enabled line-ending sequence in `ws`.
#[inline]
pub(super) fn has_enabled_newline(text: &str, ws: &WhitespaceConfig) -> bool {
    (ws.lf && text.contains('\n')) ||
        (ws.cr && text.contains('\r')) ||
        (ws.lfcr && text.contains("\n\r")) ||
        (ws.crlf && text.contains("\r\n"))
}

/// Check markers wholly contained in a run. A fallback opener alone is legal.
/// Both identifier and punctuation payloads have a one-byte length prefix.
pub(super) fn contains_top_sentinel(text: &str, table: &SentinelTable) -> bool {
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
pub(super) fn validate_string_payload(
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
