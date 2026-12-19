use core::num::NonZeroU32;

use amplify::io::traits::Read;
use amplify::io::{ErrorKind, IoError, IoResult, NullIo};
use amplify::num::u4;

use super::{RepeatBytes, StepReader};
use crate::test_support::{build_parseltongue_config, with_token_buf};
use crate::{
    Comment, LexDiagnostic, LexError, LexFailure, Lexer, MAX_TOKEN_LEN, SourcePosition, SourceSpan,
    TokenBuf,
};

fn at(error: LexError, start: (u64, u64, u64), end: (u64, u64, u64)) -> LexDiagnostic {
    let pos = |(offset, line, column)| SourcePosition {
        offset,
        line,
        column,
    };
    LexDiagnostic {
        error,
        span: SourceSpan {
            start: pos(start),
            end: pos(end),
        },
    }
}

fn check(lexer: &Lexer, src: impl Read, buf: &mut TokenBuf, expected: &[LexDiagnostic]) {
    let mut count = 0;
    let result = lexer.lex(src, NullIo, buf, NonZeroU32::MAX, |diagnostic| {
        assert_eq!(diagnostic, expected[count]);
        count += 1;
    });
    assert_eq!(count, expected.len());
    assert_eq!(
        result,
        Err(LexFailure::Reported {
            count: count as u32,
            limit_reached: false
        })
    );
}

#[test]
fn locations_follow_source_across_tokens_and_split_line_endings() {
    let lexer = Lexer::new(build_parseltongue_config()).unwrap();
    let src = "{-中\r\n🙂-}\t'a''漢' 'oops\\\r\nβ\n\r`z``w`\r\"\"\"cut".as_bytes();
    let expected = [
        at(LexError::ConsecutiveSameToken { tag: 0x50 }, (17, 2, 8), (22, 2, 11)),
        at(LexError::NewlineInSingleLineString { ty: u4::with(0) }, (29, 2, 18), (30, 3, 1)),
        at(LexError::ConsecutiveSameToken { tag: 0x53 }, (38, 5, 4), (41, 5, 7)),
        at(LexError::UnterminatedString { ty: u4::with(2) }, (42, 6, 1), (45, 6, 4)),
    ];
    with_token_buf(|buf| {
        for step in [1, 2, 7, 4096] {
            check(&lexer, StepReader { src, step }, buf, &expected);
        }
        check(&lexer, &b"'bad\n{-- text\nmore"[..], buf, &[
            at(LexError::NewlineInSingleLineString { ty: u4::with(0) }, (4, 1, 5), (5, 2, 1)),
            at(
                LexError::UnterminatedComment {
                    kind: Comment::DocMultiLine,
                },
                (5, 2, 1),
                (8, 2, 4),
            ),
        ]);
    });
}

#[test]
fn lf_only_rules_still_point_at_the_original_crlf() {
    let mut config = build_parseltongue_config();
    config.whitespace = crate::WhitespaceConfig::default();
    let lexer = Lexer::new(config).unwrap();
    with_token_buf(|buf| {
        let src = StepReader {
            src: b"'bad\r\nnext 'a''b'",
            step: 1,
        };
        check(&lexer, src, buf, &[
            at(LexError::NewlineInSingleLineString { ty: u4::with(0) }, (4, 1, 5), (6, 2, 1)),
            at(LexError::ConsecutiveSameToken { tag: 0x50 }, (14, 2, 9), (17, 2, 12)),
        ]);
    });
}

