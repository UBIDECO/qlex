use super::{DecodedItem, StepReader, lex_once, parse_qlex};
use crate::test_support::{build_parseltongue_config, with_token_buf};
use crate::{
    AsciiName, Config, ConfigError, DecodeStreamError, Decoder, LexError, Lexer, Limit,
    MAX_TOKEN_LEN, MaxLen, delim_from_str,
};

pub(super) fn limited(chars: usize, error: bool) -> Config {
    let mut cfg = build_parseltongue_config();
    let mut rule = cfg.strings.get("single").unwrap().clone();
    rule.max_len = Some(MaxLen { chars, error });
    cfg.strings
        .insert(AsciiName::try_from_str("single").unwrap(), rule)
        .unwrap();
    cfg
}

#[test]
fn character_bounds_validate_independently_of_byte_limits() {
    for (error, max) in [(false, 16), (true, MAX_TOKEN_LEN)] {
        for chars in [0, max + 1] {
            assert_eq!(
                limited(chars, error).validate(),
                Err(ConfigError::InvalidMaxLen { chars, max })
            );
        }
        limited(max, error).validate().unwrap();
    }
    let mut cfg = limited(1, false);
    let mut rule = cfg.strings.get("single").unwrap().clone();
    rule.limit = Limit::MIN;
    cfg.strings
        .insert(AsciiName::try_from_str("single").unwrap(), rule)
        .unwrap();
    let lexer = Lexer::new(cfg).unwrap();
    with_token_buf(|buf| {
        assert_eq!(
            lex_once(&lexer, "'λ'".as_bytes(), &mut [0; 128][..], buf),
            Err(LexError::TokenOversize { tag: 0x50, max: 1 })
        );
    });
}

#[test]
fn short_strings_and_fallback_roundtrip_across_byte_boundaries() {
    let cfg = limited(1, false);
    let lexer = Lexer::new(cfg.clone()).unwrap();
    let decoder = Decoder::new(cfg).unwrap();
    with_token_buf(|buf| {
        for (source, expected) in [
            ("'λ'", &[DecodedItem::string(0, "λ")][..]),
            ("'\\n'", &[DecodedItem::string(0, "\\n")]),
            ("'\\''", &[DecodedItem::string(0, "\\'")]),
            ("''", &[DecodedItem::string(0, "")]),
            ("'a", &[DecodedItem::punct('\''), DecodedItem::ident("a")]),
            ("&'static", &[
                DecodedItem::punct('&'),
                DecodedItem::punct('\''),
                DecodedItem::ident("static"),
            ]),
            ("'ab'", &[
                DecodedItem::punct('\''),
                DecodedItem::ident("ab"),
                DecodedItem::punct('\''),
            ]),
            ("'!!'", &[
                DecodedItem::punct('\''),
                DecodedItem::punct('!'),
                DecodedItem::punct('!'),
                DecodedItem::punct('\''),
            ]),
            ("<'x'>", &[
                DecodedItem::punct('<'),
                DecodedItem::string(0, "x"),
                DecodedItem::punct('>'),
            ]),
            ("'\\", &[DecodedItem::punct('\''), DecodedItem::punct('\\')]),
            ("'a\n", &[DecodedItem::punct('\''), DecodedItem::ident("a"), DecodedItem::newline(1)]),
        ] {
            let input = StepReader {
                src: source.as_bytes(),
                step: 1,
            };
            let mut encoded = [0; 128];
            let n = lex_once(&lexer, input, &mut encoded[..], buf).unwrap() as usize;
            let (_, tokens, count) = parse_qlex::<8>(lexer.config(), &encoded[..n]);
            assert_eq!(&tokens[..count], expected, "{source}");
            let mut out = [0; 64];
            let len = decoder.decode(&encoded[..n], &mut out[..], buf).unwrap();
            assert_eq!(&out[..len as usize], source.as_bytes());
        }
    });
}

#[test]
fn longest_escape_and_maximum_lookahead() {
    let mut cfg = limited(16, false);
    let mut rule = cfg.strings.get("single").unwrap().clone();
    let delim = "abcdefghijklmnop";
    let escape = "ABCDEFGHIJKLMNOP";
    rule.delim = delim_from_str(delim).unwrap();
    rule.escape = Some(delim_from_str(escape).unwrap());
    rule.limit = Limit::BITS_16;
    cfg.strings
        .insert(AsciiName::try_from_str("single").unwrap(), rule)
        .unwrap();
    let lexer = Lexer::new(cfg).unwrap();
    let mut source = [0u8; 304];
    source[..16].copy_from_slice(delim.as_bytes());
    for chunk in source[16..288].as_chunks_mut::<17>().0 {
        chunk[..16].copy_from_slice(escape.as_bytes());
        chunk[16] = b'x';
    }
    source[288..].copy_from_slice(delim.as_bytes());
    with_token_buf(|buf| {
        let mut encoded = [0; 512];
        let n = lex_once(
            &lexer,
            StepReader {
                src: &source,
                step: 1,
            },
            &mut encoded[..],
            buf,
        )
        .unwrap();
        let (_, tokens, count) = parse_qlex::<1>(lexer.config(), &encoded[..n as usize]);
        assert_eq!(count, 1);
        assert_eq!(tokens[0].payload, &source[16..288]);
    });
}

#[test]
fn decoder_rejects_excess_characters_and_complete_strings_hidden_in_runs() {
    with_token_buf(|buf| {
        for error in [true, false] {
            let lexer = Lexer::new(limited(1, error)).unwrap();
            let mut bytes = [0; 64];
            let n = lex_once(&lexer, &b""[..], &mut bytes[..], buf).unwrap() as usize;
            let decoder = Decoder::new(lexer.into_config()).unwrap();
            for record in [&b"\x50\x02ab"[..], b"\x50\x03\\na", b"\x20\"", b"\x20_"] {
                bytes[n..n + record.len()].copy_from_slice(record);
                assert!(matches!(
                    decoder.decode(&bytes[..n + record.len()], &mut [0; 64][..], buf),
                    Err(DecodeStreamError::InvalidTokenPayload { .. })
                ));
            }
            if error {
                bytes[n..n + 2].copy_from_slice(b"\x20'");
                assert!(matches!(
                    decoder.decode(&bytes[..n + 2], &mut [0; 64][..], buf),
                    Err(DecodeStreamError::InvalidTokenPayload { .. })
                ));
            }
        }
    });
}
