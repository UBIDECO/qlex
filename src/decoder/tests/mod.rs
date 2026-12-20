mod plex;
mod stream_limits;

use core::num::NonZeroU32;

use amplify::confined;
use amplify::io::traits::{Read, Write};
use amplify::io::{ErrorKind, IoError, IoResult, NullIo};
use amplify::num::{u2, u4};
use strict_encoding::{DecodeError, StrictEncode, StrictWriter, WriteRaw};

use super::Decoder;
use crate::MAX_TOKEN_LEN;
use crate::config::{
    CommentsConfig, Config, DelimPair, Limit, StringConfig, StringRules, TabConfig,
    WhitespaceConfig, delim_from_str,
};
use crate::error::{ConfigError, DecodeStreamError};
use crate::header::{AsciiName, LangName, QlexHeader, Version};
use crate::lexer::Lexer;
use crate::test_support::{build_parseltongue_config, with_token_buf};
use crate::token::{Comment, Token};

fn write_header(config: &Config, buf: &mut [u8]) -> usize {
    let cursor = config
        .header()
        .strict_encode(StrictWriter::buffer::<264>())
        .unwrap()
        .unbox()
        .release();
    let written = usize::try_from(cursor.position()).unwrap();
    buf[..written].copy_from_slice(&cursor.into_inner()[..written]);
    written
}

/// Chunked reader yielding at most `step` bytes per call and optionally
/// injecting one `ErrorKind::Interrupted` before every read.
struct StepReader<'a> {
    src: &'a [u8],
    step: usize,
    inject_interrupted: bool,
    interrupted_pending: bool,
}

impl<'a> StepReader<'a> {
    const fn new(src: &'a [u8], step: usize, inject_interrupted: bool) -> Self {
        Self {
            src,
            step,
            inject_interrupted,
            interrupted_pending: inject_interrupted,
        }
    }
}

impl Read for StepReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if self.inject_interrupted && self.interrupted_pending {
            self.interrupted_pending = false;
            return Err(IoError::from_kind(ErrorKind::Interrupted));
        }
        self.interrupted_pending = self.inject_interrupted;
        if self.src.is_empty() || buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(self.step).min(self.src.len());
        buf[..n].copy_from_slice(&self.src[..n]);
        self.src = &self.src[n..];
        Ok(n)
    }
}

/// Chunked writer accepting at most `step` bytes per call and injecting
/// `Interrupted` on both `write` and `flush`.
struct InterruptingSliceWriter<'a> {
    dst: &'a mut [u8],
    pos: usize,
    step: usize,
    interrupted_pending: bool,
    flush_interrupted_pending: bool,
    flushed: bool,
}

impl<'a> InterruptingSliceWriter<'a> {
    fn new(dst: &'a mut [u8], step: usize) -> Self {
        Self {
            dst,
            pos: 0,
            step,
            interrupted_pending: true,
            flush_interrupted_pending: true,
            flushed: false,
        }
    }
}

impl Write for InterruptingSliceWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> IoResult<usize> {
        if self.interrupted_pending {
            self.interrupted_pending = false;
            return Err(IoError::from_kind(ErrorKind::Interrupted));
        }
        self.interrupted_pending = true;
        if buf.is_empty() {
            return Ok(0);
        }
        let avail = self.dst.len() - self.pos;
        if avail == 0 {
            return Err(IoError::from_kind(ErrorKind::WriteZero));
        }
        let n = buf.len().min(self.step).min(avail);
        self.dst[self.pos..self.pos + n].copy_from_slice(&buf[..n]);
        self.pos += n;
        Ok(n)
    }

    fn flush(&mut self) -> IoResult<()> {
        if self.flush_interrupted_pending {
            self.flush_interrupted_pending = false;
            return Err(IoError::from_kind(ErrorKind::Interrupted));
        }
        self.flushed = true;
        Ok(())
    }
}

/// Zero-allocation synthetic `Read` yielding `prefix` + `repeat` copies of
/// `fill` + `suffix`.
struct SyntheticStream<'a> {
    prefix: &'a [u8],
    fill: u8,
    repeat_rem: usize,
    suffix: &'a [u8],
}

impl Read for SyntheticStream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if !self.prefix.is_empty() {
            let n = buf.len().min(self.prefix.len());
            buf[..n].copy_from_slice(&self.prefix[..n]);
            self.prefix = &self.prefix[n..];
            return Ok(n);
        }
        if self.repeat_rem > 0 {
            let n = buf.len().min(self.repeat_rem);
            buf[..n].fill(self.fill);
            self.repeat_rem -= n;
            return Ok(n);
        }
        if !self.suffix.is_empty() {
            let n = buf.len().min(self.suffix.len());
            buf[..n].copy_from_slice(&self.suffix[..n]);
            self.suffix = &self.suffix[n..];
            return Ok(n);
        }
        Ok(0)
    }
}

