//! Bounded lookahead for longest-prefix matching.

use amplify::io::traits::Read;

use crate::config::MAX_SENTINEL_CHARS;
use crate::error::LexError;
use crate::unicode::Utf8StreamReader;

/// Fixed-capacity `N`-character Unicode scalar lookahead window (`1 <= N <=
/// 16`) over [`Utf8StreamReader<R>`].
pub(super) struct LookaheadScanner<R> {
    stream: Utf8StreamReader<R>,
    window: [char; MAX_SENTINEL_CHARS],
    window_len: usize,
    lookahead: usize,
    eof: bool,
}

impl<R: Read> LookaheadScanner<R> {
    #[inline]
    pub(super) const fn new(input: R, lookahead: usize) -> Self {
        Self {
            stream: Utf8StreamReader::new(input),
            window: ['\0'; MAX_SENTINEL_CHARS],
            window_len: 0,
            lookahead,
            eof: false,
        }
    }

    #[inline]
    pub(super) fn fill(&mut self) -> Result<&[char], LexError> {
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
    pub(super) fn consume(&mut self, count: usize) {
        debug_assert!(count <= self.window_len);
        if count < self.window_len {
            self.window.copy_within(count..self.window_len, 0);
        }
        self.window_len -= count;
    }
}
