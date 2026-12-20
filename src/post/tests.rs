use core::cell::Cell;
use core::iter::{FusedIterator, repeat_n};
use core::num::{NonZeroU8, NonZeroU32};

use amplify::io::NullIo;
use strict_encoding::{DecodeError, StrictDecode, StrictEncode, StrictReader, StrictWriter};

use super::machine::{Output, PushdownMachine, with_stack};
use super::reader::Located;
use super::*;
use crate::decoder::{StreamReader, read_plex};
use crate::test_support::{build_parseltongue_config, with_token_buf};
use crate::{
    BracketKind, BracketSet, DecodeStreamError, Decoder, DepthLimit, Lexer, PostDiagnostic,
    PostError, SourcePosition, SourceSpan, StreamFormat, Token, Whitespace,
};

// The name with its length and three version numbers.
fn header_len(config: &Config) -> usize { 1 + config.name.len() + 6 }

fn config() -> Config {
    let mut config = build_parseltongue_config();
    config.whitespace.tab.join = false;
    config.post_process.punct_continuation = false;
    config.post_process.brackets = BracketSet::ALL;
    config
}

fn lex(config: &Config, source: &str, out: &mut [u8], buf: &mut TokenBuf) -> usize {
    Lexer::new(config.clone())
        .unwrap()
        .lex(source.as_bytes(), out, buf, NonZeroU32::MIN, |d| panic!("{d:?}"))
        .unwrap() as usize
}

// Every successful fixture must also round-trip through the public decoder.
fn check<'a>(config: &Config, source: &str, out: &'a mut [u8], buf: &mut TokenBuf) -> &'a [u8] {
    let mut wire = [0; 4096];
    let n = lex(config, source, &mut wire, buf);
    let post = PostProcessor::new(config.clone()).unwrap();
    let len = post.process(&wire[..n], &mut *out, buf).unwrap() as usize;
    let header_len = header_len(config);
    assert_eq!(&out[..header_len], &wire[..header_len]);
    let decoder = Decoder::new(post.into_config()).unwrap();
    let size = decoder
        .decode_format(StreamFormat::Plex, &out[..len], &mut wire[..], buf)
        .unwrap() as usize;
    assert_eq!(&wire[..size], source.as_bytes());
    &out[header_len..len]
}

fn failure<const MAX: u16>(config: &Config, source: &str, buf: &mut TokenBuf) -> PostDiagnostic {
    let mut wire = [0; 4096];
    let n = lex(config, source, &mut wire, buf);
    let post = PostProcessor::<MAX>::with_max_depth(config.clone()).unwrap();
    match post.process(&wire[..n], NullIo, buf) {
        Err(PostFailure::Diagnostic(d)) => d,
        other => panic!("unexpected result for {source:?}: {other:?}"),
    }
}

#[test]
fn unit_layout_and_little_endian_bracket_wire_records() {
    use PlexToken::*;
    let kind = BracketKind::WhiteBrace;
    for (token, expected) in [
        (LogicalNewline, &[0x61][..]),
        (Indent, &[0x62]),
        (Dedent, &[0x63]),
        (
            OpenBracket {
                kind,
                depth: 0x1234,
            },
            &[0x70, 19, 0x34, 0x12],
        ),
        (CloseBracket { kind, depth: 65534 }, &[0x71, 19, 0xfe, 0xff]),
    ] {
        assert_eq!(token.tag_byte(), expected[0]);
        let cursor = token
            .strict_encode(StrictWriter::buffer::<4>())
            .unwrap()
            .unbox()
            .release();
        let n = cursor.position() as usize;
        assert_eq!(&cursor.into_inner()[..n], expected);
        let mut reader = StrictReader::in_memory::<4>(expected);
        assert_eq!(PlexToken::strict_decode(&mut reader), Ok(token));
        assert!(reader.into_cursor().is_eof());
    }
    let mut reader = StrictReader::in_memory::<1>([0x64]);
    assert_eq!(
        PlexToken::strict_decode(&mut reader),
        Err(DecodeError::UnionTagNotKnown("PlexToken", 0x64))
    );
}