#[test]
fn invalid_utf8_preserves_lookahead_order_surrounding_delimiters_and_context() {
    let lexer = Lexer::new(build_parseltongue_config()).unwrap();
    let src = b"'a''b'\xffx\xe2\x82'c''d'\n'hi\xffbye' {-bad\xfe-} 'e''f'\xf0\x9f";
    let duplicate = LexError::ConsecutiveSameToken { tag: 0x50 };
    let expected = [
        at(duplicate.clone(), (3, 1, 4), (6, 1, 7)),
        at(LexError::InvalidUtf8, (6, 1, 7), (7, 1, 8)),
        at(LexError::InvalidUtf8, (8, 1, 9), (10, 1, 10)),
        at(duplicate.clone(), (13, 1, 13), (16, 1, 16)),
        at(LexError::InvalidUtf8, (20, 2, 4), (21, 2, 5)),
        at(LexError::InvalidUtf8, (31, 2, 15), (32, 2, 16)),
        at(duplicate.clone(), (38, 2, 22), (41, 2, 25)),
        at(LexError::InvalidUtf8, (41, 2, 25), (43, 2, 26)),
    ];
    with_token_buf(|buf| {
        for step in [1, 2, 7, 4096] {
            check(&lexer, StepReader { src, step }, buf, &expected);
        }
        let mut split = [b'x'; 4104];
        split[..2].copy_from_slice(b"--");
        split[4095..].copy_from_slice(b"\xe2\x82\n'a''b'");
        check(&lexer, &split[..], buf, &[
            at(LexError::InvalidUtf8, (4095, 1, 4096), (4097, 1, 4097)),
            at(duplicate, (4101, 2, 4), (4104, 2, 7)),
        ]);
    });
}

#[test]
fn recovery_does_not_create_spurious_adjacent_tags_or_repeat_errors_at_eof() {
    let lexer = Lexer::new(build_parseltongue_config()).unwrap();
    with_token_buf(|buf| {
        check(&lexer, &b"word\xffword '{-\xff"[..], buf, &[
            at(LexError::InvalidUtf8, (4, 1, 5), (5, 1, 6)),
            at(LexError::InvalidUtf8, (13, 1, 14), (14, 1, 15)),
        ]);
        check(&lexer, &b"{-\xff"[..], buf, &[at(LexError::InvalidUtf8, (2, 1, 3), (3, 1, 4))]);
    });
}

#[test]
fn oversized_tokens_report_once_and_resume_at_the_real_boundary() {
    let lexer = Lexer::new(build_parseltongue_config()).unwrap();
    with_token_buf(|buf| {
        // Each suffix contains another invalid token. In the oversized
        // string the escaped quote and comment opener are still payload.
        for (prefix, byte, len, suffix, tag, max) in [
            (&b""[..], b'a', 900, &b" 'x''y'"[..], 0x10, 255),
            (b"", b'+', 100, b" 'x''y'", 0x20, 32),
            (b"", b' ', 800, b"'x''y'", 0x42, 255),
            (b"'", b'x', 300, b"\\'and{-more' 'x''y'", 0x50, 255),
            (b"{-", b'x', MAX_TOKEN_LEN + 16, b"-} 'x''y'", 0x32, MAX_TOKEN_LEN),
        ] {
            let src = RepeatBytes::new(prefix, byte, len, suffix);
            let first = (prefix.len() + max) as u64;
            let end = (prefix.len() + len + suffix.len()) as u64;
            check(&lexer, src, buf, &[
                at(
                    LexError::TokenOversize { tag, max },
                    (first, 1, first + 1),
                    (first + 1, 1, first + 2),
                ),
                at(
                    LexError::ConsecutiveSameToken { tag: 0x50 },
                    (end - 3, 1, end - 2),
                    (end, 1, end + 1),
                ),
            ]);
        }
        check(&lexer, RepeatBytes::new(b"", b' ', 254, b"\t\t\t"), buf, &[at(
            LexError::TokenOversize {
                tag: 0x42,
                max: 255,
            },
            (254, 1, 255),
            (255, 1, 256),
        )]);
        check(&lexer, RepeatBytes::new(b"", b'a', 254, "漢字".as_bytes()), buf, &[at(
            LexError::TokenOversize {
                tag: 0x10,
                max: 255,
            },
            (254, 1, 255),
            (257, 1, 256),
        )]);
    });
}

