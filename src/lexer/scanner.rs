//! Bounded lookahead for longest-prefix matching.

use amplify::io::traits::Read;

use crate::config::{MAX_FALLBACK_CHARS, MAX_SENTINEL_CHARS};
use crate::error::{LexError, SourcePosition, SourceSpan};
use crate::unicode::Utf8StreamReader;

/// Advance only when consuming input. A CR and its following LF can belong
/// to separate tokens, even when the lexer recognizes both as newlines.
#[derive(Copy, Clone)]
pub(super) struct Cursor {
    position: SourcePosition,
    previous_cr: Option<SourcePosition>,
}

impl Cursor {
    fn advance(&mut self, chars: impl Iterator<Item = char>) -> SourceSpan {
        let mut start = self.position;
        for ch in chars {
            let here = self.position;
            self.position.offset += ch.len_utf8() as u64;
            match (ch, self.previous_cr) {
                ('\n', Some(cr)) => {
                    // If only LF is a lexical newline, its CR may already be
                    // part of the payload. Underline the whole physical break.
                    if here == start {
                        start = cr;
                    }
                }
                ('\r' | '\n', _) => {
                    self.position.line += 1;
                    self.position.column = 1;
                }
                _ => self.position.column += 1,
            }
            self.previous_cr = (ch == '\r').then_some(here);
        }
        SourceSpan {
            start,
            end: self.position,
        }
    }

    /// Locate a byte inside a staged payload, including a partial scalar at a
    /// byte limit.
    pub(super) fn span_at(mut self, bytes: &[u8], offset: usize) -> SourceSpan {
        let text = core::str::from_utf8(bytes).expect("staged Unicode scalars");
        let (before, rest) = text.split_at(text.floor_char_boundary(offset));
        self.advance(before.chars());
        self.advance(rest.chars().take(1))
    }
}

// Opening and closing delimiters plus up to one escape prefix per character.
const MAX_WINDOW: usize = 2 * MAX_SENTINEL_CHARS + MAX_FALLBACK_CHARS * (MAX_SENTINEL_CHARS + 1);

/// Fixed-capacity Unicode scalar lookahead over [`Utf8StreamReader<R>`].
pub(super) struct LookaheadScanner<R> {
    stream: Utf8StreamReader<R>,
    window: [char; MAX_WINDOW],
    window_len: usize,
    lookahead: usize,
    eof: bool,
    invalid_len: usize,
    cursor: Cursor,
}

impl<R: Read> LookaheadScanner<R> {
    pub(super) const fn new(input: R, lookahead: usize) -> Self {
        Self {
            stream: Utf8StreamReader::new(input),
            window: ['\0'; MAX_WINDOW],
            window_len: 0,
            lookahead,
            eof: false,
            invalid_len: 0,
            cursor: Cursor {
                position: SourcePosition {
                    offset: 0,
                    line: 1,
                    column: 1,
                },
                previous_cr: None,
            },
        }
    }

    pub(super) fn position(&self) -> SourcePosition { self.cursor.position }

    pub(super) fn cursor(&self) -> Cursor { self.cursor }

    /// A malformed sequence is a boundary for matching. Drain preceding
    /// characters before exposing the error, so lookahead cannot reorder it.
    #[inline]
    pub(super) fn fill(&mut self) -> Result<&[char], LexError> {
        while self.window_len < self.lookahead && !self.eof && self.invalid_len == 0 {
            match self.stream.next_char() {
                Ok(Some(ch)) => {
                    self.window[self.window_len] = ch;
                    self.window_len += 1;
                }
                Ok(None) => self.eof = true,
                Err(LexError::InvalidUtf8) => self.invalid_len = self.stream.skip_invalid(),
                Err(err) => return Err(err),
            }
        }
        Ok(&self.window[..self.window_len])
    }

    /// On an empty window, distinguish a malformed sequence from clean EOF.
    pub(super) fn take_invalid(&mut self) -> Option<SourceSpan> {
        debug_assert_eq!(self.window_len, 0);
        if self.invalid_len == 0 {
            return None;
        }
        let start = self.position();
        self.cursor.position.offset += core::mem::take(&mut self.invalid_len) as u64;
        self.cursor.position.column += 1;
        self.cursor.previous_cr = None;
        Some(SourceSpan {
            start,
            end: self.position(),
        })
    }

    /// Span of one scalar at an offset in the current lookahead window.
    pub(super) fn span_at(&self, offset: usize) -> SourceSpan {
        let mut cursor = self.cursor;
        cursor.advance(self.window[..offset].iter().copied());
        cursor.advance(core::iter::once(self.window[offset]))
    }

    pub(super) fn span(&self, count: usize) -> SourceSpan {
        debug_assert!(count <= self.window_len);
        let mut cursor = self.cursor;
        cursor.advance(self.window[..count].iter().copied())
    }

    #[inline]
    pub(super) fn consume(&mut self, count: usize) -> SourceSpan {
        debug_assert!(count <= self.window_len);
        let span = self.cursor.advance(self.window[..count].iter().copied());
        if count < self.window_len {
            self.window.copy_within(count..self.window_len, 0);
        }
        self.window_len -= count;
        span
    }
}
