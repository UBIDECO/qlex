//! Pull one output record at a time. A batch holds only layout, the current
//! line's leading whitespace and a descriptor for the staged payload.

use core::iter::FusedIterator;
use core::mem;
use core::num::NonZeroU8;

use super::reader::Located;
use super::{MAX_INDENT_DEPTH, MAX_LEADING_WS_RUNS, PlexToken};
use crate::{
    BracketKind, Config, DecodeStreamError, PostDiagnostic, PostError, PostFailure,
    PostProcessConfig, SourcePosition, SourceSpan, Token, Whitespace,
};

/// One record of the `.plex` stream, in the order the machine yields them.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Output {
    /// A token of the input with the length of its payload, which stays in
    /// the caller's buffer until the machine reads the next record.
    Copy(Token, usize),
    /// A layout or bracket record added by the machine.
    Insert(PlexToken),
}

// The normalized stream is bounded to u32::MAX bytes. Only the start of
// an opener needs storing. Its kind gives us the byte and scalar widths.
// Packing saves 192 KiB at the maximum depth. Fields are read by value.
#[derive(Clone, Copy)]
#[repr(C, packed)]
pub(super) struct BracketFrame {
    kind: BracketKind,
    offset: u32,
    line: u32,
    column: u32,
}

impl BracketFrame {
    const EMPTY: Self = Self {
        kind: BracketKind::Paren,
        offset: 0,
        line: 0,
        column: 0,
    };

    fn new(kind: BracketKind, start: SourcePosition) -> Self {
        Self {
            kind,
            offset: start.offset as u32,
            line: start.line as u32,
            column: start.column as u32,
        }
    }

    fn span(self) -> SourceSpan {
        let start = SourcePosition {
            offset: self.offset.into(),
            line: self.line.into(),
            column: self.column.into(),
        };
        let end = SourcePosition {
            offset: start.offset + self.kind.open_str().len() as u64,
            column: start.column + self.kind.open_str().chars().count() as u64,
            ..start
        };
        SourceSpan { start, end }
    }
}

// Stable Rust array lengths require a usize parameter. Select one stack
// frame size and pass exactly the requested u16 capacity to the machine.
// Keep the large arrays out of the caller's frame even in debug builds.
pub(super) fn with_stack(
    limit: u16,
    run: impl FnOnce(&mut [BracketFrame]) -> Result<(), PostFailure>,
) -> Result<(), PostFailure> {
    #[inline(never)]
    fn reserve<const N: usize>(
        limit: u16,
        run: impl FnOnce(&mut [BracketFrame]) -> Result<(), PostFailure>,
    ) -> Result<(), PostFailure> {
        let mut frames = [BracketFrame::EMPTY; N];
        run(&mut frames[..usize::from(limit)])
    }
    match limit {
        0 => run(&mut []),
        1 => reserve::<1>(limit, run),
        2 => reserve::<2>(limit, run),
        3..=4 => reserve::<4>(limit, run),
        5..=8 => reserve::<8>(limit, run),
        9..=16 => reserve::<16>(limit, run),
        17..=32 => reserve::<32>(limit, run),
        33..=64 => reserve::<64>(limit, run),
        65..=128 => reserve::<128>(limit, run),
        129..=256 => reserve::<256>(limit, run),
        257..=512 => reserve::<512>(limit, run),
        513..=1024 => reserve::<1024>(limit, run),
        1025..=2048 => reserve::<2048>(limit, run),
        2049..=4096 => reserve::<4096>(limit, run),
        4097..=8192 => reserve::<8192>(limit, run),
        8193..=16384 => reserve::<16384>(limit, run),
        16385..=32768 => reserve::<32768>(limit, run),
        _ => reserve::<65535>(limit, run),
    }
}

#[derive(Clone, Copy, Default)]
struct IndentFrame {
    col: u32,
    alt_col: u32,
}

impl IndentFrame {
    fn advance(&mut self, ws: Whitespace, tab: u32) {
        let count = u32::from(ws.count());
        self.alt_col += count;
        match ws {
            Whitespace::Spaces(_) => self.col += count,
            Whitespace::Tabs(_) => self.col = (self.col / tab + count) * tab,
            Whitespace::Newline(_) => unreachable!(),
        }
    }
}

#[derive(Default)]
struct Prefix {
    indent: IndentFrame,
    span: Option<SourceSpan>,
    // A leading block comment ends the indentation prefix without
    // determining whether this line has any code.
    comment: bool,
}

struct Batch {
    logical_newline: bool,
    indent: bool,
    dedents: usize,
    newline: Option<NonZeroU8>,
    runs: [Whitespace; MAX_LEADING_WS_RUNS],
    first: usize,
    end: usize,
    record: Option<Output>,
}

