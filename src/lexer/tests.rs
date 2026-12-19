mod diagnostics;
mod limits;

use core::num::NonZeroU32;

use amplify::confined::{U8MAX, U16MAX, U32MAX};
use amplify::io::traits::{Read, Write};
use amplify::io::{ConfinedIoError, IoResult};
use amplify::num::u4;
use strict_encoding::{ReadRaw, StrictDecode, StrictReader};

use super::Lexer;
use crate::config::{
    CommentsConfig, Config, DelimPair, Limit, StringConfig, StringRules, TabConfig,
    WhitespaceConfig, delim_from_str,
};
use crate::error::{ConfigError, LexError, LexFailure};
use crate::header::{AsciiName, LangName, QlexHeader, Version};
use crate::test_support::{build_parseltongue_config, with_token_buf};
use crate::token::{Comment, Token, Whitespace};
use crate::{MAX_TOKEN_LEN, TokenBuf};

/// Check the single-diagnostic contract for the individual rule tests.
fn lex_once(
    lexer: &Lexer,
    input: impl Read,
    output: impl Write,
    buf: &mut TokenBuf,
) -> Result<u64, LexError> {
    let mut first = None;
    let result = lexer.lex(input, output, buf, NonZeroU32::MIN, |diagnostic| {
        assert!(first.replace(diagnostic.error).is_none());
    });
    match (result, first) {
        (Ok(len), None) => Ok(len),
        (Err(LexFailure::Fatal(err)), None) => Err(err),
        (
            Err(LexFailure::Reported {
                count: 1,
                limit_reached: true,
            }),
            Some(err),
        ) => Err(err),
        other => panic!("inconsistent lex result and callback: {other:?}"),
    }
}

/// Decoded token entry borrowing payload slices directly from the `.qlex` byte
/// buffer for zero-allocation test assertions.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
struct DecodedItem<'a> {
    token: Token,
    payload: &'a [u8],
}

impl<'a> DecodedItem<'a> {
    const fn ws(ws: Whitespace) -> Self {
        Self {
            token: Token::Whitespace(ws),
            payload: &[],
        }
    }

    const fn ident(s: &'a str) -> Self {
        Self {
            token: Token::Ident,
            payload: s.as_bytes(),
        }
    }

    const fn punct(s: &'a str) -> Self {
        Self {
            token: Token::Punct,
            payload: s.as_bytes(),
        }
    }

    const fn comment(kind: Comment, s: &'a str) -> Self {
        Self {
            token: Token::Comment(kind),
            payload: s.as_bytes(),
        }
    }

    const fn string(ty: u8, s: &'a str) -> Self {
        Self {
            token: Token::String { ty: u4::with(ty) },
            payload: s.as_bytes(),
        }
    }
}

/// Parses a `.qlex` byte slice into `(QlexHeader, items, count)` without heap
/// allocation.
fn parse_qlex<'a, const CAP: usize>(
    config: &Config,
    qlex: &'a [u8],
) -> (QlexHeader, [DecodedItem<'a>; CAP], usize) {
    let mut out_items = [DecodedItem::ws(Whitespace::Spaces(1)); CAP];
    let mut reader = StrictReader::in_memory::<{ U32MAX }>(qlex);
    let header = QlexHeader::strict_decode(&mut reader).unwrap();
    let mut cursor_pos = qlex.len() - reader.into_cursor().remaining_slice().len();

    let mut count = 0usize;
    while cursor_pos < qlex.len() {
        let rem = &qlex[cursor_pos..];
        let mut r = StrictReader::in_memory::<{ U32MAX }>(rem);
        let token = Token::strict_decode(&mut r).unwrap();
        let payload_len = match token {
            Token::Whitespace(_) => 0,
            Token::Ident => r.read_raw_len::<U8MAX>().unwrap(),
            Token::Punct => r.read_raw_len::<{ Token::MAX_PUNCT_BYTES }>().unwrap(),
            Token::Comment(_) => r.read_raw_len::<MAX_TOKEN_LEN>().unwrap(),
            Token::String { ty } => {
                let rule = &config.strings.get_by_id(ty).unwrap().1;
                match rule.limit.len_prefix_bytes() {
                    1 => r.read_raw_len::<U8MAX>().unwrap(),
                    2 => r.read_raw_len::<U16MAX>().unwrap(),
                    3 => r.read_raw_len::<MAX_TOKEN_LEN>().unwrap(),
                    _ => unreachable!(),
                }
            }
        };
        let after_prefix = rem.len() - r.into_cursor().remaining_slice().len();
        let payload_start = cursor_pos + after_prefix;
        let payload_end = payload_start + payload_len;
        out_items[count] = DecodedItem {
            token,
            payload: &qlex[payload_start..payload_end],
        };
        count += 1;
        cursor_pos = payload_end;
    }
    (header, out_items, count)
}

/// Streaming reader yielding `step` bytes at a time from an in-memory slice.
struct StepReader<'a> {
    src: &'a [u8],
    step: usize,
}