#[test]
fn decoder_owns_config_by_value_getters_and_validates_on_construction() {
    let cfg = build_parseltongue_config();
    let decoder = Decoder::try_from(cfg.clone()).unwrap();
    assert_eq!(decoder.config(), &cfg);
    assert_eq!(decoder.clone(), decoder);
    assert_eq!(decoder.into_config(), cfg);

    let mut bad_cfg = build_parseltongue_config();
    bad_cfg.whitespace.tab = TabConfig::new(0, true);
    assert_eq!(Decoder::new(bad_cfg), Err(ConfigError::ZeroTabSpaces));

    let mut dup_id = build_parseltongue_config();
    dup_id
        .strings
        .insert(AsciiName::try_from_str("dup").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(0),
            delim: delim_from_str("~").unwrap(),
            limit: Limit::BITS_8,
            multiline: false,
            newline_unindent: false,
            escape: None,
        })
        .unwrap();
    assert_eq!(Decoder::new(dup_id), Err(ConfigError::DuplicateStringId { id: u4::with(0) }));
}

#[test]
fn parseltongue_roundtrip_all_tokens_chunked_interrupted_and_idempotent() {
    let cfg = build_parseltongue_config();
    let lexer = Lexer::new(cfg.clone()).unwrap();
    let decoder = Decoder::new(cfg).unwrap();

    with_token_buf(|buf| {
        // 1. Empty source -> 19-byte header -> 0 reconstructed bytes.
        let mut qlex_empty = [0u8; 32];
        let qlen_empty = lexer
            .lex(&b""[..], &mut qlex_empty[..], buf, NonZeroU32::MIN, |d| panic!("{d:?}"))
            .unwrap() as usize;
        let mut restored_empty = [0u8; 8];
        let dlen_empty = decoder
            .decode(&qlex_empty[..qlen_empty], &mut restored_empty[..], buf)
            .unwrap();
        assert_eq!(dlen_empty, 0);

        // 2. Comprehensive ParselTongue source exercising every token &
        //    subtype.
        let src = concat!(
            "--- doc line\n",
            "-- regular line\n\r",
            "{-- doc block --}\t{- block -}\n",
            "let _λ1 = 'a\\'b' + \"c\\\"d\\\\\\nline2\" + `raw\\`bt` + \"\"\"\n",
            "    triple \\\"\"\" line1\n",
            "      indented 🦀漢\n",
            "    \"\"\"\n",
            "foo--inline\n",
            "a+-{--adj--}b x\"str\"y '' \"\" \"\"\"\"\"\" {- -} --"
        );

        // Expected normalized output (`\n\r` -> `\n`, `\t` -> 4 spaces,
        // `"""` unindented by 4 cols).
        let expected = concat!(
            "--- doc line\n",
            "-- regular line\n",
            "{-- doc block --}    {- block -}\n",
            "let _λ1 = 'a\\'b' + \"c\\\"d\\\\\\nline2\" + `raw\\`bt` + \"\"\"\n",
            "triple \\\"\"\" line1\n",
            "  indented 🦀漢\n",
            "\"\"\"\n",
            "foo--inline\n",
            "a+-{--adj--}b x\"str\"y '' \"\" \"\"\"\"\"\" {- -} --"
        );

        let mut qlex = [0u8; 1024];
        let qlen = lexer
            .lex(src.as_bytes(), &mut qlex[..], buf, NonZeroU32::MIN, |d| panic!("{d:?}"))
            .unwrap() as usize;

        let mut restored = [0u8; 1024];
        let dlen = decoder
            .decode(&qlex[..qlen], &mut restored[..], buf)
            .unwrap() as usize;
        assert_eq!(core::str::from_utf8(&restored[..dlen]).unwrap(), expected);

        // 1-byte-at-a-time streaming with `ErrorKind::Interrupted` on both
        // Read and Write/flush.
        let mut restored_chunked = [0u8; 1024];
        let mut writer = InterruptingSliceWriter::new(&mut restored_chunked[..], 1);
        let dlen_chunked = decoder
            .decode(StepReader::new(&qlex[..qlen], 1, true), &mut writer, buf)
            .unwrap() as usize;
        assert!(writer.flushed);
        assert_eq!(dlen_chunked, dlen);
        assert_eq!(&restored_chunked[..dlen_chunked], expected.as_bytes());

        // Re-lexing reconstructed source produces byte-for-byte identical
        // `.qlex` output.
        let mut qlex_again = [0u8; 1024];
        let qlen_again = lexer
            .lex(&restored[..dlen], &mut qlex_again[..], buf, NonZeroU32::MIN, |d| panic!("{d:?}"))
            .unwrap() as usize;
        assert_eq!(&qlex_again[..qlen_again], &qlex[..qlen]);

        #[cfg(feature = "std")]
        {
            let mut std_out = std::vec::Vec::new();
            let n_std = decoder
                .decode_std(std::io::Cursor::new(&qlex[..qlen]), &mut std_out, buf)
                .unwrap() as usize;
            assert_eq!(n_std, expected.len());
            assert_eq!(std_out.as_slice(), expected.as_bytes());
        }

        #[cfg(feature = "cli")]
        {
            let toml_cfg: Config = toml::from_str(crate::test_support::PARSELTONGUE_TOML).unwrap();
            let toml_dec = Decoder::new(toml_cfg).unwrap();
            let mut toml_restored = [0u8; 1024];
            let n_toml = toml_dec
                .decode(&qlex[..qlen], &mut toml_restored[..], buf)
                .unwrap() as usize;
            assert_eq!(&toml_restored[..n_toml], expected.as_bytes());
        }
    });
}