impl Batch {
    fn new() -> Self {
        Self {
            logical_newline: false,
            indent: false,
            dedents: 0,
            newline: None,
            runs: [Whitespace::Spaces(NonZeroU8::MIN); MAX_LEADING_WS_RUNS],
            first: 0,
            end: 0,
            record: None,
        }
    }

    fn pop(&mut self) -> Option<Output> {
        if mem::take(&mut self.logical_newline) {
            return Some(Output::Insert(PlexToken::LogicalNewline));
        }
        if mem::take(&mut self.indent) {
            return Some(Output::Insert(PlexToken::Indent));
        }
        if self.dedents != 0 {
            self.dedents -= 1;
            return Some(Output::Insert(PlexToken::Dedent));
        }
        if let Some(n) = self.newline.take() {
            return Some(Output::Copy(Token::Whitespace(Whitespace::Newline(n)), 0));
        }
        if self.first < self.end {
            let ws = self.runs[self.first];
            self.first += 1;
            return Some(Output::Copy(Token::Whitespace(ws), 0));
        }
        self.first = 0;
        self.end = 0;
        self.record.take()
    }
}

pub(super) struct PushdownMachine<'a, I> {
    pub input: I,
    rules: PostProcessConfig,
    tab: u32,
    brackets: &'a mut [BracketFrame],
    depth: u16,
    indents: [IndentFrame; MAX_INDENT_DEPTH],
    levels: usize,
    prefix: Option<Prefix>,
    // None until the first code token. Comments never change the answer.
    last_punct: Option<bool>,
    lookahead: Option<Located>,
    batch: Batch,
    eof: bool,
    finished: bool,
}

fn diagnostic(error: PostError, span: SourceSpan) -> PostDiagnostic {
    PostDiagnostic {
        error,
        span,
        opener: None,
    }
}

impl<'a, I: Iterator<Item = Result<Located, DecodeStreamError>>> PushdownMachine<'a, I> {
    pub fn new(input: I, config: &Config, brackets: &'a mut [BracketFrame]) -> Self {
        let rules = config.post_process;
        Self {
            input,
            rules,
            tab: config.whitespace.tab.spaces.into(),
            brackets,
            depth: 0,
            indents: [IndentFrame::default(); MAX_INDENT_DEPTH],
            levels: 0,
            prefix: rules.indent.then(Prefix::default),
            last_punct: None,
            lookahead: None,
            batch: Batch::new(),
            eof: false,
            finished: false,
        }
    }

    fn read(&mut self) -> Result<Option<Located>, DecodeStreamError> {
        if let Some(item) = self.lookahead.take() {
            return Ok(Some(item));
        }
        if self.eof {
            return Ok(None);
        }
        let item = self.input.next().transpose()?;
        self.eof = item.is_none();
        Ok(item)
    }

    fn open(&mut self, kind: BracketKind, span: SourceSpan) -> Result<Output, PostDiagnostic> {
        let depth = self.depth;
        let Some(frame) = self.brackets.get_mut(usize::from(depth)) else {
            return Err(diagnostic(PostError::BracketDepthExceeded { max: depth }, span));
        };
        *frame = BracketFrame::new(kind, span.start);
        self.depth += 1;
        Ok(Output::Insert(PlexToken::OpenBracket { kind, depth }))
    }

    fn close(&mut self, kind: BracketKind, span: SourceSpan) -> Result<Output, PostDiagnostic> {
        let Some(depth) = self.depth.checked_sub(1) else {
            return Err(diagnostic(PostError::StrayCloser { found: kind }, span));
        };
        let opener = self.brackets[usize::from(depth)];
        if opener.kind != kind {
            return Err(PostDiagnostic {
                error: PostError::MismatchedCloser {
                    expected: opener.kind,
                    found: kind,
                },
                span,
                opener: Some(opener.span()),
            });
        }
        self.depth = depth;
        Ok(Output::Insert(PlexToken::CloseBracket { kind, depth }))
    }

    fn punct(&mut self, ch: char, mut span: SourceSpan) -> Result<Output, PostFailure> {
        let set = self.rules.brackets;
        // Only punctuation permits lookahead. If the next record has a
        // payload it stays in TokenBuf until we return that record.
        if set.can_start_two_char(ch) &&
            let Some(next) = self.read()?
        {
            if let Token::Punct(other) = next.token {
                if let Some(kind) = set.match_open_2(ch, other) {
                    span.end = next.span.end;
                    return Ok(self.open(kind, span)?);
                }
                if let Some(kind) = set.match_close_2(ch, other) {
                    span.end = next.span.end;
                    return Ok(self.close(kind, span)?);
                }
            }
            self.lookahead = Some(next);
        }
        if let Some(kind) = set.match_open_1(ch) {
            Ok(self.open(kind, span)?)
        } else if let Some(kind) = set.match_close_1(ch) {
            Ok(self.close(kind, span)?)
        } else {
            Ok(Output::Copy(Token::Punct(ch), 0))
        }
    }