impl Read for StepReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if self.src.is_empty() || buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(self.step).min(self.src.len());
        buf[..n].copy_from_slice(&self.src[..n]);
        self.src = &self.src[n..];
        Ok(n)
    }
}

/// Synthetic `Read` repeating `byte` `total` times without allocating memory.
struct RepeatBytes {
    prefix: &'static [u8],
    byte: u8,
    repeat_rem: usize,
    suffix: &'static [u8],
}

impl RepeatBytes {
    const fn new(prefix: &'static [u8], byte: u8, repeat: usize, suffix: &'static [u8]) -> Self {
        Self {
            prefix,
            byte,
            repeat_rem: repeat,
            suffix,
        }
    }
}

impl Read for RepeatBytes {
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
            buf[..n].fill(self.byte);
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
fn lexer_owns_config_by_value_and_validates_on_construction() {
    let cfg = build_parseltongue_config();
    let lexer = Lexer::try_from(cfg.clone()).unwrap();
    assert_eq!(lexer.config(), &cfg);
    assert_eq!(lexer.sentinels().lookahead_chars(), 3);
    assert_eq!(lexer.into_config(), cfg);

    let mut bad_cfg = build_parseltongue_config();
    bad_cfg.whitespace.tab = TabConfig::new(0, true);
    assert_eq!(Lexer::new(bad_cfg), Err(ConfigError::ZeroTabSpaces));
}

#[test]
fn exact_wire_bytes_for_header_and_all_token_kinds() {
    let cfg = build_parseltongue_config();
    let lexer = Lexer::new(cfg.clone()).unwrap();

    with_token_buf(|buf| {
        // Empty source emits only the 19-byte ParselTongue header.
        let mut empty_out = [0u8; 32];
        let n = lex_once(&lexer, &b""[..], &mut empty_out[..], buf).unwrap() as usize;
        assert_eq!(&empty_out[..n], &[
            12, b'P', b'a', b'r', b's', b'e', b'l', b'T', b'o', b'n', b'g', b'u', b'e', 1, 0, 0, 0,
            0, 0,
        ]);

        // Exact wire check: `fn` + ` ` + `=` + `'x'` + `"y"` + `{-c-}` + `\n`
        let src = b"fn ='x'\"y\"{-c-}\n";
        let mut out = [0u8; 128];
        let written = lex_once(&lexer, &src[..], &mut out[..], buf).unwrap() as usize;

        let expected: &[u8] = &[
            // Header: "ParselTongue" 1.0.0 (19 bytes)
            12, b'P', b'a', b'r', b's', b'e', b'l', b'T', b'o', b'n', b'g', b'u', b'e', 1, 0, 0, 0,
            0, 0, // Ident "fn" -> 0x10, u8 len 2, "fn"
            0x10, 2, b'f', b'n', // Whitespace::Spaces(1) -> [0x42, 1]
            0x42, 1, // Punct "=" -> 0x20, u8 len 1, "="
            0x20, 1, b'=',
            // String { ty: 0 } ('single', 8bit -> u8 len 1) -> 0x50, 1, "x"
            0x50, 1, b'x',
            // String { ty: 1 } ('double', 16bit -> u16 LE len 1) -> 0x51, 1, 0,
            // "y"
            0x51, 1, 0, b'y', // Comment::MultiLine -> 0x32, u24 LE len 1, "c"
            0x32, 1, 0, 0, b'c', // Whitespace::Newline(1) -> [0x41, 1]
            0x41, 1,
        ];
        assert_eq!(&out[..written], expected);
    });
}

#[test]
fn parseltongue_sentinels_comments_strings_unicode_and_chunked_reads() {
    let cfg = build_parseltongue_config();
    let lexer = Lexer::new(cfg.clone()).unwrap();

    let src = concat!(
        "--- doc line\n",
        "-- regular line\n\r",
        "{-- doc block --} {- block -}\n",
        "let _λ1 = 'a\\'b' + \"c\\\"d\\\\\" + `raw\\`bt` + \"\"\"triple \\\"\"\" end\"\"\"\n",
        "foo--inline\n",
        "a+-{--adj--}b x\"str\"y '' \"\" \"\"\"\"\"\" {- -} --"
    );

    with_token_buf(|buf| {
        let mut out_full = [0u8; 512];
        let len_full = lex_once(&lexer, src.as_bytes(), &mut out_full[..], buf).unwrap() as usize;

        // 1-byte-at-a-time streaming must produce byte-for-byte identical .qlex
        // output.
        let mut out_step1 = [0u8; 512];
        let len_step1 = lex_once(
            &lexer,
            StepReader {
                src: src.as_bytes(),
                step: 1,
            },
            &mut out_step1[..],
            buf,
        )
        .unwrap() as usize;
        assert_eq!(&out_step1[..len_step1], &out_full[..len_full]);

        #[cfg(feature = "std")]
        {
            let mut std_vec = std::vec::Vec::new();
            let len_std = lexer
                .lex_std(
                    std::io::Cursor::new(src.as_bytes()),
                    &mut std_vec,
                    buf,
                    NonZeroU32::MIN,
                    |d| panic!("{d:?}"),
                )
                .unwrap() as usize;
            assert_eq!(len_std, len_full);
            assert_eq!(std_vec.as_slice(), &out_full[..len_full]);
        }

        let (hdr, items, count) = parse_qlex::<64>(&cfg, &out_full[..len_full]);
        assert_eq!(hdr, cfg.header());

        let expected = [
            DecodedItem::comment(Comment::DocSingleLine, " doc line"),
            DecodedItem::ws(Whitespace::Newline(1)),
            DecodedItem::comment(Comment::SingleLine, " regular line"),
            DecodedItem::ws(Whitespace::Newline(1)), // `\n\r` coalesced as 1 lfcr newline
            DecodedItem::comment(Comment::DocMultiLine, " doc block "),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::comment(Comment::MultiLine, " block "),
            DecodedItem::ws(Whitespace::Newline(1)),
            DecodedItem::ident("let"),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::ident("_λ1"),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::punct("="),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::string(0, "a\\'b"),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::punct("+"),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::string(1, "c\\\"d\\\\"),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::punct("+"),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::string(3, "raw\\`bt"),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::punct("+"),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::string(2, "triple \\\"\"\" end"),
            DecodedItem::ws(Whitespace::Newline(1)),
            // `foo--inline\n`
            DecodedItem::ident("foo"),
            DecodedItem::comment(Comment::SingleLine, "inline"),
            DecodedItem::ws(Whitespace::Newline(1)),
            // `a+-{--adj--}b x"str"y '' "" """""" {- -} --`
            DecodedItem::ident("a"),
            DecodedItem::punct("+-"),
            DecodedItem::comment(Comment::DocMultiLine, "adj"),
            DecodedItem::ident("b"),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::ident("x"),
            DecodedItem::string(1, "str"),
            DecodedItem::ident("y"),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::string(0, ""),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::string(1, ""),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::string(2, ""),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::comment(Comment::MultiLine, " "),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::comment(Comment::SingleLine, ""),
        ];
        assert_eq!(&items[..count], &expected[..]);
    });
}

#[test]
fn tab_join_true_vs_false_and_newline_coalescing() {
    with_token_buf(|buf| {
        // 1. tab.join == true, spaces == 4: "  \t " -> Spaces(7), zero Tabs
        //    tokens.
        let cfg_join = build_parseltongue_config();
        let lex_join = Lexer::new(cfg_join.clone()).unwrap();
        let mut out = [0u8; 64];
        let n = lex_once(&lex_join, &b"  \t "[..], &mut out[..], buf).unwrap() as usize;
        let (_, items, count) = parse_qlex::<8>(&cfg_join, &out[..n]);
        assert_eq!(&items[..count], &[DecodedItem::ws(Whitespace::Spaces(7))]);

        // 2. tab.join == false, spaces == 4: "  \t\t " -> Spaces(2), Tabs(2),
        //    Spaces(1).
        let mut cfg_nojoin = build_parseltongue_config();
        cfg_nojoin.whitespace.tab = TabConfig::new(4, false);
        let lex_nojoin = Lexer::new(cfg_nojoin.clone()).unwrap();
        let n2 = lex_once(&lex_nojoin, &b"  \t\t "[..], &mut out[..], buf).unwrap() as usize;
        let (_, items2, count2) = parse_qlex::<8>(&cfg_nojoin, &out[..n2]);
        assert_eq!(&items2[..count2], &[
            DecodedItem::ws(Whitespace::Spaces(2)),
            DecodedItem::ws(Whitespace::Tabs(2)),
            DecodedItem::ws(Whitespace::Spaces(1)),
        ]);

        // 3. Newline coalescing: "\n\r" (1 lfcr) + "\r" (1 cr) + "\n" (1 lf) =
        //    Newline(3)
        let n3 = lex_once(&lex_join, &b"\n\r\r\n"[..], &mut out[..], buf).unwrap() as usize;
        let (_, items3, count3) = parse_qlex::<8>(&cfg_join, &out[..n3]);
        assert_eq!(&items3[..count3], &[DecodedItem::ws(Whitespace::Newline(3))]);

        // With crlf = true and lfcr = false: "\r\n\r\n" = Newline(2)
        let mut cfg_crlf = build_parseltongue_config();
        cfg_crlf.whitespace.lfcr = false;
        cfg_crlf.whitespace.crlf = true;
        let lex_crlf = Lexer::new(cfg_crlf.clone()).unwrap();
        let n4 = lex_once(&lex_crlf, &b"\r\n\r\n"[..], &mut out[..], buf).unwrap() as usize;
        let (_, items4, count4) = parse_qlex::<8>(&cfg_crlf, &out[..n4]);
        assert_eq!(&items4[..count4], &[DecodedItem::ws(Whitespace::Newline(2))]);
    });
}

#[test]
fn newline_unindent_strips_common_indent_and_handles_tabs_and_lfcr() {
    let mut cfg = build_parseltongue_config();
    // Add an extra small-limit unindented string rule to test straddling-tab
    // Pass B and limit enforcement after unindent.
    cfg.strings
        .insert(AsciiName::try_from_str("small_unindent").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(4),
            delim: delim_from_str("'''").unwrap(),
            limit: Limit::try_from_u32(64).unwrap(),
            multiline: true,
            newline_unindent: true,
            escape: Some(delim_from_str("\\").unwrap()),
        })
        .unwrap();
    let lexer = Lexer::new(cfg.clone()).unwrap();