#[test]
fn layout_precedes_preserved_runs_and_is_suspended_until_the_matching_closer() {
    let config = config();
    let mut out = [0; 256];
    with_token_buf(|buf| {
        let expected = b"\x10\x05outer\x61\x62\x41\x01\x42\x04\x10\x05inner\
                         \x61\x62\x41\x01\x42\x08\x10\x04call\x70\0\0\0\
                         \x41\x01\x42\x0c\x70\x01\x01\0\x10\x01x\x71\x01\x01\0\
                         \x41\x01\x42\x08\x71\0\0\0\
                         \x61\x63\x63\x41\x01\x10\x04next\x61";
        for source in [
            "outer\n    inner\n        call(\n            [x]\n        )\nnext",
            "outer\n    inner\n        call(\n            [x]\n        )\nnext\n",
        ] {
            let body = check(&config, source, &mut out, buf);
            assert_eq!(&body[..expected.len()], expected);
            assert_eq!(
                &body[expected.len()..],
                if source.ends_with('\n') {
                    &[0x41, 1][..]
                } else {
                    &[]
                }
            );
        }

        assert_eq!(
            check(&config, " \tx\n", &mut out, buf),
            b"\x62\x42\x01\x43\x01\x10\x01x\x61\x63\x41\x01"
        );
        assert_eq!(check(&config, " \tx", &mut out, buf), b"\x62\x42\x01\x43\x01\x10\x01x\x61\x63");
    });
}

#[test]
fn longest_match_preserves_nested_single_delimiters_and_never_merges_across_trivia() {
    let mut config = config();
    config.post_process.indent = false;
    let mut out = [0; 256];
    with_token_buf(|buf| {
        assert_eq!(
            check(&config, "[[|x|]]", &mut out, buf),
            b"\x70\x01\0\0\x70\x05\x01\0\x10\x01x\x71\x05\x01\0\x71\x01\0\0"
        );
        assert_eq!(
            check(&config, "[[x]]", &mut out, buf),
            b"\x70\x01\0\0\x70\x01\x01\0\x10\x01x\x71\x01\x01\0\x71\x01\0\0"
        );
        assert_eq!(
            check(&config, "[ | ]", &mut out, buf),
            b"\x70\x01\0\0\x42\x01\x20|\x42\x01\x71\x01\0\0"
        );
        assert_eq!(
            check(&config, "[{-x-}| ]", &mut out, buf),
            b"\x70\x01\0\0\x32\x01\0\0x\x20|\x42\x01\x71\x01\0\0"
        );
        for source in ["(([x]))", "[[a], [b]]", "Vec<Vec<T>>", "λ_2 += 1", "['[|'] -- )"] {
            check(&config, source, &mut out, buf);
        }
        // All presets, including every two-scalar bar pair and each Unicode
        // pair.
        for kind in BracketKind::ALL {
            let mut text = [0; 12];
            let mut n = 0;
            for part in [kind.open_str(), "x", kind.close_str()] {
                text[n..n + part.len()].copy_from_slice(part.as_bytes());
                n += part.len();
            }
            let source = core::str::from_utf8(&text[..n]).unwrap();
            let id = kind.as_u8();
            assert_eq!(check(&config, source, &mut out, buf), [
                0x70, id, 0, 0, 0x10, 1, b'x', 0x71, id, 0, 0
            ]);
        }
    });
}