#[test]
fn whitespace_tab_join_and_canonical_newline_modes() {
    with_token_buf(|buf| {
        let mut qlex = [0u8; 128];
        let mut out = [0u8; 1024];

        // 1. tab.join == true: "  \t " -> Spaces(7) -> "       "; Tabs(1)
        //    rejected.
        let cfg_join = build_parseltongue_config();
        let lex_join = Lexer::new(cfg_join.clone()).unwrap();
        let dec_join = Decoder::new(cfg_join.clone()).unwrap();

        let qn = lex_join
            .lex(&b"  \t "[..], &mut qlex[..], buf, NonZeroU32::MIN, |d| panic!("{d:?}"))
            .unwrap() as usize;
        let dn = dec_join.decode(&qlex[..qn], &mut out[..], buf).unwrap() as usize;
        assert_eq!(&out[..dn], b"       ");

        let hdr_len = write_header(&cfg_join, &mut qlex);
        qlex[hdr_len..hdr_len + 2].copy_from_slice(&[0x43, 1]);
        assert_eq!(
            dec_join.decode(&qlex[..hdr_len + 2], &mut out[..], buf),
            Err(DecodeStreamError::UnexpectedTabs)
        );

        // 2. tab.join == false: "  \t\t " -> Spaces(2), Tabs(2), Spaces(1) -> "
        //    \t\t ".
        let mut cfg_nojoin = build_parseltongue_config();
        cfg_nojoin.whitespace.tab = TabConfig::new(4, false);
        let lex_nojoin = Lexer::new(cfg_nojoin.clone()).unwrap();
        let dec_nojoin = Decoder::new(cfg_nojoin).unwrap();

        let qn2 = lex_nojoin
            .lex(&b"  \t\t "[..], &mut qlex[..], buf, NonZeroU32::MIN, |d| panic!("{d:?}"))
            .unwrap() as usize;
        let dn2 = dec_nojoin.decode(&qlex[..qn2], &mut out[..], buf).unwrap() as usize;
        assert_eq!(&out[..dn2], b"  \t\t ");

        // 3. Canonical newline variants (`crlf`, `lfcr`, `cr`, and disabled
        //    newlines).
        for (ws, expected_nl) in [
            (
                WhitespaceConfig {
                    cr: true,
                    lf: false,
                    lfcr: true,
                    crlf: true,
                    tab: TabConfig::new(4, false),
                },
                b"\r\n\r\n".as_slice(),
            ),
            (
                WhitespaceConfig {
                    cr: true,
                    lf: false,
                    lfcr: true,
                    crlf: false,
                    tab: TabConfig::new(4, false),
                },
                b"\n\r\n\r".as_slice(),
            ),
            (
                WhitespaceConfig {
                    cr: true,
                    lf: false,
                    lfcr: false,
                    crlf: false,
                    tab: TabConfig::new(4, false),
                },
                b"\r\r".as_slice(),
            ),
        ] {
            let mut nl_cfg = build_parseltongue_config();
            nl_cfg.strings = StringRules::new();
            nl_cfg.whitespace = ws;
            let dec = Decoder::new(nl_cfg.clone()).unwrap();
            let h = write_header(&nl_cfg, &mut qlex);
            qlex[h..h + 2].copy_from_slice(&[0x41, 2]);
            let written = dec.decode(&qlex[..h + 2], &mut out[..], buf).unwrap() as usize;
            assert_eq!(&out[..written], expected_nl);
        }

        // Disabled newlines reject `Whitespace::Newline` with
        // `NoNewlineConfigured`.
        let mut no_nl_cfg = build_parseltongue_config();
        no_nl_cfg.strings = StringRules::new();
        no_nl_cfg.post_process.indent = false;
        no_nl_cfg.whitespace = WhitespaceConfig {
            cr: false,
            lf: false,
            lfcr: false,
            crlf: false,
            tab: TabConfig::new(4, false),
        };
        let dec_no_nl = Decoder::new(no_nl_cfg.clone()).unwrap();
        let h = write_header(&no_nl_cfg, &mut qlex);
        qlex[h..h + 2].copy_from_slice(&[0x41, 1]);
        assert_eq!(
            dec_no_nl.decode(&qlex[..h + 2], &mut out[..], buf),
            Err(DecodeStreamError::NoNewlineConfigured)
        );
    });
}