    with_token_buf(|buf| {
        let mut out = [0u8; 256];

        // Case 1: Standard multiline block with blank middle line and indented
        // closing `"""`
        let src1 = "\"\"\"\n    alpha\n        beta\n\n    gamma\n    \"\"\"";
        let n1 = lex_once(&lexer, src1.as_bytes(), &mut out[..], buf).unwrap() as usize;
        let (_, items1, c1) = parse_qlex::<4>(&cfg, &out[..n1]);
        assert_eq!(&items1[..c1], &[DecodedItem::string(2, "\nalpha\n    beta\n\ngamma\n")]);

        // Case 2: Non-empty first line preserved verbatim; `\n\r` line endings
        // respected
        let src2 = "\"\"\"header\n\r    line1\n\r      line2\"\"\"";
        let n2 = lex_once(&lexer, src2.as_bytes(), &mut out[..], buf).unwrap() as usize;
        let (_, items2, c2) = parse_qlex::<4>(&cfg, &out[..n2]);
        assert_eq!(&items2[..c2], &[DecodedItem::string(2, "header\n\rline1\n\r  line2")]);

        // Case 3: Mixed spaces and straddling tabs (`tab.spaces = 4`):
        // Line 1: "  a" (2 cols) -> "a" (shrinks by 2 bytes)
        // Line 2: "\tb" (4 cols, 1-byte '\t' straddles min_indent=2) -> "  b"
        // (expands 1 -> 2 bytes via 0xFE!) Line 3: " \tc" (5 cols, 2 bytes "
        // \t" straddle min_indent=2 -> 3 spaces via [0xFF, 3]!)
        let src3 = "'''\n  a\n\tb\n \tc'''";
        let n3 = lex_once(&lexer, src3.as_bytes(), &mut out[..], buf).unwrap() as usize;
        let (_, items3, c3) = parse_qlex::<4>(&cfg, &out[..n3]);
        assert_eq!(&items3[..c3], &[DecodedItem::string(4, "\na\n  b\n   c")]);

        // A five-column indent straddles the second tab, never the first.
        let deep = "'''\n     a\n\t\tb'''";
        let n = lex_once(&lexer, deep.as_bytes(), &mut out[..], buf).unwrap() as usize;
        let (_, items, count) = parse_qlex::<4>(&cfg, &out[..n]);
        assert_eq!(&items[..count], &[DecodedItem::string(4, "\na\n   b")]);

        // Case 4: Multi-byte UTF-8 and escaped delimiter sequences inside
        // newline-unindent
        let src4 = "\"\"\"\n    λ = \\\"\"\"\n      🦀漢\"\"\"";
        let n4 = lex_once(&lexer, src4.as_bytes(), &mut out[..], buf).unwrap() as usize;
        let (_, items4, c4) = parse_qlex::<4>(&cfg, &out[..n4]);
        assert_eq!(&items4[..c4], &[DecodedItem::string(2, "\nλ = \\\"\"\"\n  🦀漢")]);
    });