#[test]
fn comment_and_blank_lines_preserve_order_without_changing_levels() {
    let config = config();
    let mut out = [0; 256];
    with_token_buf(|buf| {
        assert!(check(&config, "", &mut out, buf).is_empty());
        assert_eq!(
            check(&config, "  \n\n\t-- ]\n", &mut out, buf),
            b"\x42\x02\x41\x02\x43\x01\x31\x02\0\0 ]\x41\x01"
        );
        assert_eq!(
            check(&config, "a\n  -- )\n    b\n", &mut out, buf),
            b"\x10\x01a\x41\x01\x42\x02\x31\x02\0\0 )\
              \x61\x62\x41\x01\x42\x04\x10\x01b\x61\x63\x41\x01"
        );
        // A block comment can precede code on the same line. Count only
        // the leading four spaces, and retain the space following the comment.
        assert_eq!(
            check(&config, "a\n    {-]-} b\n    c", &mut out, buf),
            b"\x10\x01a\x41\x01\x42\x04\x32\x01\0\0]\
              \x61\x62\x42\x01\x10\x01b\x61\x41\x01\x42\x04\x10\x01c\x61\x63"
        );
        assert_eq!(
            check(&config, "a\n \n  'x'\n\n", &mut out, buf),
            b"\x10\x01a\x41\x01\x42\x01\x61\x62\x41\x01\x42\x02\x50\x01x\x61\x63\x41\x02"
        );
    });
}

#[test]
fn continuation_looks_through_trivia_on_either_side_and_still_ends_at_eof() {
    let mut config = config();
    config.post_process.punct_continuation = true;
    let sentinels = SentinelTable::compile(&config).unwrap();
    with_token_buf(|buf| {
        let mut out = [0; 512];
        for source in [
            "a +\n        b",
            "a\n        + b",
            "f(\n    x)\n    + y",
            "f\n        (x)",
            "a +  -- text\n -- comment\n\n  b",
            "a\n  -- comment\n    {-x-} + b",
            "x()\n    y",
            "a\n  [|x|]\n",
        ] {
            let body_len = check(&config, source, &mut out, buf).len();
            let wire = &out[..header_len(&config) + body_len];
            let mut reader = StreamReader::new(wire, &config, StreamFormat::Plex).unwrap();
            let mut count = 0;
            while let Some((tag, input)) = reader.next_tag().unwrap() {
                if !PlexToken::is_tag(tag) {
                    crate::decoder::read_token(tag, input, &config, &sentinels, buf).unwrap();
                    continue;
                }
                match read_plex(tag, input).unwrap() {
                    PlexToken::LogicalNewline => count += 1,
                    PlexToken::Indent | PlexToken::Dedent => {
                        panic!("unexpected layout for {source:?}")
                    }
                    _ => {}
                }
            }
            assert_eq!(count, 1, "{source:?}");
        }
        assert_eq!(
            check(&config, "  x +\n", &mut out, buf),
            b"\x62\x42\x02\x10\x01x\x42\x01\x20+\x61\x63\x41\x01"
        );
    });
}

fn position(offset: u64, line: u64, column: u64) -> SourcePosition {
    SourcePosition {
        offset,
        line,
        column,
    }
}

#[test]
fn bracket_diagnostics_point_at_both_normalized_spans() {
    let mut config = config();
    config.whitespace.tab.join = true;
    with_token_buf(|buf| {
        let mismatch = failure::<8>(&config, "([)]", buf);
        assert_eq!(mismatch, PostDiagnostic {
            error: PostError::MismatchedCloser {
                expected: BracketKind::Bracket,
                found: BracketKind::Paren
            },
            span: SourceSpan {
                start: position(2, 1, 3),
                end: position(3, 1, 4)
            },
            opener: Some(SourceSpan {
                start: position(1, 1, 2),
                end: position(2, 1, 3)
            }),
        });
        let mismatch = failure::<8>(&config, "λ\n\r\t[|\"α\"{-x\ny-}⟧", buf);
        // Normalized text is λ LF four spaces [| "α" {-x LF y-} ⟧.
        assert_eq!(
            mismatch.opener,
            Some(SourceSpan {
                start: position(7, 2, 5),
                end: position(9, 2, 7),
            })
        );
        assert_eq!(mismatch.span, SourceSpan {
            start: position(20, 3, 4),
            end: position(23, 3, 5),
        });
        let stray = failure::<8>(&config, "|]", buf);
        assert_eq!(stray.error, PostError::StrayCloser {
            found: BracketKind::BracketBar
        });
        assert_eq!(stray.span.end, position(2, 1, 3));
        assert!(stray.opener.is_none());
        let missing = failure::<8>(&config, "(⟨\n  x", buf);
        assert_eq!(missing.error, PostError::UnclosedBracket {
            kind: BracketKind::MathAngle
        });
        assert_eq!(missing.span, SourceSpan {
            start: position(1, 1, 2),
            end: position(4, 1, 3)
        });
    });
}

