//! Token boundaries, end-of-stream detection and interrupted I/O.

use amplify::confined::U32MAX;
use amplify::io::traits::{Read, Write};
use amplify::io::{ConfinedIoError, ErrorKind, IoError, LargeReader, LargeWriter};
use strict_encoding::{DecodeError, ReadRaw, StrictDecode};

use crate::error::DecodeStreamError;
use crate::token::Token;

/// Decode the full token tag, including the byte consumed by the EOF probe.
pub(super) fn read_token(first: u8, rest: &mut impl ReadRaw) -> Result<Token, DecodeError> {
    Token::strict_decode(&mut PrependByte {
        first: Some(first),
        rest,
    })
}

/// Prepends an already-probed tag byte onto an inner [`ReadRaw`] source so
/// [`Token::strict_decode`] remains the single decoding authority without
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
pub(super) fn probe_exhausted_eof<R: Read>(inner: &mut R) -> Result<(), DecodeStreamError> {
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
pub(super) fn probe_next_tag_byte<R: Read>(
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
pub(super) fn flush_retry_interrupted<W: Write>(
    writer: &mut LargeWriter<W>,
) -> Result<(), DecodeStreamError> {
    loop {
        match writer.flush() {
            Ok(()) => return Ok(()),
            Err(ref err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(DecodeStreamError::Io(err)),
        }
    }
}