    // Case 5: Post-unindent straddling-tab expansion exceeding `rule.limit`
    // fails with TokenOversize!
    let mut tight_strings = StringRules::new();
    tight_strings
        .insert(AsciiName::try_from_str("tight").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(0),
            delim: delim_from_str("'''").unwrap(),
            limit: Limit::try_from_u32(10).unwrap(),
            multiline: true,
            newline_unindent: true,
            escape: None,
        })
        .unwrap();
    let tight_cfg = Config {
        name: LangName::try_from_str("tight").unwrap(),
        version: Version::new(1, 0, 0),
        whitespace: WhitespaceConfig {
            cr: false,
            lf: true,
            lfcr: false,
            crlf: false,
            tab: TabConfig::new(8, false),
        },
        strings: tight_strings,
        comments: CommentsConfig::default(),
    };
    let tight_lexer = Lexer::new(tight_cfg).unwrap();
    with_token_buf(|buf| {
        let mut out = [0u8; 64];
        // Raw payload is 9 bytes <= 10 ("\n a\n\tb\n\tc"), but unindenting by 1
        // col expands each '\t' (8 cols) into 7 spaces -> 20 bytes > 10!
        assert_eq!(
            lex_once(&tight_lexer, &b"'''\n a\n\tb\n\tc'''"[..], &mut out[..], buf),
            Err(LexError::TokenOversize { tag: 0x50, max: 10 })
        );
    });
}