#[test]
fn header_mismatches_invalid_ascii_names_unknown_tags_and_truncations_rejected() {
    let cfg = build_parseltongue_config();
    let decoder = Decoder::new(cfg.clone()).unwrap();

    with_token_buf(|buf| {
        let mut out = [0u8; 128];

        // Empty and truncated headers
        assert!(matches!(
            decoder.decode(&[][..], &mut out[..], buf),
            Err(DecodeStreamError::Decode(DecodeError::Io(_)))
        ));
        assert!(matches!(
            decoder.decode(&[12, b'P', b'a', b'r'][..], &mut out[..], buf),
            Err(DecodeStreamError::Decode(DecodeError::Io(_)))
        ));

        // Invalid header LangName bytes (0 length, space, control byte,
        // non-ASCII UTF-8)
        for bad_hdr in [
            &[0u8, 1, 0, 0, 0, 0, 0][..],
            &[7, b'm', b'y', b' ', b'l', b'a', b'n', b'g', 1, 0, 0, 0, 0, 0][..],
            &[3, b'a', b'\n', b'b', 1, 0, 0, 0, 0, 0][..],
            &[5, 0xCE, 0xBB, b'a', b'n', b'g', 1, 0, 0, 0, 0, 0][..],
        ] {
            assert!(
                matches!(
                    decoder.decode(bad_hdr, &mut out[..], buf),
                    Err(DecodeStreamError::Decode(
                        DecodeError::Confinement(_) | DecodeError::Ascii(_)
                    ))
                ),
                "expected header name decode failure for {bad_hdr:?}"
            );
        }

        // Header language name mismatch
        let mut raw = [0u8; 64];
        let wrong_name =
            QlexHeader::new(LangName::try_from_str("c++").unwrap(), Version::new(1, 0, 0));
        let cursor = wrong_name
            .strict_encode(StrictWriter::buffer::<64>())
            .unwrap()
            .unbox()
            .release();
        let n_name = usize::try_from(cursor.position()).unwrap();
        raw[..n_name].copy_from_slice(&cursor.into_inner()[..n_name]);
        assert_eq!(
            decoder.decode(&raw[..n_name], &mut out[..], buf),
            Err(DecodeStreamError::HeaderNameMismatch {
                expected: cfg.name.clone(),
                found: LangName::try_from_str("c++").unwrap(),
            })
        );

        // Header version mismatch
        let wrong_ver = QlexHeader::new(cfg.name.clone(), Version::new(2, 1, 0));
        let cursor = wrong_ver
            .strict_encode(StrictWriter::buffer::<64>())
            .unwrap()
            .unbox()
            .release();
        let n_ver = usize::try_from(cursor.position()).unwrap();
        raw[..n_ver].copy_from_slice(&cursor.into_inner()[..n_ver]);
        assert_eq!(
            decoder.decode(&raw[..n_ver], &mut out[..], buf),
            Err(DecodeStreamError::HeaderVersionMismatch {
                expected: Version::new(1, 0, 0),
                found: Version::new(2, 1, 0),
            })
        );

        let hdr_len = write_header(&cfg, &mut raw);

        // Unknown token wire tags
        for bad_tag in [0x00u8, 0x11, 0x21, 0x2f, 0x40, 0x44, 0x60, 0xFF] {
            raw[hdr_len] = bad_tag;
            assert_eq!(
                decoder.decode(&raw[..hdr_len + 1], &mut out[..], buf),
                Err(DecodeStreamError::Decode(DecodeError::EnumTagNotKnown("Token", bad_tag)))
            );
        }

        // Zero whitespace count -> ZeroNatural
        for ws_tag in [0x41u8, 0x42, 0x43] {
            raw[hdr_len..hdr_len + 2].copy_from_slice(&[ws_tag, 0x00]);
            assert_eq!(
                decoder.decode(&raw[..hdr_len + 2], &mut out[..], buf),
                Err(DecodeStreamError::Decode(DecodeError::ZeroNatural))
            );
        }

        // Truncated mid-token streams must NEVER be treated as clean EOF:
        // 1) Missing Whitespace count byte
        raw[hdr_len] = 0x42;
        assert!(matches!(
            decoder.decode(&raw[..hdr_len + 1], &mut out[..], buf),
            Err(DecodeStreamError::Decode(DecodeError::Io(_)))
        ));
        // 2) Missing Ident u8 length prefix
        raw[hdr_len] = 0x10;
        assert!(matches!(
            decoder.decode(&raw[..hdr_len + 1], &mut out[..], buf),
            Err(DecodeStreamError::Decode(DecodeError::Io(_)))
        ));
        // 3) Truncated u16 String length prefix (`double` id=1)
        raw[hdr_len..hdr_len + 2].copy_from_slice(&[0x51, 0x05]);
        assert!(matches!(
            decoder.decode(&raw[..hdr_len + 2], &mut out[..], buf),
            Err(DecodeStreamError::Decode(DecodeError::Io(_)))
        ));
        // 4) Truncated u24 Comment length prefix
        raw[hdr_len..hdr_len + 3].copy_from_slice(&[0x32, 0x05, 0x00]);
        assert!(matches!(
            decoder.decode(&raw[..hdr_len + 3], &mut out[..], buf),
            Err(DecodeStreamError::Decode(DecodeError::Io(_)))
        ));
        // 5) Truncated payload bytes (`Ident` claims 5 bytes, only 2 bytes
        //    present)
        raw[hdr_len..hdr_len + 4].copy_from_slice(&[0x10, 5, b'o', b'k']);
        assert!(matches!(
            decoder.decode(&raw[..hdr_len + 4], &mut out[..], buf),
            Err(DecodeStreamError::Io(_))
        ));
        // 6) Truncated `Punct` scalar (`0x20` with no UTF-8 byte or incomplete
        //    multi-byte UTF-8)
        raw[hdr_len] = 0x20;
        assert!(matches!(
            decoder.decode(&raw[..hdr_len + 1], &mut out[..], buf),
            Err(DecodeStreamError::Decode(DecodeError::Io(_)))
        ));
        raw[hdr_len..hdr_len + 3].copy_from_slice(&[0x20, 0xE2, 0x9F]);
        assert!(matches!(
            decoder.decode(&raw[..hdr_len + 3], &mut out[..], buf),
            Err(DecodeStreamError::Decode(DecodeError::Io(_)))
        ));
    });
}