#[test]
fn indentation_checks_both_columns_and_rejects_new_dedent_targets() {
    let config = config();
    with_token_buf(|buf| {
        let d = failure::<8>(&config, "a\n    b\n        c\n  d", buf);
        assert_eq!(d.error, PostError::InvalidDedent);
        assert_eq!(d.span.start, position(18, 4, 1));
        assert_eq!(d.span.end, position(20, 4, 3));
        for source in ["a\n\tb\n    c", "a\n   b\n\tc", "a\n\tb\n\t\tc\n    d", "  a\n \tb"] {
            assert_eq!(failure::<8>(&config, source, buf).error, PostError::AmbiguousIndentation);
        }
        // A tab after one space advances to column four. Two such prefixes
        // have the same primary and alternate widths regardless of nesting.
        check(&config, "a\n \tb\n \t c\n \td\ne", &mut [0; 256], buf);
    });
}

const NEWLINE: Token = Token::Whitespace(Whitespace::Newline(NonZeroU8::MIN));

fn spaces(n: u8) -> Token { Token::Whitespace(Whitespace::Spaces(NonZeroU8::new(n).unwrap())) }

fn located(token: Token) -> Result<Located, DecodeStreamError> {
    Ok(Located {
        token,
        len: usize::from(token == Token::Ident),
        span: SourceSpan {
            start: position(0, 1, 1),
            end: position(1, 1, 2),
        },
    })
}