#[test]
fn sixteen_char_unicode_sentinel_lookahead_stops_punct_exactly() {
    let sixteen_crabs = "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀";
    let fifteen_crabs = "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀";
    let mut strings = StringRules::new();
    strings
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
    let cfg = Config {
        name: LangName::try_from_str("crab-lang").unwrap(),
        version: Version::new(1, 0, 0),
        whitespace: WhitespaceConfig::default(),
        strings,
        comments: CommentsConfig::default(),
    };
    let lexer = Lexer::new(cfg.clone()).unwrap();
    assert_eq!(lexer.sentinels().lookahead_chars(), 16);

    let src = concat!(
        "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀 ",
        "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀ok🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀"
    );
    with_token_buf(|buf| {
        let mut out = [0u8; 256];
        let n = lex_once(&lexer, src.as_bytes(), &mut out[..], buf).unwrap() as usize;
        let (_, items, count) = parse_qlex::<8>(&cfg, &out[..n]);
        assert_eq!(&items[..count], &[
            DecodedItem::punct(fifteen_crabs),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::string(7, "ok"),
        ]);
    });
}

#[cfg(feature = "cli")]
#[test]
fn root_parseltongue_toml_file_loads_into_lexer_and_lexes_program() {
    let cfg: Config = toml::from_str(crate::test_support::PARSELTONGUE_TOML).unwrap();
    let lexer = Lexer::new(cfg.clone()).unwrap();

    let program = concat!(
        "--- Module docs\n",
        "def greet(name) =\n",
        "\t-- join tab (4) + 2 spaces = 6 spaces\n",
        "  \t\"\"\"\n",
        "    Hello, \\\"world\\\"!\n",
        "    \"\"\"\n"
    );

    with_token_buf(|buf| {
        let mut out = [0u8; 512];
        let n = lex_once(&lexer, program.as_bytes(), &mut out[..], buf).unwrap() as usize;
        let (hdr, items, count) = parse_qlex::<32>(&cfg, &out[..n]);
        assert_eq!(hdr.name.as_str(), "ParselTongue");
        assert_eq!(hdr.version, Version::new(1, 0, 0));
        assert_eq!(&items[..count], &[
            DecodedItem::comment(Comment::DocSingleLine, " Module docs"),
            DecodedItem::ws(Whitespace::Newline(1)),
            DecodedItem::ident("def"),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::ident("greet"),
            DecodedItem::punct("("),
            DecodedItem::ident("name"),
            DecodedItem::punct(")"),
            DecodedItem::ws(Whitespace::Spaces(1)),
            DecodedItem::punct("="),
            DecodedItem::ws(Whitespace::Newline(1)),
            DecodedItem::ws(Whitespace::Spaces(4)),
            DecodedItem::comment(Comment::SingleLine, " join tab (4) + 2 spaces = 6 spaces"),
            DecodedItem::ws(Whitespace::Newline(1)),
            DecodedItem::ws(Whitespace::Spaces(6)),
            DecodedItem::string(2, "\nHello, \\\"world\\\"!\n"),
            DecodedItem::ws(Whitespace::Newline(1)),
        ]);
    });
}