#[test]
fn rejects_all_consecutive_same_type_and_subtype_tokens() {
    let mut cfg = build_parseltongue_config();
    cfg.whitespace.tab = TabConfig::new(4, false); // allow `Tabs` so `Tabs` + `Tabs` hits tag guard
    let decoder = Decoder::new(cfg.clone()).unwrap();

    with_token_buf(|buf| {
        let mut raw = [0u8; 128];
        let mut out = [0u8; 1024];
        let h = write_header(&cfg, &mut raw);

        let cases: &[(&[u8], u8)] = &[
            // Spaces(255) + Spaces(45)
            (&[0x42, 255, 0x42, 45], 0x42),
            // Newline(1) + Newline(1)
            (&[0x41, 1, 0x41, 1], 0x41),
            // Tabs(1) + Tabs(1)
            (&[0x43, 1, 0x43, 1], 0x43),
            // Ident("a") + Ident("b")
            (&[0x10, 1, b'a', 0x10, 1, b'b'], 0x10),
            // Comment::SingleLine(u2::ZERO) + Comment::SingleLine(u2::ZERO)
            (&[0x31, 1, 0, 0, b'a', 0x31, 1, 0, 0, b'b'], 0x31),
            // Comment::MultiLine(u2::ZERO) + Comment::MultiLine(u2::ZERO)
            (&[0x32, 1, 0, 0, b'a', 0x32, 1, 0, 0, b'b'], 0x32),
            // Comment::DocSingleLine(u2::ZERO) +
            // Comment::DocSingleLine(u2::ZERO)
            (&[0x33, 1, 0, 0, b'a', 0x33, 1, 0, 0, b'b'], 0x33),
            // Comment::DocMultiLine(u2::ZERO) + Comment::DocMultiLine(u2::ZERO)
            (&[0x34, 1, 0, 0, b'a', 0x34, 1, 0, 0, b'b'], 0x34),
            // String { ty: 0 } + String { ty: 0 }
            (&[0x50, 1, b'a', 0x50, 1, b'b'], 0x50),
            // String { ty: 1 } (u16 len) + String { ty: 1 }
            (&[0x51, 1, 0, b'a', 0x51, 1, 0, b'b'], 0x51),
            // String { ty: 2 } (u24 len) + String { ty: 2 }
            (&[0x52, 1, 0, 0, b'a', 0x52, 1, 0, 0, b'b'], 0x52),
        ];

        for &(tokens_wire, expected_tag) in cases {
            raw[h..h + tokens_wire.len()].copy_from_slice(tokens_wire);
            assert_eq!(
                decoder.decode(&raw[..h + tokens_wire.len()], &mut out[..], buf),
                Err(DecodeStreamError::ConsecutiveSameToken { tag: expected_tag }),
                "expected ConsecutiveSameToken(0x{expected_tag:02X})"
            );
        }

        // Distinct subtypes of the same outer variant and consecutive
        // single-char `Punct` tokens remain valid (`+= 'a'"b"{-c-}{--d--}\n
        // \t`).
        let valid_distinct: &[u8] = &[
            0x20, b'+', // '+'
            0x20, b'=', // '='
            0x50, 1, b'a', // 'a'
            0x51, 1, 0, b'b', // "b"
            0x32, 1, 0, 0, b'c', // {-c-}
            0x34, 1, 0, 0, b'd', // {--d--}
            0x41, 1, // \n
            0x42, 2, // "  "
            0x43, 1, // "\t"
        ];
        raw[h..h + valid_distinct.len()].copy_from_slice(valid_distinct);
        let n = decoder
            .decode(&raw[..h + valid_distinct.len()], &mut out[..], buf)
            .unwrap() as usize;
        assert_eq!(&out[..n], b"+='a'\"b\"{-c-}{--d--}\n  \t");
    });
}

