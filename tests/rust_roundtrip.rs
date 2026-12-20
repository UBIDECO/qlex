//! Public API and wire compatibility for ordered alternatives and short
//! literals.

#![cfg(feature = "cli")]

use std::num::NonZeroU32;

use amplify::num::u2;
use qlex::{
    Comment, Config, DecodeStreamError, Decoder, LexError, Lexer, MAX_TOKEN_LEN, PostProcessor,
    StreamFormat, TokenBuf,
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
        0x20, b'&', 0x20, b'\'', 0x10, 1, b'a', 0x42, 1, 0x50, 2, 0xce, 0xbb, 0x42, 1, 0x50, 2,
        b'\\', b'n',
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
fn post_process_tracks_rust_brackets_around_lifetimes_and_literals() {
    let lexer = Lexer::new(toml::from_str(RUST).unwrap()).unwrap();
    let mut buf = scratch();
    let source = b"&'static [T] // )\n{ f(\"[\", '<') < 5 }";
    let mut qlex = Vec::new();
    lexer
        .lex_std(&source[..], &mut qlex, &mut buf, NonZeroU32::MIN, |d| panic!("{d:?}"))
        .unwrap();
    let post = PostProcessor::new(lexer.into_config()).unwrap();
    let mut plex = Vec::new();
    post.process_std(&qlex[..], &mut plex, &mut buf).unwrap();
    let body = plex.strip_prefix(HEADER).unwrap();
    assert!(body.starts_with(b"\x20&\x20'\x10\x06static\x42\x01\x70\x01\0\0\x10\x01T\x71\x01\0\0"));
    assert!(body.ends_with(b"\x71\0\x01\0\x42\x01\x20<\x42\x01\x10\x015\x42\x01\x71\x02\0\0"));
    let decoder = Decoder::new(post.into_config()).unwrap();
    let mut restored = Vec::new();
    decoder
        .decode_format_std(StreamFormat::Plex, &plex[..], &mut restored, &mut buf)
        .unwrap();
    assert_eq!(restored, source);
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
    type Kind = fn(u2) -> Comment;
    let kinds = [
        (Comment::SingleLine as Kind, [0x31, 0x35, 0x39, 0x3d], ["//x", "#x", "--x", "%x"]),
        (Comment::MultiLine, [0x32, 0x36, 0x3a, 0x3e], ["/*x*/", "{-x-}", "((x))", "(*x*)"]),
        (Comment::DocSingleLine, [0x33, 0x37, 0x3b, 0x3f], ["///x", "##x", "---x", "%%x"]),
        (Comment::DocMultiLine, [0x34, 0x38, 0x3c, 0x30], [
            "/**x*/", "{--x--}", "(((x)))", "(**x**)",
        ]),
    ];
    for (kind, tags, sources) in kinds {
        for (index, (tag, source)) in tags.into_iter().zip(sources).enumerate() {
            assert_eq!(kind(u2::with(index as u8)).subtype_nibble(), tag & 15);
            check_wire(&lexer, &decoder, &mut buf, source, &[tag, 1, 0, 0, b'x']);
        }
    }
    check_wire(&lexer, &decoder, &mut buf, "{-*/-}", &[0x36, 2, 0, 0, b'*', b'/']);
    for record in [&b"\x36\x02\0\0-}"[..], b"\x3f\x01\0\0\n", b"\x20#"] {
        let wire = [HEADER, record].concat();
        assert!(matches!(
            decoder.decode_std(&wire[..], Vec::new(), &mut buf),
            Err(DecodeStreamError::InvalidTokenPayload { .. })
        ));
    }
}

#[test]
fn files_carry_a_signature_which_streams_do_not() {
    use std::fs::{self, File};
    use std::io::{Seek, Write};

    let dir = std::env::temp_dir().join(format!("qlex-files-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = |name: &str, content: &[u8]| {
        let mut file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(dir.join(name))
            .unwrap();
        file.write_all(content).unwrap();
        file.rewind().unwrap();
        file
    };

    let lexer = Lexer::new(toml::from_str(RUST).unwrap()).unwrap();
    let mut buf = scratch();
    let source = b"f(x)\n";
    let mut stream = Vec::new();
    lexer
        .lex_std(&source[..], &mut stream, &mut buf, NonZeroU32::MIN, |d| panic!("{d:?}"))
        .unwrap();
    assert!(stream.starts_with(HEADER));

    let mut qlex = file("a.qlex", b"");
    let written = lexer
        .lex_file(&source[..], &qlex, &mut buf, NonZeroU32::MIN, |d| panic!("{d:?}"))
        .unwrap();
    let content = fs::read(dir.join("a.qlex")).unwrap();
    assert_eq!(written, content.len() as u64);
    assert_eq!(content, [b"QLEX", &stream[..]].concat());
    qlex.rewind().unwrap();
    assert_eq!(StreamFormat::read_magic(&qlex), Ok(StreamFormat::Qlex));
    qlex.rewind().unwrap();

    let post = PostProcessor::new(lexer.into_config()).unwrap();
    let mut plex = file("a.plex", b"");
    let written = post.process_file(&qlex, &plex, &mut buf).unwrap();
    let content = fs::read(dir.join("a.plex")).unwrap();
    assert_eq!(written, content.len() as u64);
    assert!(content.starts_with(&[b"PLEX", HEADER].concat()));
    // Its own output is not a valid input, nor is a bare stream.
    plex.rewind().unwrap();
    assert!(matches!(
        post.process_file(&plex, &file("b.plex", b""), &mut buf),
        Err(qlex::PostFailure::Decode(DecodeStreamError::FormatMismatch {
            expected: StreamFormat::Qlex,
            found: StreamFormat::Plex,
        }))
    ));
    assert!(matches!(
        post.process_file(&file("bare.qlex", &stream), &file("c.plex", b""), &mut buf),
        Err(qlex::PostFailure::Decode(DecodeStreamError::InvalidMagic))
    ));

    let decoder = Decoder::new(post.into_config()).unwrap();
    for (format, file) in [(StreamFormat::Qlex, &mut qlex), (StreamFormat::Plex, &mut plex)] {
        file.rewind().unwrap();
        let mut restored = Vec::new();
        assert_eq!(
            decoder.decode_file(file, &mut restored, &mut buf),
            Ok((format, source.len() as u64))
        );
        assert_eq!(restored, source);
    }
    for (name, bad) in [("0", &b""[..]), ("1", b"QLE"), ("2", b"NOPE"), ("3", &stream[..])] {
        assert_eq!(
            decoder.decode_file(&file(name, bad), Vec::new(), &mut buf),
            Err(DecodeStreamError::InvalidMagic)
        );
    }
    fs::remove_dir_all(&dir).unwrap();
}