#[test]
fn custom_numeric_limits_select_canonical_wire_prefix_and_enforce_exact_bounds() {
    let mut strings = StringRules::new();
    // Rule 0: limit = 5 (u8 prefix)
    strings
        .insert(AsciiName::try_from_str("lim5").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(0),
            delim: delim_from_str("'").unwrap(),
            limit: Limit::try_from_u32(5).unwrap(),
            multiline: false,
            newline_unindent: false,
            escape: None,
        })
        .unwrap();
    // Rule 1: limit = 256 (u16 LE prefix, just above U8MAX)
    strings
        .insert(AsciiName::try_from_str("lim256").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(1),
            delim: delim_from_str("\"").unwrap(),
            limit: Limit::try_from_u32(256).unwrap(),
            multiline: false,
            newline_unindent: false,
            escape: None,
        })
        .unwrap();
    // Rule 2: limit = 65536 (u24 LE prefix, just above U16MAX)
    strings
        .insert(AsciiName::try_from_str("lim65536").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(2),
            delim: delim_from_str("`").unwrap(),
            limit: Limit::try_from_u32(65_536).unwrap(),
            multiline: false,
            newline_unindent: false,
            escape: None,
        })
        .unwrap();
    // Rule 3: limit = MAX_TOKEN_LEN (1 << 20 = 1,048,576, u24 LE prefix)
    strings
        .insert(AsciiName::try_from_str("lim_max").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(3),
            delim: delim_from_str("~").unwrap(),
            limit: Limit::MAX,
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
            singleline: Default::default(),
            doc_singleline: Default::default(),
            multiline: DelimPair::try_from_strs("/*", "*/").unwrap().into(),
            doc_multiline: Default::default(),
        },
    };
    let hdr_len = 1 + 3 + 6; // [3, 'l', 'i', 'm', 1,0, 0,0, 0,0] = 10 bytes
    let lexer = Lexer::new(cfg).unwrap();

    with_token_buf(|buf| {
        let mut out = [0u8; 512];

        // limit = 5: 5 bytes succeeds (1-byte u8 prefix), 6 bytes fails
        let n5 = lex_once(&lexer, &b"'abcde'"[..], &mut out[..], buf).unwrap() as usize;
        assert_eq!(&out[hdr_len..n5], &[0x50, 5, b'a', b'b', b'c', b'd', b'e']);
        assert_eq!(
            lex_once(&lexer, &b"'abcdef'"[..], &mut out[..], buf),
            Err(LexError::TokenOversize { tag: 0x50, max: 5 })
        );

        // limit = 256: uses 2-byte u16 LE prefix; 256 succeeds, 257 fails
        let n256 = lex_once(&lexer, RepeatBytes::new(b"\"", b'a', 256, b"\""), &mut out[..], buf)
            .unwrap() as usize;
        assert_eq!(&out[hdr_len..hdr_len + 3], &[0x51, 0x00, 0x01]); // 256 in u16 LE
        assert_eq!(n256, hdr_len + 1 + 2 + 256);
        assert_eq!(
            lex_once(&lexer, RepeatBytes::new(b"\"", b'a', 257, b"\""), &mut out[..], buf),
            Err(LexError::TokenOversize {
                tag: 0x51,
                max: 256,
            })
        );

        // limit = 65536: uses 3-byte u24 LE prefix
        let n_u24_short = lex_once(&lexer, &b"`xy`"[..], &mut out[..], buf).unwrap() as usize;
        assert_eq!(&out[hdr_len..n_u24_short], &[0x52, 2, 0, 0, b'x', b'y']);

        // limit = MAX_TOKEN_LEN (1 << 20): exact 1 MiB string succeeds; 1 MiB +
        // 1 fails!
        let written_max_str = lex_once(
            &lexer,
            RepeatBytes::new(b"~", b'z', MAX_TOKEN_LEN, b"~"),
            amplify::io::NullIo,
            buf,
        )
        .unwrap();
        assert_eq!(written_max_str as usize, hdr_len + 1 + 3 + MAX_TOKEN_LEN);
        assert_eq!(
            lex_once(
                &lexer,
                RepeatBytes::new(b"~", b'z', MAX_TOKEN_LEN + 1, b"~"),
                amplify::io::NullIo,
                buf,
            ),
            Err(LexError::TokenOversize {
                tag: 0x53,
                max: MAX_TOKEN_LEN,
            })
        );

        // Comment at exact MAX_TOKEN_LEN (1 << 20) succeeds; 1 MiB + 1 fails!
        let written_max_comm = lex_once(
            &lexer,
            RepeatBytes::new(b"/*", b'c', MAX_TOKEN_LEN, b"*/"),
            amplify::io::NullIo,
            buf,
        )
        .unwrap();
        assert_eq!(written_max_comm as usize, hdr_len + 1 + 3 + MAX_TOKEN_LEN);
        assert_eq!(
            lex_once(
                &lexer,
                RepeatBytes::new(b"/*", b'c', MAX_TOKEN_LEN + 1, b"*/"),
                amplify::io::NullIo,
                buf,
            ),
            Err(LexError::TokenOversize {
                tag: 0x32,
                max: MAX_TOKEN_LEN,
            })
        );
    });
}