#[test]
fn custom_numeric_limits_1mib_boundaries_and_ident_punct_bounds() {
    let mut strings = StringRules::new();
    strings
        .insert(AsciiName::try_from_str("s100").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(0),
            delim: delim_from_str("'").unwrap(),
            limit: Limit::try_from_u32(100).unwrap(),
            multiline: false,
            newline_unindent: false,
            escape: None,
        })
        .unwrap();
    strings
        .insert(AsciiName::try_from_str("s4096").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(1),
            delim: delim_from_str("\"").unwrap(),
            limit: Limit::try_from_u32(4096).unwrap(),
            multiline: false,
            newline_unindent: false,
            escape: None,
        })
        .unwrap();
    strings
        .insert(AsciiName::try_from_str("s20bit").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(2),
            delim: delim_from_str("`").unwrap(),
            limit: Limit::BITS_20, // 1_048_575
            multiline: false,
            newline_unindent: false,
            escape: None,
        })
        .unwrap();
    strings
        .insert(AsciiName::try_from_str("smax").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(3),
            delim: delim_from_str("~").unwrap(),
            limit: Limit::MAX, // 1_048_576
            multiline: false,
            newline_unindent: false,
            escape: None,
        })
        .unwrap();

    let cfg = Config {
        name: LangName::try_from_str("lim").unwrap(),
        version: Version::new(1, 0, 0),
        whitespace: WhitespaceConfig::default(),
        strings,
        comments: CommentsConfig {
            singleline: delim_from_str("#").unwrap().into(),
            doc_singleline: Default::default(),
            multiline: DelimPair::try_from_strs("/*", "*/").unwrap().into(),
            doc_multiline: Default::default(),
        },
        post_process: Default::default(),
    };
    let decoder = Decoder::new(cfg.clone()).unwrap();

    with_token_buf(|buf| {
        let mut prefix = [0u8; 320];
        let mut out = [0u8; 512];
        let h = write_header(&cfg, &mut prefix);

        // 1. Ident: 0 bytes fails TokenUndersize; 255 bytes succeeds.
        prefix[h..h + 2].copy_from_slice(&[0x10, 0]);
        assert_eq!(
            decoder.decode(&prefix[..h + 2], &mut out[..], buf),
            Err(DecodeStreamError::TokenUndersize {
                tag: 0x10,
                len: 0,
                min: 1,
            })
        );
        prefix[h..h + 2].copy_from_slice(&[0x10, 255]);
        assert_eq!(
            decoder
                .decode(
                    SyntheticStream {
                        prefix: &prefix[..h + 2],
                        fill: b'x',
                        repeat_rem: 255,
                        suffix: &[],
                    },
                    &mut out[..],
                    buf,
                )
                .unwrap(),
            255
        );

        // 2. Punct: single-char `Token::Punct(char)` (`[0x20, utf8...]`)
        //    supports 1..=4 byte scalars and arbitrary consecutive runs (e.g.,
        //    33 * '🦀').
        let mut crabs_wire = [0u8; 32 + 33 * 5];
        let hc = write_header(&cfg, &mut crabs_wire);
        for i in 0..33 {
            let off = hc + i * 5;
            crabs_wire[off] = 0x20;
            crabs_wire[off + 1..off + 5].copy_from_slice("🦀".as_bytes());
        }
        assert_eq!(
            decoder
                .decode(&crabs_wire[..hc + 33 * 5], &mut out[..], buf)
                .unwrap(),
            33 * 4
        );
        // Single-char `#` comment sentinel smuggled as `Token::Punct('#')` is
        // rejected.
        prefix[h..h + 2].copy_from_slice(&[0x20, b'#']);
        assert!(matches!(
            decoder.decode(&prefix[..h + 2], &mut out[..], buf),
            Err(DecodeStreamError::InvalidTokenPayload { tag: 0x20, .. })
        ));

        // 3. String limit = 100 (u8 prefix): 100 succeeds, 101 fails
        //    TokenOversize.
        prefix[h..h + 2].copy_from_slice(&[0x50, 100]);
        assert_eq!(
            decoder
                .decode(
                    SyntheticStream {
                        prefix: &prefix[..h + 2],
                        fill: b'a',
                        repeat_rem: 100,
                        suffix: &[],
                    },
                    &mut out[..],
                    buf,
                )
                .unwrap(),
            102
        );
        prefix[h..h + 2].copy_from_slice(&[0x50, 101]);
        assert_eq!(
            decoder.decode(
                SyntheticStream {
                    prefix: &prefix[..h + 2],
                    fill: b'a',
                    repeat_rem: 101,
                    suffix: &[],
                },
                &mut out[..],
                buf,
            ),
            Err(DecodeStreamError::TokenOversize {
                tag: 0x50,
                len: 101,
                max: 100,
            })
        );

        // 4. String limit = 4096 (u16 LE prefix): 4096 succeeds, 4097 fails
        //    TokenOversize.
        prefix[h] = 0x51;
        prefix[h + 1..h + 3].copy_from_slice(&4096u16.to_le_bytes());
        assert_eq!(
            decoder
                .decode(
                    SyntheticStream {
                        prefix: &prefix[..h + 3],
                        fill: b'b',
                        repeat_rem: 4096,
                        suffix: &[],
                    },
                    NullIo,
                    buf,
                )
                .unwrap(),
            4098
        );
        prefix[h + 1..h + 3].copy_from_slice(&4097u16.to_le_bytes());
        assert_eq!(
            decoder.decode(
                SyntheticStream {
                    prefix: &prefix[..h + 3],
                    fill: b'b',
                    repeat_rem: 4097,
                    suffix: &[],
                },
                NullIo,
                buf,
            ),
            Err(DecodeStreamError::TokenOversize {
                tag: 0x51,
                len: 4097,
                max: 4096,
            })
        );

        // 5. "20bit" string (1_048_575 B): 1_048_575 succeeds; 1_048_576 fails
        //    TokenOversize; 1_048_577 fails `read_raw_len::<MAX_TOKEN_LEN>()`
        //    Confinement::Oversize.
        prefix[h..h + 4].copy_from_slice(&[0x52, 0xFF, 0xFF, 0x0F]); // 1_048_575
        assert_eq!(
            decoder
                .decode(
                    SyntheticStream {
                        prefix: &prefix[..h + 4],
                        fill: b'c',
                        repeat_rem: (1 << 20) - 1,
                        suffix: &[],
                    },
                    NullIo,
                    buf,
                )
                .unwrap() as usize,
            (1 << 20) + 1
        );
        prefix[h..h + 4].copy_from_slice(&[0x52, 0x00, 0x00, 0x10]); // 1_048_576
        assert_eq!(
            decoder.decode(
                SyntheticStream {
                    prefix: &prefix[..h + 4],
                    fill: b'c',
                    repeat_rem: 1 << 20,
                    suffix: &[],
                },
                NullIo,
                buf,
            ),
            Err(DecodeStreamError::TokenOversize {
                tag: 0x52,
                len: 1 << 20,
                max: (1 << 20) - 1,
            })
        );
        prefix[h..h + 4].copy_from_slice(&[0x52, 0x01, 0x00, 0x10]); // 1_048_577
        assert_eq!(
            decoder.decode(&prefix[..h + 4], NullIo, buf),
            Err(DecodeStreamError::Decode(DecodeError::Confinement(confined::Error::Oversize {
                len: MAX_TOKEN_LEN + 1,
                max_len: MAX_TOKEN_LEN,
            })))
        );

        // 6. Limit::MAX string (1 << 20 B) and Comment (1 << 20 B): 1 MiB
        //    succeeds, 1 MiB + 1 fails!
        prefix[h..h + 4].copy_from_slice(&[0x53, 0x00, 0x00, 0x10]); // 1_048_576
        assert_eq!(
            decoder
                .decode(
                    SyntheticStream {
                        prefix: &prefix[..h + 4],
                        fill: b'z',
                        repeat_rem: MAX_TOKEN_LEN,
                        suffix: &[],
                    },
                    NullIo,
                    buf,
                )
                .unwrap() as usize,
            MAX_TOKEN_LEN + 2
        );
        prefix[h..h + 4].copy_from_slice(&[0x53, 0x01, 0x00, 0x10]); // 1_048_577
        assert_eq!(
            decoder.decode(&prefix[..h + 4], NullIo, buf),
            Err(DecodeStreamError::Decode(DecodeError::Confinement(confined::Error::Oversize {
                len: MAX_TOKEN_LEN + 1,
                max_len: MAX_TOKEN_LEN,
            })))
        );

        prefix[h..h + 4].copy_from_slice(&[0x32, 0x00, 0x00, 0x10]); // MultiLine comment 1 MiB
        assert_eq!(
            decoder
                .decode(
                    SyntheticStream {
                        prefix: &prefix[..h + 4],
                        fill: b'm',
                        repeat_rem: MAX_TOKEN_LEN,
                        suffix: &[],
                    },
                    NullIo,
                    buf,
                )
                .unwrap() as usize,
            MAX_TOKEN_LEN + 4
        );
        prefix[h..h + 4].copy_from_slice(&[0x32, 0x01, 0x00, 0x10]); // 1 MiB + 1
        assert_eq!(
            decoder.decode(&prefix[..h + 4], NullIo, buf),
            Err(DecodeStreamError::Decode(DecodeError::Confinement(confined::Error::Oversize {
                len: MAX_TOKEN_LEN + 1,
                max_len: MAX_TOKEN_LEN,
            })))
        );
    });
}

