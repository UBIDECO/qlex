//! Associate validated lexical records with positions in the normalized source.

use core::iter::{once, repeat_n};

use amplify::confined::U32MAX;
use amplify::io::ConfinedIoError;
use amplify::io::traits::Read;

use crate::cursor::Cursor;
use crate::decoder::{StreamReader, payload_markers, read_token};
use crate::{
    Config, DecodeStreamError, SentinelTable, SourceSpan, StreamFormat, Token, TokenBuf, Whitespace,
};

#[derive(Copy, Clone, Debug)]
pub(super) struct Located {
    pub token: Token,
    pub len: usize,
    pub span: SourceSpan,
}

pub(super) struct Reader<'a, R> {
    stream: StreamReader<R>,
    cursor: Cursor,
    config: &'a Config,
    sentinels: &'a SentinelTable,
    pub buf: &'a mut TokenBuf,
}

impl<'a, R: Read> Reader<'a, R> {
    pub fn new(
        input: R,
        config: &'a Config,
        sentinels: &'a SentinelTable,
        buf: &'a mut TokenBuf,
    ) -> Result<Self, DecodeStreamError> {
        Ok(Self {
            stream: StreamReader::new(input, config, StreamFormat::Qlex)?,
            cursor: Cursor::new(),
            config,
            sentinels,
            buf,
        })
    }

    fn read(&mut self) -> Result<Option<Located>, DecodeStreamError> {
        let Some((tag, input)) = self.stream.next_tag()? else {
            return Ok(None);
        };
        let (token, len) = read_token(tag, input, self.config, self.sentinels, self.buf)?;
        let span = match token {
            Token::Punct(ch) => self.cursor.advance(once(ch)),
            Token::Whitespace(Whitespace::Newline(n)) => {
                let nl = self
                    .config
                    .whitespace
                    .canonical_newline()
                    .expect("validated newline");
                self.cursor
                    .advance(repeat_n(nl, n.get().into()).flat_map(str::chars))
            }
            Token::Whitespace(ws) => self.cursor.advance(repeat_n(' ', ws.count().into())),
            _ => {
                let (before, after) = payload_markers(token, self.config, self.sentinels)?;
                let text = core::str::from_utf8(&self.buf[..len])?;
                self.cursor
                    .advance(before.chars().chain(text.chars()).chain(after.chars()))
            }
        };
        // A decoded stream is confined too. This also bounds the start of
        // every nonempty opener (including its one-based line and column).
        if span.end.offset > U32MAX as u64 {
            return Err(DecodeStreamError::Io(
                ConfinedIoError::Oversize {
                    count: usize::try_from(span.end.offset).unwrap_or(usize::MAX),
                    max: U32MAX,
                }
                .into(),
            ));
        }
        Ok(Some(Located { token, len, span }))
    }
}

impl<R: Read> Iterator for Reader<'_, R> {
    type Item = Result<Located, DecodeStreamError>;

    fn next(&mut self) -> Option<Self::Item> { self.read().transpose() }
}