#[test]
fn mandatory_non_splitting_limits_for_whitespace_ident_and_punct() {
    let cfg_join = build_parseltongue_config();
    let lex_join = Lexer::new(cfg_join).unwrap();

    let mut cfg_nojoin = build_parseltongue_config();
    cfg_nojoin.whitespace.tab = TabConfig::new(4, false);
    let lex_nojoin = Lexer::new(cfg_nojoin).unwrap();

    with_token_buf(|buf| {
        let mut out = [0u8; 512];

        // 1. Spaces: 255 succeeds; 256 fails; 254 spaces + '\t' (spaces=4,
        //    join=true -> 258) fails!
        let n_sp = lex_once(&lex_join, RepeatBytes::new(b"", b' ', 255, b""), &mut out[..], buf)
            .unwrap() as usize;
        assert_eq!(&out[n_sp - 2..n_sp], &[0x42, 255]);
        assert_eq!(
            lex_once(&lex_join, RepeatBytes::new(b"", b' ', 256, b""), &mut out[..], buf),
            Err(LexError::TokenOversize {
                tag: 0x42,
                max: 255,
            })
        );
        assert_eq!(
            lex_once(&lex_join, RepeatBytes::new(b"", b' ', 254, b"\t"), &mut out[..], buf),
            Err(LexError::TokenOversize {
                tag: 0x42,
                max: 255,
            })
        );

        // 2. Tabs (join = false): 255 succeeds; 256 fails!
        let n_tb = lex_once(&lex_nojoin, RepeatBytes::new(b"", b'\t', 255, b""), &mut out[..], buf)
            .unwrap() as usize;
        assert_eq!(&out[n_tb - 2..n_tb], &[0x43, 255]);
        assert_eq!(
            lex_once(&lex_nojoin, RepeatBytes::new(b"", b'\t', 256, b""), &mut out[..], buf),
            Err(LexError::TokenOversize {
                tag: 0x43,
                max: 255,
            })
        );

        // 3. Newlines: 255 succeeds; 256 fails!
        let n_nl = lex_once(&lex_join, RepeatBytes::new(b"", b'\n', 255, b""), &mut out[..], buf)
            .unwrap() as usize;
        assert_eq!(&out[n_nl - 2..n_nl], &[0x41, 255]);
        assert_eq!(
            lex_once(&lex_join, RepeatBytes::new(b"", b'\n', 256, b""), &mut out[..], buf),
            Err(LexError::TokenOversize {
                tag: 0x41,
                max: 255,
            })
        );

        // 4. Ident: 255 ASCII bytes succeeds; 256 ASCII bytes fails!
        let n_id = lex_once(&lex_join, RepeatBytes::new(b"", b'x', 255, b""), &mut out[..], buf)
            .unwrap() as usize;
        assert_eq!(&out[19..21], &[0x10, 255]);
        assert_eq!(n_id, 19 + 2 + 255);
        assert_eq!(
            lex_once(&lex_join, RepeatBytes::new(b"", b'x', 256, b""), &mut out[..], buf),
            Err(LexError::TokenOversize {
                tag: 0x10,
                max: 255,
            })
        );
        // Multi-byte Ident: 85 * '漢' (3 bytes each) = 255 bytes succeeds; 86 *
        // '漢' = 258 bytes fails!
        let mut utf8_id = [0u8; 258];
        for i in 0..86 {
            utf8_id[i * 3..i * 3 + 3].copy_from_slice("漢".as_bytes());
        }
        assert!(lex_once(&lex_join, &utf8_id[..255], &mut out[..], buf).is_ok());
        assert_eq!(
            lex_once(&lex_join, &utf8_id[..258], &mut out[..], buf),
            Err(LexError::TokenOversize {
                tag: 0x10,
                max: 255,
            })
        );

        // 5. Punct: 32 chars succeeds (including 32 * 4-byte '🦀' = 128 bytes);
        //    33 chars fails!
        assert!(
            lex_once(&lex_join, RepeatBytes::new(b"", b'+', 32, b""), &mut out[..], buf).is_ok()
        );
        assert_eq!(
            lex_once(&lex_join, RepeatBytes::new(b"", b'+', 33, b""), &mut out[..], buf),
            Err(LexError::TokenOversize { tag: 0x20, max: 32 })
        );

        let mut crabs = [0u8; 33 * 4];
        for i in 0..33 {
            crabs[i * 4..i * 4 + 4].copy_from_slice("🦀".as_bytes());
        }
        let n_crabs = lex_once(&lex_join, &crabs[..32 * 4], &mut out[..], buf).unwrap() as usize;
        assert_eq!(&out[19..21], &[0x20, 128]);
        assert_eq!(n_crabs, 19 + 2 + 128);
        assert_eq!(
            lex_once(&lex_join, &crabs[..33 * 4], &mut out[..], buf),
            Err(LexError::TokenOversize { tag: 0x20, max: 32 })
        );
    });
}

