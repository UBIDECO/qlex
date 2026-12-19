//! Public API and wire compatibility for ordered alternatives and short
//! literals.

#![cfg(feature = "cli")]

use std::num::NonZeroU32;

use qlex::{
    Comment, CommentKind, Config, DecodeStreamError, Decoder, LexError, Lexer, MAX_TOKEN_LEN,
    TokenBuf,
};

const RUST: &str = include_str!("../example/rust.toml");
const HEADER: &[u8] = b"\x04Rust\x01\0\x64\0\x01\0";

fn scratch() -> Box<TokenBuf> {
    vec![0; MAX_TOKEN_LEN]
        .into_boxed_slice()
        .try_into()
        .unwrap()
}

fn check_wire(lexer: &Lexer, decoder: &Decoder, buf: &mut TokenBuf, source: &str, records: &[u8]) {
    let mut wire = Vec::new();
    lexer
        .lex_std(source.as_bytes(), &mut wire, buf, NonZeroU32::MIN, |e| panic!("{e:?}"))
        .unwrap();
    assert_eq!(wire.strip_prefix(HEADER).unwrap(), records, "{source}");
    let mut restored = Vec::new();
    decoder.decode_std(&wire[..], &mut restored, buf).unwrap();
    assert_eq!(restored, source.as_bytes());
}

#[test]
fn rust_markers_and_lifetimes_keep_their_spelling() {
    let config: Config = toml::from_str(RUST).unwrap();
    let lexer = Lexer::new(config.clone()).unwrap();
    let decoder = Decoder::new(config).unwrap();
    let mut buf = scratch();
    check_wire(&lexer, &decoder, &mut buf, "///x\n//!y\n/**a*//*!b*/", &[
        0x33, 1, 0, 0, b'x', 0x41, 1, 0x37, 1, 0, 0, b'y', 0x41, 1, 0x34, 1, 0, 0, b'a', 0x38, 1,
        0, 0, b'b',
    ]);
    check_wire(&lexer, &decoder, &mut buf, "&'a 'λ' '\\n'", &[
        0x20, 2, b'&', b'\'', 0x10, 1, b'a', 0x42, 1, 0x50, 2, 0xce, 0xbb, 0x42, 1, 0x50, 2, b'\\',
        b'n',
    ]);
    let mut diagnostic = None;
    assert!(
        lexer
            .lex_std(&b"/*!a*//*!b*/"[..], Vec::new(), &mut buf, NonZeroU32::MIN, |e| {
                diagnostic = Some(e.error);
            })
            .is_err()
    );
    assert_eq!(diagnostic, Some(LexError::ConsecutiveSameToken { tag: 0x38 }));
    let repeated = [HEADER, b"\x38\0\0\0\x38\0\0\0"].concat();
    assert_eq!(
        decoder.decode_std(&repeated[..], Vec::new(), &mut buf),
        Err(DecodeStreamError::ConsecutiveSameToken { tag: 0x38 })
    );
    for tag in [0x30, 0x35, 0x36, 0x39, 0x3f] {
        let wire = [HEADER, &[tag, 0, 0, 0]].concat();
        assert_eq!(
            decoder.decode_std(&wire[..], Vec::new(), &mut buf),
            Err(DecodeStreamError::UnconfiguredComment {
                kind: Comment::from_subtype_nibble(tag & 15).unwrap(),
            })
        );
    }
}

#[test]
fn all_comment_tags_select_their_own_delimiters() {
    let mut cfg: Config = toml::from_str(RUST).unwrap();
    cfg.comments = toml::from_str(
        r###"
        singleline = ["//", "#", "--", "%"]
        multiline = [
            { start = "/*", end = "*/" }, { start = "{-", end = "-}" },
            { start = "((", end = "))" }, { start = "(*", end = "*)" }
        ]
        doc-singleline = ["///", "##", "---", "%%"]
        doc-multiline = [
            { start = "/**", end = "*/" }, { start = "{--", end = "--}" },
            { start = "(((", end = ")))" }, { start = "(**", end = "**)" }
        ]
    "###,
    )
    .unwrap();
    let lexer = Lexer::new(cfg.clone()).unwrap();
    let decoder = Decoder::new(cfg).unwrap();
    let mut buf = scratch();
    for (kind, tags, sources) in [
        (CommentKind::SingleLine, [0x31, 0x35, 0x39, 0x3d], ["//x", "#x", "--x", "%x"]),
        (CommentKind::MultiLine, [0x32, 0x36, 0x3a, 0x3e], ["/*x*/", "{-x-}", "((x))", "(*x*)"]),
        (CommentKind::DocSingleLine, [0x33, 0x37, 0x3b, 0x3f], ["///x", "##x", "---x", "%%x"]),
        (CommentKind::DocMultiLine, [0x34, 0x38, 0x3c, 0x30], [
            "/**x*/", "{--x--}", "(((x)))", "(**x**)",
        ]),
    ] {
        assert_eq!(Comment::new(kind, 4), None);
        for (index, (tag, source)) in tags.into_iter().zip(sources).enumerate() {
            assert_eq!(Comment::new(kind, index).unwrap().subtype_nibble(), tag & 15);
            check_wire(&lexer, &decoder, &mut buf, source, &[tag, 1, 0, 0, b'x']);
        }
    }
    check_wire(&lexer, &decoder, &mut buf, "{-*/-}", &[0x36, 2, 0, 0, b'*', b'/']);
    for record in [&b"\x36\x02\0\0-}"[..], b"\x3f\x01\0\0\n", b"\x20\x02(*"] {
        let wire = [HEADER, record].concat();
        assert!(matches!(
            decoder.decode_std(&wire[..], Vec::new(), &mut buf),
            Err(DecodeStreamError::InvalidTokenPayload { .. })
        ));
    }
}
