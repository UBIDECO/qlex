//! In-place indentation removal for multiline strings.

use crate::MAX_TOKEN_LEN;
use crate::config::WhitespaceConfig;

/// Internal invalid-UTF-8 marker byte (`0xFE`) used by two-pass
/// `newline-unindent` when a line's leading `'\t'` (with zero preceding bytes
/// on that line) expands into `tab_w - indent >= 2` spaces. Valid UTF-8 never
/// contains `0xFE` or `0xFF`.
const UNINDENT_FIRST_TAB_MARKER: u8 = 0xFE;

/// Internal invalid-UTF-8 2-byte marker prefix (`[0xFF, k]`) used by two-pass
/// `newline-unindent` when `>= 2` consumed indentation bytes on a line expand
/// into `k >= 3` spaces.
const UNINDENT_MULTI_WS_MARKER: u8 = 0xFF;

/// Matches the longest enabled line-ending sequence at the start of `bytes`
/// (`"\n\r"`, `"\r\n"`, `"\n"`, or `"\r"`).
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

/// Advances to the end of the current line (returning
/// `Some(offset_after_newline)` or `None` at `end`).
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

/// Find the first byte to retain, plus spaces left by a partially removed tab.
fn trim_indent(buf: &[u8], cur_line: usize, indent: usize, tab_w: usize) -> (usize, usize) {
    let mut rem = indent;
    let mut p = cur_line;
    let mut extra_spaces = 0usize;
    while rem > 0 && p < buf.len() {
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
    (p, extra_spaces)
}

/// Strips the minimum common leading horizontal indentation (`' '` = 1 column,
/// `'\t'` = `tab_spaces` columns) across non-blank lines following the first
/// enabled newline in `buf[..raw_len]` without heap allocation. On overflow,
/// leave the payload intact and return the original byte that crossed the
/// limit.
pub(super) fn unindent_in_place(
    buf: &mut [u8; MAX_TOKEN_LEN],
    raw_len: usize,
    max_bytes: usize,
    ws: &WhitespaceConfig,
) -> Result<usize, usize> {
    let src = &buf[..raw_len];
    let Some(first_after_nl) = next_line_start(src, 0, ws) else {
        return Ok(raw_len);
    };

    let tab_w = usize::from(ws.tab.spaces);
    let mut possible_growth = 0;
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
                    possible_growth += tab_w.saturating_sub(1);
                    p += 1;
                }
                _ => break,
            }
        }
        // Only lines with non-indentation content contribute to `min_indent`;
        // blank or trailing-delimiter whitespace-only lines do not force
        // `min_indent` to 0.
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

    // Only a partial tab can grow the payload. If it might overflow, find the
    // offending source byte before the in-place passes overwrite its location.
    if raw_len + possible_growth > max_bytes {
        let mut line = first_after_nl;
        let mut remaining = max_bytes - line;
        while line < raw_len {
            let (p, spaces) = trim_indent(src, line, indent, tab_w);
            if spaces > remaining {
                return Err(p - 1); // the partially removed tab
            }
            remaining -= spaces;
            let end = next_line_start(src, p, ws).unwrap_or(raw_len);
            if end - p > remaining {
                return Err(p + remaining);
            }
            remaining -= end - p;
            line = end;
        }
    }

    // Pass A: strip whole indentation bytes in-place (`write <= read`
    // everywhere). If a straddling `'\t'` requires more replacement `' '` bytes
    // than the indentation bytes consumed on that line, emit a 1- or 2-byte
    // non-UTF-8 marker (`0xFE` or `[0xFF, k]`) and expand in Pass B.
    let mut write = first_after_nl;
    let mut deferred_extra = 0usize;
    let mut needs_pass_b = false;
    let mut cur_line = first_after_nl;

    loop {
        let (p, extra_spaces) = trim_indent(&buf[..raw_len], cur_line, indent, tab_w);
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
                // `consumed == 1` means the very first byte of the line was
                // `'\t'`, so `extra_spaces == tab_w - indent >= 2`.
                buf[write] = UNINDENT_FIRST_TAB_MARKER;
                write += 1;
                deferred_extra += extra_spaces - 1;
            } else {
                // `consumed >= 2` and `extra_spaces > consumed` implies `3 <=
                // extra_spaces <= 254`.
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
    let final_len = mid_len + deferred_extra;
    debug_assert!(final_len <= max_bytes);

    if !needs_pass_b {
        return Ok(final_len);
    }

    // Pass B: shift `buf[..mid_len]` to the end of `buf` (`MAX_TOKEN_LEN -
    // mid_len..MAX_TOKEN_LEN`) and expand markers forward into `0..final_len`.
    // Because every remaining step strictly expands or preserves byte length
    // and `final_len <= max_bytes <= MAX_TOKEN_LEN`, `w <= r` holds at every
    // byte.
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
