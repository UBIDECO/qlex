//! Bounded lookahead for longest-prefix matching.

use amplify::io::traits::Read;

use crate::config::{MAX_FALLBACK_CHARS, MAX_SENTINEL_CHARS};
use crate::cursor::Cursor;
use crate::error::{LexError, SourcePosition, SourceSpan};
use crate::unicode::Utf8StreamReader;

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
            cursor: Cursor::new(),
        }
    }

    pub(super) fn position(&self) -> SourcePosition { self.cursor.position() }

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
        self.cursor
            .skip_invalid(core::mem::take(&mut self.invalid_len));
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
