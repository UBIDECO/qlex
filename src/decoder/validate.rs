//! Checks that decoded payloads respect the active lexical rules.

use crate::config::{Config, StringConfig, WhitespaceConfig};
use crate::error::DecodeStreamError;

/// Returns `true` if `text` contains any enabled line-ending sequence in `ws`.
#[inline]
pub(super) fn has_enabled_newline(text: &str, ws: &WhitespaceConfig) -> bool {
    (ws.lf && text.contains('\n')) ||
        (ws.cr && text.contains('\r')) ||
        (ws.lfcr && text.contains("\n\r")) ||
        (ws.crlf && text.contains("\r\n"))
}

/// Returns `true` if `text` contains any enabled newline, string opening
/// delimiter, or comment opening marker from `config` (none of which can ever
/// appear inside a valid `Ident` or `Punct` token emitted by [`crate::Lexer`]).
pub(super) fn contains_top_sentinel(text: &str, config: &Config) -> bool {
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
pub(super) fn validate_string_payload(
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