    fn layout(&mut self, target: IndentFrame, span: SourceSpan) -> Result<(), PostDiagnostic> {
        let mut levels = self.levels;
        while levels > 0 && self.indents[levels - 1].col > target.col {
            levels -= 1;
        }
        let base = self.indents[..levels].last().copied().unwrap_or_default();
        if target.col > base.col {
            if levels < self.levels {
                return Err(diagnostic(PostError::InvalidDedent, span));
            }
            if target.alt_col <= base.alt_col {
                return Err(diagnostic(PostError::AmbiguousIndentation, span));
            }
            let Some(frame) = self.indents.get_mut(levels) else {
                return Err(diagnostic(PostError::IndentDepthExceeded, span));
            };
            *frame = target;
            self.levels += 1;
            self.batch.indent = true;
        } else {
            if target.alt_col != base.alt_col {
                return Err(diagnostic(PostError::AmbiguousIndentation, span));
            }
            self.batch.dedents = self.levels - levels;
            self.levels = levels;
        }
        self.batch.logical_newline = self.last_punct.is_some();
        Ok(())
    }

    fn prepare(&mut self) -> Result<(), PostFailure> {
        while let Some(item) = self.read()? {
            let record = match item.token {
                Token::Whitespace(Whitespace::Newline(n))
                    if self.rules.indent && self.depth == 0 =>
                {
                    if self.batch.newline.is_some() || self.batch.end != 0 {
                        // Drain an earlier blank line before starting this one.
                        self.lookahead = Some(item);
                        return Ok(());
                    }
                    self.prefix = Some(Prefix::default());
                    self.batch.newline = Some(n);
                    continue;
                }
                Token::Whitespace(ws) => {
                    if let Some(prefix) = &mut self.prefix {
                        if self.batch.end == MAX_LEADING_WS_RUNS {
                            return Err(diagnostic(
                                PostError::LeadingWhitespaceExceeded,
                                item.span,
                            )
                            .into());
                        }
                        self.batch.runs[self.batch.end] = ws;
                        self.batch.end += 1;
                        if !prefix.comment {
                            prefix.indent.advance(ws, self.tab);
                            prefix.span.get_or_insert(item.span).end = item.span.end;
                        }
                        continue;
                    }
                    Output::Copy(item.token, 0)
                }
                Token::Comment(_) => {
                    if let Some(prefix) = &mut self.prefix {
                        prefix.comment = true;
                    }
                    Output::Copy(item.token, item.len)
                }
                code => {
                    let punct = matches!(code, Token::Punct(_));
                    let continued = self.rules.punct_continuation &&
                        self.last_punct.is_some_and(|last| last || punct);
                    if let Some(prefix) = self.prefix.take() &&
                        !continued
                    {
                        self.layout(prefix.indent, prefix.span.unwrap_or(item.span))?;
                    }
                    self.last_punct = Some(punct);
                    match code {
                        Token::Punct(ch) => self.punct(ch, item.span)?,
                        _ => Output::Copy(code, item.len),
                    }
                }
            };
            self.batch.record = Some(record);
            return Ok(());
        }

        if self.depth != 0 {
            let frame = self.brackets[usize::from(self.depth - 1)];
            return Err(
                diagnostic(PostError::UnclosedBracket { kind: frame.kind }, frame.span()).into()
            );
        }
        if self.rules.indent && self.last_punct.take().is_some() {
            self.batch.logical_newline = true;
            self.batch.dedents = self.levels;
        }
        Ok(())
    }
}

impl<I: Iterator<Item = Result<Located, DecodeStreamError>>> Iterator for PushdownMachine<'_, I> {
    type Item = Result<Output, PostFailure>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        if let Some(record) = self.batch.pop() {
            return Some(Ok(record));
        }
        if let Err(error) = self.prepare() {
            self.finished = true;
            return Some(Err(error));
        }
        let record = self.batch.pop();
        self.finished = record.is_none();
        record.map(Ok)
    }
}

impl<I: Iterator<Item = Result<Located, DecodeStreamError>>> FusedIterator
    for PushdownMachine<'_, I>
{
}
