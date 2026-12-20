//! Exercise exact and overflowing u32 stream lengths without storing the
//! streams.

use amplify::confined::U32MAX;
use amplify::io::traits::Read;
use amplify::io::{ConfinedIoError, IoError, IoResult, NullIo};
use amplify::num::u4;

use super::write_header;
use crate::MAX_TOKEN_LEN;
use crate::config::{
    CommentsConfig, Config, Limit, StringConfig, StringRules, WhitespaceConfig, delim_from_str,
};
use crate::decoder::Decoder;
use crate::error::DecodeStreamError;
use crate::header::{AsciiName, LangName, Version};
use crate::test_support::with_token_buf;

/// Streams `4095` blocks of (`String(1 MiB)` + `Newline(1)`) plus one final
/// `String` token whose reconstructed output reaches exact `U32MAX` bytes
/// (`4_294_967_295` B) while keeping `.qlex` input strictly below `U32MAX`,
/// plus `trailing` wire bytes.
struct ExactOutputStream<'a> {
    header: [u8; 8],
    pos: u64,
    blocks_end: u64,
    final_hdr: [u8; 4],
    final_end: u64,
    trailing: &'a [u8],
}

impl<'a> ExactOutputStream<'a> {
    const BLOCK_WIRE_LEN: u64 = 4 + (MAX_TOKEN_LEN as u64) + 2;
    const BLOCK_OUT_LEN: u64 = 6 + (MAX_TOKEN_LEN as u64) + 1;

    fn new(cfg: &Config, trailing: &'a [u8]) -> Self {
        let mut header = [0u8; 8];
        assert_eq!(write_header(cfg, &mut header), 8);
        let blocks = (u32::MAX as u64) / Self::BLOCK_OUT_LEN; // 4095
        let rem_out = (u32::MAX as u64) - blocks * Self::BLOCK_OUT_LEN; // 1_019_910
        let final_payload = (rem_out - 6) as u32; // 1_019_904 <= MAX_TOKEN_LEN
        let le = final_payload.to_le_bytes();
        let blocks_end = 8 + blocks * Self::BLOCK_WIRE_LEN;
        Self {
            header,
            pos: 0,
            blocks_end,
            final_hdr: [0x50, le[0], le[1], le[2]],
            final_end: blocks_end + 4 + u64::from(final_payload),
            trailing,
        }
    }
}

impl Read for ExactOutputStream<'_> {
    fn read(&mut self, dst: &mut [u8]) -> IoResult<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        if self.pos < 8 {
            let off = self.pos as usize;
            let n = dst.len().min(8 - off);
            dst[..n].copy_from_slice(&self.header[off..off + n]);
            self.pos += n as u64;
            return Ok(n);
        }
        if self.pos < self.blocks_end {
            let rel = (self.pos - 8) % Self::BLOCK_WIRE_LEN;
            if rel < 4 {
                const SHDR: [u8; 4] = [0x50, 0x00, 0x00, 0x10];
                let off = rel as usize;
                let n = dst.len().min(4 - off);
                dst[..n].copy_from_slice(&SHDR[off..off + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            let payload_end = 4 + MAX_TOKEN_LEN as u64;
            if rel < payload_end {
                let rem = (payload_end - rel) as usize;
                let n = dst.len().min(rem);
                dst[..n].fill(b's');
                self.pos += n as u64;
                return Ok(n);
            }
            const NL: [u8; 2] = [0x41, 1];
            let off = (rel - payload_end) as usize;
            let n = dst.len().min(2 - off);
            dst[..n].copy_from_slice(&NL[off..off + n]);
            self.pos += n as u64;
            return Ok(n);
        }
        if self.pos < self.blocks_end + 4 {
            let off = (self.pos - self.blocks_end) as usize;
            let n = dst.len().min(4 - off);
            dst[..n].copy_from_slice(&self.final_hdr[off..off + n]);
            self.pos += n as u64;
            return Ok(n);
        }
        if self.pos < self.final_end {
            let rem = (self.final_end - self.pos) as usize;
            let n = dst.len().min(rem);
            dst[..n].fill(b's');
            self.pos += n as u64;
            return Ok(n);
        }
        let trail_off = (self.pos - self.final_end) as usize;
        if trail_off < self.trailing.len() {
            let rem = &self.trailing[trail_off..];
            let n = dst.len().min(rem.len());
            dst[..n].copy_from_slice(&rem[..n]);
            self.pos += n as u64;
            return Ok(n);
        }
        Ok(0)
    }
}

/// Generates a lexical stream of exactly `U32MAX` bytes (plus `trailing`
/// bytes), using 1 MiB `#` single-line comments so output stays strictly below
/// `U32MAX`.
struct ExactInputStream<'a> {
    header: [u8; 8],
    pos: u64,
    blocks_end: u64,
    final_hdr: [u8; 4],
    final_end: u64,
    trailing: &'a [u8],
    expected_out: u64,
}

impl<'a> ExactInputStream<'a> {
    const BLOCK_LEN: u64 = 4 + (MAX_TOKEN_LEN as u64) + 2; // 1_048_582
    const BLOCK_OUT: u64 = 1 + (MAX_TOKEN_LEN as u64) + 1; // 1_048_578

