//! Shared framing and record validation for the decoder and post-processor.

use amplify::confined::U32MAX;
use amplify::io::traits::{Read, Write};
use amplify::io::{ConfinedIoError, ErrorKind, IoError, LargeReader, LargeWriter};
use strict_encoding::{ReadRaw, StrictDecode, StrictReader};

use super::validate::read_payload;
use crate::TokenBuf;
use crate::config::Config;
use crate::error::DecodeStreamError;
use crate::header::{QlexHeader, StreamFormat};
use crate::post::PlexToken;
use crate::sentinel::SentinelTable;
use crate::token::Token;

pub(crate) struct StreamReader<R> {
    input: Option<LargeReader<R>>,
    format: StreamFormat,
    prev_tag: Option<u8>,
}

impl<R: Read> StreamReader<R> {
    pub(crate) fn new(
        input: R,
        config: &Config,
        format: StreamFormat,
    ) -> Result<Self, DecodeStreamError> {
        let mut reader = StrictReader::stream::<U32MAX>(input);
        let header = QlexHeader::strict_decode(&mut reader)?;
        if header.name != config.name {
            return Err(DecodeStreamError::HeaderNameMismatch {
                expected: config.name.clone(),
                found: header.name,
            });
        }
        if header.version != config.version {
            return Err(DecodeStreamError::HeaderVersionMismatch {
                expected: config.version,
                found: header.version,
            });
        }
        Ok(Self {
            input: Some(reader.unbox()),
            format,
            prev_tag: None,
        })
    }

    /// Reads the tag of the next record and checks it against the format
    /// and the preceding tag. Returns the tag and the input to decode the
    /// record from with [`read_token`] or [`read_plex`], or `None` at the end
    /// of the stream.
    pub(crate) fn next_tag(
        &mut self,
    ) -> Result<Option<(u8, &mut LargeReader<R>)>, DecodeStreamError> {
        if let Some(input) = self.input.take_if(|input| input.is_exhausted()) {
            // The confinement bound may coincide with a clean EOF.
            probe_exhausted_eof(&mut input.release())?;
        }
        let probed = self.input.as_mut().map(probe_next_tag_byte).transpose()?;
        let Some(tag) = probed.flatten() else {
            self.input = None;
            return Ok(None);
        };

        if PlexToken::is_tag(tag) && self.format == StreamFormat::Qlex {
            return Err(DecodeStreamError::UnexpectedPlexToken { tag });
        }
        if self.prev_tag == Some(tag) &&
            !matches!(
                tag,
                Token::TAG_PUNCT |
                    PlexToken::TAG_DEDENT |
                    PlexToken::TAG_OPEN_BRACKET |
                    PlexToken::TAG_CLOSE_BRACKET
            )
        {
            return Err(DecodeStreamError::ConsecutiveSameToken { tag });
        }
        self.prev_tag = Some(tag);
        Ok(self.input.as_mut().map(|input| (tag, input)))
    }
}

/// Decodes the lexical token which starts with `tag` and stages its payload
/// in `buf`. Returns the token with the length of the validated payload,
/// which stays in `buf` until the next record is read.
pub(crate) fn read_token(
    tag: u8,
    input: &mut impl ReadRaw,
    config: &Config,
    sentinels: &SentinelTable,
    buf: &mut TokenBuf,
) -> Result<(Token, usize), DecodeStreamError> {
    let token = Token::strict_decode(&mut PrependByte {
        first: Some(tag),
        rest: &mut *input,
    })?;
    let len = read_payload(token, input, config, sentinels, buf)?;
    Ok((token, len))
}

/// Decodes the post-processing record which starts with `tag`.
pub(crate) fn read_plex(tag: u8, input: &mut impl ReadRaw) -> Result<PlexToken, DecodeStreamError> {
    Ok(PlexToken::strict_decode(&mut PrependByte {
        first: Some(tag),
        rest: input,
    })?)
}

/// Prepends an already-probed tag byte onto an inner [`ReadRaw`] source so
/// [`StrictDecode`] remains the single decoding authority without
/// misclassifying mid-token EOF as clean stream EOF.
struct PrependByte<'a, R> {
    first: Option<u8>,
    rest: &'a mut R,
}

impl<R: ReadRaw> ReadRaw for PrependByte<'_, R> {
    #[inline]
    fn read_raw_buf<const MAX_LEN: usize>(&mut self, buf: &mut [u8]) -> Result<(), IoError> {
        if buf.len() > MAX_LEN {
            return Err(ConfinedIoError::Oversize {
                count: buf.len(),
                max: MAX_LEN,
            }
            .into());
        }
        let Some((head, tail)) = buf.split_first_mut() else {
            return Ok(());
        };
        if let Some(byte) = self.first.take() {
            *head = byte;
            if !tail.is_empty() {
                self.rest.read_raw_buf::<MAX_LEN>(tail)?;
            }
            Ok(())
        } else {
            self.rest.read_raw_buf::<MAX_LEN>(buf)
        }
    }
}

/// Probes 1 byte from a released inner stream after [`LargeReader`] reaches
/// exact `U32MAX` bytes, succeeding on clean EOF (`Ok(0)`) and returning
/// [`ConfinedIoError::Oversize`] if any trailing byte remains.
#[inline]
fn probe_exhausted_eof<R: Read>(inner: &mut R) -> Result<(), DecodeStreamError> {
    let mut probe = [0u8; 1];
    loop {
        match inner.read(&mut probe) {
            Ok(0) => return Ok(()),
            Ok(extra) => {
                return Err(DecodeStreamError::Io(
                    ConfinedIoError::Oversize {
                        count: U32MAX.saturating_add(extra),
                        max: U32MAX,
                    }
                    .into(),
                ));
            }
            Err(ref err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(DecodeStreamError::Io(err)),
        }
    }
}

/// Probes the leading 1-byte token wire tag at a token boundary, returning
/// `Ok(None)` at clean EOF or `Ok(Some(tag))` when another token follows.
#[inline]
fn probe_next_tag_byte<R: Read>(
    large: &mut LargeReader<R>,
) -> Result<Option<u8>, DecodeStreamError> {
    let mut tag_buf = [0u8; 1];
    loop {
        match large.read(&mut tag_buf) {
            Ok(0) => return Ok(None),
            Ok(1) => return Ok(Some(tag_buf[0])),
            Ok(_) => {
                return Err(DecodeStreamError::Io(IoError::from_kind(ErrorKind::InvalidData)));
            }
            Err(ref err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(DecodeStreamError::Io(err)),
        }
    }
}

/// Flushes `writer` while retrying [`ErrorKind::Interrupted`].
#[inline]
pub(crate) fn flush_retry_interrupted<W: Write>(
    writer: &mut LargeWriter<W>,
) -> Result<(), IoError> {
    loop {
        match writer.flush() {
            Err(ref err) if err.kind() == ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}
