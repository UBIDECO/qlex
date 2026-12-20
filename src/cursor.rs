//! Source positions shared by the lexer and normalized record reader.

use crate::{SourcePosition, SourceSpan};

/// Advance only when consuming input. A CR and its following LF can belong
/// to separate tokens, even when the lexer recognizes both as newlines.
#[derive(Copy, Clone)]
pub(crate) struct Cursor {
    position: SourcePosition,
    previous_cr: Option<SourcePosition>,
}

impl Cursor {
    pub(crate) const fn new() -> Self {
        Self {
            position: SourcePosition {
                offset: 0,
                line: 1,
                column: 1,
            },
            previous_cr: None,
        }
    }

    pub(crate) fn position(&self) -> SourcePosition { self.position }

    pub(crate) fn skip_invalid(&mut self, len: usize) {
        self.position.offset += len as u64;
        self.position.column += 1;
        self.previous_cr = None;
    }

    pub(crate) fn advance(&mut self, chars: impl Iterator<Item = char>) -> SourceSpan {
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
    pub(crate) fn span_at(mut self, bytes: &[u8], offset: usize) -> SourceSpan {
        let text = core::str::from_utf8(bytes).expect("staged Unicode scalars");
        let (before, rest) = text.split_at(text.floor_char_boundary(offset));
        self.advance(before.chars());
        self.advance(rest.chars().take(1))
    }
}