#[test]
fn rejects_consecutive_same_type_and_subtype_and_malformed_inputs() {
    let lexer = Lexer::new(build_parseltongue_config()).unwrap();

    with_token_buf(|buf| {
        let mut out = [0u8; 256];

        // Disallowed consecutive same (type, subtype)
        for (bad_src, expected_tag) in [
            ("'a''b'", 0x50u8),
            ("\"a\"\"b\"", 0x51),
            ("\"\"\"a\"\"\"\"\"\"b\"\"\"", 0x52),
            ("`a``b`", 0x53),
            ("{-a-}{-b-}", 0x32),
            ("{--a--}{--b--}", 0x34),
        ] {
            assert_eq!(
                lex_once(&lexer, bad_src.as_bytes(), &mut out[..], buf),
                Err(LexError::ConsecutiveSameToken { tag: expected_tag }),
                "expected ConsecutiveSameToken on {bad_src:?}"
            );
        }

        // Distinct subtypes back-to-back remain valid
        for valid_src in ["'a'\"b\"", "{-a-}{--b--}", "\n    "] {
            assert!(
                lex_once(&lexer, valid_src.as_bytes(), &mut out[..], buf).is_ok(),
                "expected distinct-subtype sequence {valid_src:?} to succeed"
            );
        }

        // Unterminated strings & trailing escape at EOF
        assert_eq!(
            lex_once(&lexer, &b"'unterminated"[..], &mut out[..], buf),
            Err(LexError::UnterminatedString { ty: u4::with(0) })
        );
        assert_eq!(
            lex_once(&lexer, &b"'trailing\\"[..], &mut out[..], buf),
            Err(LexError::UnterminatedString { ty: u4::with(0) })
        );

        // Raw newline inside multiline = false string (both unescaped and after
        // escape prefix)
        assert_eq!(
            lex_once(&lexer, &b"'line1\nline2'"[..], &mut out[..], buf),
            Err(LexError::NewlineInSingleLineString { ty: u4::with(0) })
        );
        assert_eq!(
            lex_once(&lexer, &b"'line1\\\nline2'"[..], &mut out[..], buf),
            Err(LexError::NewlineInSingleLineString { ty: u4::with(0) })
        );

        // Unterminated multiline comments
        assert_eq!(
            lex_once(&lexer, &b"{- unterminated"[..], &mut out[..], buf),
            Err(LexError::UnterminatedComment {
                kind: Comment::MultiLine,
            })
        );
        assert_eq!(
            lex_once(&lexer, &b"{-- unterminated -}"[..], &mut out[..], buf),
            Err(LexError::UnterminatedComment {
                kind: Comment::DocMultiLine,
            })
        );

        // Invalid UTF-8
        assert_eq!(
            lex_once(&lexer, &[b'x', 0xFF, b'y'][..], &mut out[..], buf),
            Err(LexError::InvalidUtf8)
        );

        // Output buffer too small -> LexError::Io
        let mut tiny_out = [0u8; 4];
        assert!(matches!(
            lex_once(&lexer, &b"abc"[..], &mut tiny_out[..], buf),
            Err(LexError::Io(_))
        ));
        let _ = ConfinedIoError::Oversize { count: 1, max: 0 };
    });
}