#[test]
fn rejects_unconfigured_subtypes_invalid_utf8_and_smuggled_delimiters() {
    let mut sparse_cfg = build_parseltongue_config();
    sparse_cfg.comments = CommentsConfig::default(); // all 4 comment types disabled
    let sparse_dec = Decoder::new(sparse_cfg.clone()).unwrap();

    let pt_cfg = build_parseltongue_config();
    let pt_dec = Decoder::new(pt_cfg.clone()).unwrap();

    with_token_buf(|buf| {
        let mut raw = [0u8; 128];
        let mut out = [0u8; 128];

        // 1. Unconfigured comment subtypes
        let hs = write_header(&sparse_cfg, &mut raw);
        for (tag, kind) in [
            (0x31u8, Comment::SingleLine(u2::ZERO)),
            (0x32, Comment::MultiLine(u2::ZERO)),
            (0x33, Comment::DocSingleLine(u2::ZERO)),
            (0x34, Comment::DocMultiLine(u2::ZERO)),
        ] {
            raw[hs..hs + 4].copy_from_slice(&[tag, 0, 0, 0]);
            assert_eq!(
                sparse_dec.decode(&raw[..hs + 4], &mut out[..], buf),
                Err(DecodeStreamError::UnconfiguredComment { kind })
            );
        }

        // 2. Unconfigured string subtype (`ty = 9`)
        let hp = write_header(&pt_cfg, &mut raw);
        raw[hp..hp + 2].copy_from_slice(&[0x59, 0]);
        assert_eq!(
            pt_dec.decode(&raw[..hp + 2], &mut out[..], buf),
            Err(DecodeStreamError::UnknownStringType { ty: u4::with(9) })
        );

        // 3. Invalid UTF-8 across Ident, Punct, Comment, and String
        for bad_utf8_tok in [
            &[0x10u8, 1, 0xFF][..],
            &[0x20, 0xFF][..],
            &[0x20, 0xC0, 0xAF][..],
            &[0x20, 0xED, 0xA0, 0x80][..],
            &[0x31, 1, 0, 0, 0xFF][..],
            &[0x50, 1, 0xFF][..],
        ] {
            raw[hp..hp + bad_utf8_tok.len()].copy_from_slice(bad_utf8_tok);
            assert!(matches!(
                pt_dec.decode(&raw[..hp + bad_utf8_tok.len()], &mut out[..], buf),
                Err(DecodeStreamError::Decode(DecodeError::Utf8(_)))
            ));
        }

        // 4. Token-smuggling / breakout payloads -> InvalidTokenPayload
        let invalid_payloads: &[&[u8]] = &[
            &[0x10, 3, b'a', b'+', b'b'],                   // Ident with Punct '+'
            &[0x10, 3, b'a', b' ', b'b'],                   // Ident with space
            &[0x10, 3, b'a', b'\n', b'b'],                  // Ident with enabled newline
            &[0x20, b'a'],                                  // Punct with Ident 'a'
            &[0x20, b'_'],                                  // Punct with '_' (classified as Ident)
            &[0x20, b' '],                                  // Punct with space
            &[0x20, b'\n'],                                 // Punct with newline
            &[0x20, b'\''],                                 // Punct smuggling `'` string delimiter
            &[0x20, b'"'],                                  // Punct smuggling `"` string delimiter
            &[0x20, b'`'],                                  // Backtick delimiter
            &[0x31, 3, 0, 0, b'a', b'\n', b'b'],            // SingleLine comment containing '\n'
            &[0x33, 4, 0, 0, b'a', b'\n', b'\r', b'b'],     // DocSingleLine containing '\n\r'
            &[0x32, 4, 0, 0, b'x', b'-', b'}', b'y'],       // MultiLine comment containing `-}`
            &[0x34, 5, 0, 0, b'x', b'-', b'-', b'}', b'y'], // DocMultiLine containing `--}`
            &[0x50, 3, b'a', b'\n', b'b'],                  // Single-line string containing '\n'
            &[0x50, 3, b'a', b'\'', b'b'],                  // Unescaped `'` inside single string
            &[0x50, 2, b'a', b'\\'],                        /* Dangling trailing `\` in single
                                                             * string */
            &[0x52, 5, 0, 0, b'a', b'"', b'"', b'"', b'b'], // Unescaped `"""` in triple string
        ];

        for bad_tok in invalid_payloads {
            raw[hp..hp + bad_tok.len()].copy_from_slice(bad_tok);
            let res = pt_dec.decode(&raw[..hp + bad_tok.len()], &mut out[..], buf);
            assert!(
                matches!(res, Err(DecodeStreamError::InvalidTokenPayload { .. })),
                "expected InvalidTokenPayload for {bad_tok:02X?}, got {res:?}"
            );
        }

        // Verify escaped closing delimiters inside strings DO succeed (e.g.
        // `"""end\""""` -> payload `end\"`)
        let mut writer = StrictWriter::buffer::<64>();
        writer = pt_cfg.header().strict_encode(writer).unwrap();
        writer = Token::String { ty: u4::with(2) }
            .strict_encode(writer)
            .unwrap();
        writer.write_raw_len::<MAX_TOKEN_LEN>(5).unwrap();
        writer.write_raw::<MAX_TOKEN_LEN>(b"end\\\"").unwrap();
        let cursor = writer.unbox().release();
        let qlen = usize::try_from(cursor.position()).unwrap();
        let qbytes = cursor.into_inner();
        let dn = pt_dec.decode(&qbytes[..qlen], &mut out[..], buf).unwrap() as usize;
        assert_eq!(&out[..dn], b"\"\"\"end\\\"\"\"\"");

        // Output buffer exhaustion maps to `DecodeStreamError::Io`.
        let mut tiny_out = [0u8; 4];
        assert!(matches!(
            pt_dec.decode(&qbytes[..qlen], &mut tiny_out[..], buf),
            Err(DecodeStreamError::Io(_))
        ));

        // 16-char Unicode sentinel (`🦀` * 16) + multi-char escape (`''`
        // over `'`) round-trip.
        let sixteen_crabs = "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀";
        let fifteen_crabs = "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀";
        let mut uni_strings = StringRules::new();
        uni_strings
            .insert(AsciiName::try_from_str("crab16").unwrap(), StringConfig {
                max_len: None,
                id: u4::with(7),
                delim: delim_from_str(sixteen_crabs).unwrap(),
                limit: Limit::BITS_8,
                multiline: false,
                newline_unindent: false,
                escape: None,
            })
            .unwrap();
        uni_strings
            .insert(AsciiName::try_from_str("prefix_quote").unwrap(), StringConfig {
                max_len: None,
                id: u4::with(1),
                delim: delim_from_str("'").unwrap(),
                limit: Limit::BITS_8,
                multiline: false,
                newline_unindent: false,
                escape: Some(delim_from_str("''").unwrap()),
            })
            .unwrap();
        let uni_cfg = Config {
            name: LangName::try_from_str("crab-lang").unwrap(),
            version: Version::new(1, 0, 0),
            whitespace: WhitespaceConfig::default(),
            strings: uni_strings,
            comments: CommentsConfig::default(),
            post_process: Default::default(),
        };
        let uni_lex = Lexer::new(uni_cfg.clone()).unwrap();
        let uni_dec = Decoder::new(uni_cfg).unwrap();
        let uni_src = concat!(
            "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀 ",
            "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀ok🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀 ",
            "'a'''b'"
        );
        let mut uni_qlex = [0u8; 256];
        let mut uni_restored = [0u8; 256];
        let uq = uni_lex
            .lex(uni_src.as_bytes(), &mut uni_qlex[..], buf, NonZeroU32::MIN, |d| panic!("{d:?}"))
            .unwrap() as usize;
        let ud = uni_dec
            .decode(&uni_qlex[..uq], &mut uni_restored[..], buf)
            .unwrap() as usize;
        assert_eq!(core::str::from_utf8(&uni_restored[..ud]).unwrap(), uni_src);
        let _ = fifteen_crabs;
    });
}