    fn new(cfg: &Config, trailing: &'a [u8]) -> Self {
        let mut header = [0u8; 8];
        assert_eq!(write_header(cfg, &mut header), 8);
        let avail = (u32::MAX as u64) - 8;
        let blocks = avail / Self::BLOCK_LEN; // 4095
        let rem = avail % Self::BLOCK_LEN; // 1_023_997
        let final_payload = (rem - 4) as u32;
        let le = final_payload.to_le_bytes();
        Self {
            header,
            pos: 0,
            blocks_end: 8 + blocks * Self::BLOCK_LEN,
            final_hdr: [0x31, le[0], le[1], le[2]],
            final_end: u32::MAX as u64,
            trailing,
            expected_out: blocks * Self::BLOCK_OUT + 1 + u64::from(final_payload),
        }
    }
}

impl Read for ExactInputStream<'_> {
    fn read(&mut self, dst: &mut [u8]) -> IoResult<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        if self.pos < 8 {
            let off = self.pos as usize;
            let n = dst.len().min(8 - off);
            dst[..n].copy_from_slice(&self.header[off..off + n]);
            self.pos += n as u64;
            return Ok(n);
        }
        if self.pos < self.blocks_end {
            let rel = (self.pos - 8) % Self::BLOCK_LEN;
            if rel < 4 {
                const CHDR: [u8; 4] = [0x31, 0x00, 0x00, 0x10];
                let off = rel as usize;
                let n = dst.len().min(4 - off);
                dst[..n].copy_from_slice(&CHDR[off..off + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            let payload_end = 4 + MAX_TOKEN_LEN as u64;
            if rel < payload_end {
                let rem_in_payload = (payload_end - rel) as usize;
                let n = dst.len().min(rem_in_payload);
                dst[..n].fill(b'a');
                self.pos += n as u64;
                return Ok(n);
            }
            const NL: [u8; 2] = [0x41, 1];
            let off = (rel - payload_end) as usize;
            let n = dst.len().min(2 - off);
            dst[..n].copy_from_slice(&NL[off..off + n]);
            self.pos += n as u64;
            return Ok(n);
        }
        if self.pos < self.blocks_end + 4 {
            let off = (self.pos - self.blocks_end) as usize;
            let n = dst.len().min(4 - off);
            dst[..n].copy_from_slice(&self.final_hdr[off..off + n]);
            self.pos += n as u64;
            return Ok(n);
        }
        if self.pos < self.final_end {
            let rem = (self.final_end - self.pos) as usize;
            let n = dst.len().min(rem);
            dst[..n].fill(b'z');
            self.pos += n as u64;
            return Ok(n);
        }
        let trail_off = (self.pos - self.final_end) as usize;
        if trail_off < self.trailing.len() {
            let rem = &self.trailing[trail_off..];
            let n = dst.len().min(rem.len());
            dst[..n].copy_from_slice(&rem[..n]);
            self.pos += n as u64;
            return Ok(n);
        }
        Ok(0)
    }
}

fn u32max_test_config() -> Config {
    let mut strings = StringRules::new();
    strings
        .insert(AsciiName::try_from_str("s").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(0),
            delim: delim_from_str("'''").unwrap(),
            limit: Limit::MAX,
            multiline: true,
            newline_unindent: false,
            escape: None,
        })
        .unwrap();
    Config {
        name: LangName::try_from_str("a").unwrap(),
        version: Version::new(1, 0, 0),
        whitespace: WhitespaceConfig::default(),
        strings,
        comments: CommentsConfig {
            singleline: delim_from_str("#").unwrap().into(),
            doc_singleline: Default::default(),
            multiline: Default::default(),
            doc_multiline: Default::default(),
        },
        post_process: Default::default(),
    }
}

#[test]
fn exact_u32max_output_succeeds() {
    let cfg = u32max_test_config();
    let decoder = Decoder::new(cfg.clone()).unwrap();
    with_token_buf(|buf| {
        let ok_out = decoder
            .decode(ExactOutputStream::new(&cfg, &[]), NullIo, buf)
            .unwrap();
        assert_eq!(ok_out, u64::from(u32::MAX));
    });
}

#[test]
fn u32max_plus_one_output_rejected() {
    let cfg = u32max_test_config();
    let decoder = Decoder::new(cfg.clone()).unwrap();
    with_token_buf(|buf| {
        let err_out = decoder
            .decode(ExactOutputStream::new(&cfg, &[0x41, 1]), NullIo, buf)
            .unwrap_err();
        assert_eq!(
            err_out,
            DecodeStreamError::Io(IoError::from(ConfinedIoError::Oversize {
                count: U32MAX.saturating_add(1),
                max: U32MAX,
            }))
        );
    });
}

#[test]
fn exact_u32max_input_succeeds_via_release_probe() {
    let cfg = u32max_test_config();
    let decoder = Decoder::new(cfg.clone()).unwrap();
    with_token_buf(|buf| {
        let exact_in = ExactInputStream::new(&cfg, &[]);
        let expected_exact_out = exact_in.expected_out;
        let written_exact = decoder.decode(exact_in, NullIo, buf).unwrap();
        assert_eq!(written_exact, expected_exact_out);
    });
}

#[test]
fn u32max_plus_one_input_rejected_via_release_probe() {
    let cfg = u32max_test_config();
    let decoder = Decoder::new(cfg.clone()).unwrap();
    with_token_buf(|buf| {
        let err_in = decoder
            .decode(ExactInputStream::new(&cfg, &[0x41]), NullIo, buf)
            .unwrap_err();
        assert_eq!(
            err_in,
            DecodeStreamError::Io(IoError::from(ConfinedIoError::Oversize {
                count: U32MAX.saturating_add(1),
                max: U32MAX,
            }))
        );
    });
}