#[test]
fn pull_does_not_poll_during_a_drain_or_after_error_or_eof() {
    fn fused(_: &impl FusedIterator) {}
    use Token::{Ident, Punct};

    let config = config();
    let count = Cell::new(0);
    let stream = [Ident, NEWLINE, spaces(4), Ident, NEWLINE, spaces(2), Ident, Punct(']')];
    let mut iter = stream.into_iter();
    let input = core::iter::from_fn(|| {
        count.set(count.get() + 1);
        iter.next().map(located)
    });

    with_stack(4, |stack| {
        let mut machine = PushdownMachine::new(input, &config, stack);
        fused(&machine);
        assert_eq!(machine.next(), Some(Ok(Output::Copy(Ident, 1))));
        assert_eq!(count.get(), 1);
        for record in [
            Output::Insert(PlexToken::LogicalNewline),
            Output::Insert(PlexToken::Indent),
            Output::Copy(NEWLINE, 0),
            Output::Copy(spaces(4), 0),
            Output::Copy(Ident, 1),
        ] {
            assert_eq!(machine.next(), Some(Ok(record)));
            assert_eq!(count.get(), 4);
        }
        // No layout or whitespace from the invalid line may escape.
        assert!(matches!(
            machine.next(),
            Some(Err(PostFailure::Diagnostic(PostDiagnostic {
                error: PostError::InvalidDedent,
                ..
            })))
        ));
        assert_eq!(machine.next(), None);
        assert_eq!(machine.next(), None);
        assert_eq!(count.get(), 7);
        Ok(())
    })
    .unwrap();

    for (tokens, expected) in [
        (&[Punct(']')][..], 1),
        (&[Punct('('), Punct('['), Punct(')'), Punct(']')], 3),
        (&[Punct('(')], 2),
        (&[Punct('|')], 2),
    ] {
        count.set(0);
        let mut iter = tokens.iter().copied();
        let input = core::iter::from_fn(|| {
            count.set(count.get() + 1);
            iter.next().map(located)
        });
        with_stack(4, |stack| {
            let mut machine = PushdownMachine::new(input, &config, stack);
            let errors = machine.by_ref().filter(Result::is_err).count();
            assert_eq!(errors, usize::from(tokens != [Punct('|')]));
            assert_eq!(machine.next(), None);
            assert_eq!(machine.next(), None);
            assert_eq!(count.get(), expected);
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn configured_and_compile_time_depth_limits_are_independent_of_layout() {
    let mut config = config();
    let mut wire = [0; 256];
    with_token_buf(|buf| {
        let n = lex(&config, "a\n  b\n    ((x))", &mut wire, buf);
        let post = PostProcessor::<2>::with_max_depth(config.clone()).unwrap();
        assert!(post.process(&wire[..n], NullIo, buf).is_ok());
        assert_eq!(failure::<2>(&config, "(((", buf).error, PostError::BracketDepthExceeded {
            max: 2
        });
        assert_eq!(failure::<0>(&config, "(", buf).error, PostError::BracketDepthExceeded {
            max: 0
        });
        config.post_process.max_bracket_depth = DepthLimit::try_from_u32(3).unwrap();
        assert_eq!(
            failure::<DEFAULT_BRACKET_DEPTH>(&config, "((((", buf).error,
            PostError::BracketDepthExceeded { max: 3 }
        );
    });
}

#[test]
fn all_u16_depths_are_usable_and_the_next_opener_fails_without_overflow() {
    let mut config = config();
    config.post_process.brackets = BracketSet::STANDARD;
    config.post_process.indent = false;
    with_stack(u16::MAX, |stack| {
        let max = usize::from(u16::MAX);
        let stream = repeat_n(Token::Punct('('), max).chain(repeat_n(Token::Punct(')'), max));
        let mut machine = PushdownMachine::new(stream.map(located), &config, stack);
        let kind = BracketKind::Paren;
        for depth in 0..u16::MAX {
            assert_eq!(
                machine.next(),
                Some(Ok(Output::Insert(PlexToken::OpenBracket { kind, depth })))
            );
        }
        for depth in (0..u16::MAX).rev() {
            assert_eq!(
                machine.next(),
                Some(Ok(Output::Insert(PlexToken::CloseBracket { kind, depth })))
            );
        }
        assert_eq!(machine.next(), None);

        let input = repeat_n(Token::Punct('('), max + 1).map(located);
        let mut machine = PushdownMachine::new(input, &config, stack);
        assert!(matches!(
            machine.nth(max),
            Some(Err(PostFailure::Diagnostic(PostDiagnostic {
                error: PostError::BracketDepthExceeded { max: u16::MAX },
                ..
            })))
        ));
        assert_eq!(machine.next(), None);
        Ok(())
    })
    .unwrap();
}

#[test]
fn leading_runs_and_indentation_stacks_have_separate_bounds() {
    use Token::Ident;
    const TAB: Token = Token::Whitespace(Whitespace::Tabs(NonZeroU8::MIN));
    let config = config();
    with_stack(0, |stack| {
        for count in [MAX_LEADING_WS_RUNS, MAX_LEADING_WS_RUNS + 1] {
            let stream = [spaces(1), TAB]
                .into_iter()
                .cycle()
                .take(count)
                .chain([Ident])
                .map(located);
            let result = PushdownMachine::new(stream, &config, stack).find_map(Result::err);
            if count == MAX_LEADING_WS_RUNS {
                assert!(result.is_none());
            } else {
                assert!(matches!(
                    result,
                    Some(PostFailure::Diagnostic(PostDiagnostic {
                        error: PostError::LeadingWhitespaceExceeded,
                        ..
                    }))
                ));
            }
        }
        // First 255 levels each fit in a single space run. A tab advances
        // 255 to column 256, then one more space overflows the level stack.
        let first = (1..=255).flat_map(|n| [NEWLINE, spaces(n), Ident]);
        let last = [NEWLINE, spaces(255), TAB, Ident, NEWLINE, spaces(255), TAB, spaces(1), Ident];
        let mut indents = 0;
        let mut machine = PushdownMachine::new(first.chain(last).map(located), &config, stack);
        for item in machine.by_ref() {
            match item {
                Ok(Output::Insert(PlexToken::Indent)) => indents += 1,
                Ok(_) => {}
                Err(PostFailure::Diagnostic(d)) => {
                    assert_eq!(d.error, PostError::IndentDepthExceeded);
                    assert_eq!(indents, MAX_INDENT_DEPTH);
                    return Ok(());
                }
                Err(err) => panic!("{err}"),
            }
        }
        panic!("expected a depth error");
    })
    .unwrap();
}

#[test]
fn process_validates_the_input_and_propagates_output_errors() {
    let config = config();
    let post = PostProcessor::new(config.clone()).unwrap();
    with_token_buf(|buf| {
        let mut input = [0; 128];
        let n = lex(&config, "abc", &mut input, buf);
        assert!(matches!(
            post.process(&input[..n], &mut [0u8; 5][..], buf),
            Err(PostFailure::Io(_))
        ));
        assert!(matches!(post.process(&input[..n - 1], NullIo, buf), Err(PostFailure::Decode(_))));
        input[n - 1] = b'+';
        assert!(matches!(
            post.process(&input[..n], NullIo, buf),
            Err(PostFailure::Decode(DecodeStreamError::InvalidTokenPayload { .. }))
        ));
        input[n - 5] = 0x61;
        assert!(matches!(
            post.process(&input[..n], NullIo, buf),
            Err(PostFailure::Decode(DecodeStreamError::UnexpectedPlexToken { .. }))
        ));
        input[1] = b'X';
        let mut output = [0xaa; 128];
        assert!(matches!(
            post.process(&input[..n], &mut output[..], buf),
            Err(PostFailure::Decode(DecodeStreamError::HeaderNameMismatch { .. }))
        ));
        assert_eq!(output, [0xaa; 128]);
    });
}

#[test]
fn inactive_rules_preserve_the_entire_stream_even_for_unmatched_brackets() {
    let mut config = config();
    config.post_process = Default::default();
    config.whitespace.tab.spaces = 0;
    config.strings = Default::default();
    let post = PostProcessor::new(config.clone()).unwrap();
    with_token_buf(|buf| {
        let mut input = [0; 128];
        let mut output = [0; 128];
        let n = lex(&config, "λ\t+=[|x)\n   -- )\n\n", &mut input, buf);
        assert_eq!(post.process(&input[..n], &mut output[..], buf), Ok(n as u64));
        assert_eq!(&output[..n], &input[..n]);
    });
}

#[test]
fn both_streams_restore_the_same_text_across_normalization_and_layout_options() {
    let mut config = config();
    with_token_buf(|buf| {
        for join in [false, true] {
            config.whitespace.tab.join = join;
            for lf in [false, true] {
                config.whitespace.lf = lf;
                config.whitespace.crlf = true;
                for indent in [false, true] {
                    config.post_process.indent = indent;
                    for continuation in [false, true] {
                        config.post_process.punct_continuation = continuation;
                        let post = PostProcessor::new(config.clone()).unwrap();
                        let decoder = Decoder::new(config.clone()).unwrap();
                        for source in [
                            "outer\n\tinner\r\n\t-- ]\r\nnext",
                            "α +\r\n  [|⟨\n β\n⟩|]\n",
                            "name(\"x\n\ty\", '⟦')\r\n{-文-} done",
                            "a\r\n\tb\r\n\t\tc\n\r\td\r\ne\n",
                        ] {
                            let mut raw = [0; 256];
                            let mut processed = [0; 256];
                            let mut expected = [0; 256];
                            let mut actual = [0; 256];
                            let n = lex(&config, source, &mut raw, buf);
                            let p =
                                post.process(&raw[..n], &mut processed[..], buf).unwrap() as usize;
                            let raw_size =
                                decoder.decode(&raw[..n], &mut expected[..], buf).unwrap();
                            let plex_size = decoder
                                .decode_format(
                                    StreamFormat::Plex,
                                    &processed[..p],
                                    &mut actual[..],
                                    buf,
                                )
                                .unwrap();
                            assert_eq!(raw_size, plex_size);
                            assert_eq!(expected, actual);
                        }
                    }
                }
            }
        }
    });
}