#[test]
fn unindent_overflow_marks_the_original_tab_or_full_scalar() {
    let mut config = build_parseltongue_config();
    config.whitespace.tab.spaces = 8;
    let mut rule = config.strings.get("tripple").unwrap().clone();
    rule.limit = crate::Limit::try_from_u32(11).unwrap();
    config
        .strings
        .insert(crate::AsciiName::try_from_str("tripple").unwrap(), rule)
        .unwrap();
    let lexer = Lexer::new(config).unwrap();
    let oversize = LexError::TokenOversize { tag: 0x52, max: 11 };
    with_token_buf(|buf| {
        check(&lexer, "\"\"\"\n a\n\t漢\"\"\" 'a''b'".as_bytes(), buf, &[
            at(oversize.clone(), (8, 3, 2), (11, 3, 3)),
            at(LexError::ConsecutiveSameToken { tag: 0x50 }, (18, 3, 10), (21, 3, 13)),
        ]);
        check(&lexer, "\"\"\"xx\n a\n\tb\"\"\"".as_bytes(), buf, &[at(
            oversize,
            (9, 3, 1),
            (10, 3, 2),
        )]);
    });
}

#[test]
fn limits_stop_immediately_and_errors_suppress_further_output() {
    let lexer = Lexer::new(build_parseltongue_config()).unwrap();
    with_token_buf(|buf| {
        for limit in [1, 2, 20] {
            let mut src = StepReader {
                src: &[0xff; 30],
                step: 1,
            };
            let mut count = 0;
            let result = lexer.lex(&mut src, NullIo, buf, NonZeroU32::new(limit).unwrap(), |d| {
                assert_eq!(d.span.start.offset, u64::from(count));
                count += 1;
            });
            assert_eq!(count, limit);
            assert_eq!(src.src.len(), 30 - limit as usize);
            assert_eq!(
                result,
                Err(LexFailure::Reported {
                    count,
                    limit_reached: true
                })
            );
        }
        let mut long = RepeatBytes::new(b"", b'+', 1_000_000, b"");
        assert!(matches!(
            lexer.lex(&mut long, NullIo, buf, NonZeroU32::MIN, |_| {}),
            Err(LexFailure::Reported {
                count: 1,
                limit_reached: true
            })
        ));
        assert!(long.repeat_rem >= 1_000_000 - 4096);

        // Header and first string fit exactly. Any later write would fail.
        let mut prefix = [0u8; 22];
        let result =
            lexer.lex(&b"'a''b' valid 'c''d'"[..], &mut prefix[..], buf, NonZeroU32::MAX, |d| {
                assert_eq!(d.error, LexError::ConsecutiveSameToken { tag: 0x50 });
            });
        assert_eq!(
            result,
            Err(LexFailure::Reported {
                count: 2,
                limit_reached: false
            })
        );
        assert_eq!(&prefix[19..], &[0x50, 1, b'a']);
    });
}

#[test]
fn interrupted_reads_retry_and_fatal_errors_stop_after_prior_diagnostics() {
    struct BrokenReader(u8);
    impl Read for BrokenReader {
        fn read(&mut self, dst: &mut [u8]) -> IoResult<usize> {
            self.0 += 1;
            match self.0 {
                1 => Err(IoError::from_kind(ErrorKind::Interrupted)),
                2 => {
                    dst[0] = 0xff;
                    Ok(1)
                }
                3 => Err(IoError::from_kind(ErrorKind::BrokenPipe)),
                _ => panic!("read after fatal error"),
            }
        }
    }
    let lexer = Lexer::new(build_parseltongue_config()).unwrap();
    with_token_buf(|buf| {
        let mut count = 0;
        let result = lexer.lex(BrokenReader(0), NullIo, buf, NonZeroU32::MAX, |d| {
            assert_eq!(d.error, LexError::InvalidUtf8);
            count += 1;
        });
        assert_eq!(count, 1);
        assert_eq!(
            result,
            Err(LexFailure::Fatal(LexError::Io(IoError::from_kind(ErrorKind::BrokenPipe))))
        );
    });
}

#[test]
fn strict_character_errors_point_to_the_first_excess_scalar_and_recover() {
    let lexer = Lexer::new(super::limits::limited(1, true)).unwrap();
    let err = LexError::StringTooLong { ty: u4::with(0), max: 1 };
    with_token_buf(|buf| {
        check(&lexer, "'λabc' '\\nx'".as_bytes(), buf, &[
            at(err.clone(), (3, 1, 3), (4, 1, 4)),
            at(err, (11, 1, 11), (12, 1, 12)),
        ]);
    });
}
