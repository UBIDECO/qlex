//! Hand-written records exercise decoding independently of the post-processor.

use amplify::io::traits::Read;
use amplify::io::{IoResult, NullIo};
use strict_encoding::DecodeError;

use super::{InterruptingSliceWriter, StepReader, write_header};
use crate::test_support::{build_parseltongue_config, with_token_buf};
use crate::{
    BracketKind, BracketSet, DecodeStreamError as Error, Decoder, DepthLimit, MAX_INDENT_DEPTH,
    StreamFormat,
};

fn decoder() -> Decoder {
    let mut config = build_parseltongue_config();
    config.post_process.brackets = BracketSet::ALL;
    config.post_process.indent = true;
    config.post_process.max_bracket_depth = DepthLimit::MAX;
    Decoder::new(config).unwrap()
}

fn frame<'a>(decoder: &Decoder, wire: &'a mut [u8], body: &[u8]) -> &'a [u8] {
    let n = write_header(decoder.config(), wire);
    wire[n..n + body.len()].copy_from_slice(body);
    &wire[..n + body.len()]
}

#[test]
fn both_formats_share_the_same_header_and_only_plex_allows_layout_and_brackets() {
    let decoder = decoder();
    with_token_buf(|buf| {
        let mut wire = [0; 64];
        let input = frame(&decoder, &mut wire, &[0x20, b'+']);
        assert_eq!(input, b"\x0cParselTongue\x01\0\0\0\0\0\x20+");
        for format in [StreamFormat::Qlex, StreamFormat::Plex] {
            let mut out = [0];
            assert_eq!(decoder.decode_format(format, input, &mut out[..], buf), Ok(1));
            assert_eq!(&out, b"+");
        }
        for tag in [0x61, 0x62, 0x63, 0x70, 0x71] {
            let input = frame(&decoder, &mut wire, &[tag]);
            assert_eq!(decoder.decode(input, NullIo, buf), Err(Error::UnexpectedPlexToken { tag }));
        }
    });
}

#[test]
fn language_headers_that_look_like_file_magic_are_decoded_verbatim() {
    // A name starting with LEX and a length of 80 or 81 encodes as PLEX or
    // QLEX.
    let mut name = [b'x'; 81];
    name[..3].copy_from_slice(b"LEX");
    with_token_buf(|buf| {
        for prefix in [b"PLEX", b"QLEX"] {
            let mut config = build_parseltongue_config();
            config.name = crate::LangName::try_from_bytes(&name[..usize::from(prefix[0])]).unwrap();
            let decoder = Decoder::new(config).unwrap();
            let mut wire = [0; 128];
            let input = frame(&decoder, &mut wire, &[0x61]);
            assert_eq!(&input[..4], prefix);
            assert_eq!(decoder.decode_format(StreamFormat::Plex, input, NullIo, buf), Ok(0));
            assert_eq!(
                decoder.decode(input, NullIo, buf),
                Err(Error::UnexpectedPlexToken { tag: 0x61 })
            );
        }
    });
}

#[test]
fn plex_expands_brackets_and_preserves_payloads_and_whitespace_across_short_io() {
    let decoder = decoder();
    let body = [
        0x10, 1, b'a', 0x20, b'+', 0x20, b'=', // a+=
        0x61, 0x62, 0x41, 1, 0x42, 2, // newline + indent
        0x70, 5, 0, 0, 0x70, 12, 1, 0, // [|⟦
        0x51, 1, 0, b'(', // "("
        0x71, 12, 1, 0, 0x71, 5, 0, 0, // ⟧|]
        0x61, 0x62, 0x41, 1, 0x42, 4, // newline + indent
        0x10, 1, b'b', 0x31, 1, 0, 0, b')', // b--)
        0x61, 0x63, 0x63, 0x41, 2, // closing dedents + two newlines
    ];
    let expected = "a+=\n  [|⟦\"(\"⟧|]\n    b--)\n\n".as_bytes();
    let mut wire = [0; 128];
    let input = frame(&decoder, &mut wire, &body);
    with_token_buf(|buf| {
        let mut out = [0; 64];
        let mut writer = InterruptingSliceWriter::new(&mut out, 1);
        let len = decoder
            .decode_format(StreamFormat::Plex, StepReader::new(input, 1, true), &mut writer, buf)
            .unwrap();
        assert!(writer.flushed);
        assert_eq!(&out[..len as usize], expected);

        #[cfg(feature = "std")]
        {
            out.fill(0);
            assert_eq!(
                decoder.decode_format_std(StreamFormat::Plex, input, &mut out[..], buf),
                Ok(len)
            );
            assert_eq!(&out[..len as usize], expected);
        }
    });
}

#[test]
fn plex_rejects_malformed_brackets_and_truncated_records() {
    let mut config = decoder().into_config();
    config.post_process.max_bracket_depth = DepthLimit::MIN;
    config.post_process.brackets = BracketSet::STANDARD;
    let decoder = Decoder::new(config).unwrap();
    with_token_buf(|buf| {
        let mut wire = [0; 64];
        let mut decode = |body: &[u8]| {
            decoder.decode_format(StreamFormat::Plex, frame(&decoder, &mut wire, body), NullIo, buf)
        };
        for (body, depth) in [
            (&[0x70, 0, 0, 0][..], 0),            // open at EOF
            (&[0x71, 0, 0, 0], 0),                // stray closer
            (&[0x70, 0, 1, 0], 1),                // wrong initial depth
            (&[0x70, 0, 0, 0, 0x70, 0, 1, 0], 1), // configured depth exceeded
            (&[0x70, 0, 0, 0, 0x71, 1, 0, 0], 0), // wrong kind
            (&[0x70, 0, 0, 0, 0x71, 0, 1, 0], 1), // wrong depth
            (&[0x71, 0, 255, 255], u16::MAX),     // must not wrap
        ] {
            assert_eq!(decode(body), Err(Error::UnbalancedBracket { depth }));
        }
        assert_eq!(
            decode(&[0x70, 3, 0, 0]),
            Err(Error::UnconfiguredBracket {
                kind: BracketKind::Angle
            })
        );
        assert!(matches!(
            decode(&[0x70, 28, 0, 0]),
            Err(Error::Decode(DecodeError::EnumTagNotKnown(_, 28)))
        ));
        for tag in [0x70, 0x71] {
            for len in 1..4 {
                assert!(matches!(
                    decode(&[tag, 0, 0][..len]),
                    Err(Error::Decode(DecodeError::Io(_)))
                ));
            }
        }
    });
}

#[test]
fn plex_rejects_unbalanced_or_duplicate_layout_and_duplicate_lexical_tokens() {
    let decoder = decoder();
    with_token_buf(|buf| {
        let mut wire = [0; 1024];
        let mut decode = |body: &[u8]| {
            decoder.decode_format(StreamFormat::Plex, frame(&decoder, &mut wire, body), NullIo, buf)
        };
        assert_eq!(decode(&[0x62]), Err(Error::UnbalancedIndent));
        assert_eq!(decode(&[0x63]), Err(Error::UnbalancedIndent));
        for (body, tag) in [
            (&[0x61, 0x61][..], 0x61),
            (&[0x62, 0x62], 0x62),
            (&[0x42, 1, 0x42, 2], 0x42),
            (&[0x10, 1, b'a', 0x10, 1, b'b'], 0x10),
            (&[0x31, 0, 0, 0, 0x31, 0, 0, 0], 0x31),
            (&[0x51, 0, 0, 0x51, 0, 0], 0x51),
        ] {
            assert_eq!(decode(body), Err(Error::ConsecutiveSameToken { tag }));
        }
        assert!(matches!(
            decode(&[0x70, 0, 0, 0, 0x61]),
            Err(Error::InvalidTokenPayload { tag: 0x61, .. })
        ));
        const LEVELS: usize = MAX_INDENT_DEPTH + 1;
        let mut body = [0x63; 3 * LEVELS];
        for pair in body[..2 * LEVELS].as_chunks_mut::<2>().0 {
            *pair = [0x61, 0x62];
        }
        assert_eq!(decode(&body[2..body.len() - 1]), Ok(0));
        assert_eq!(decode(&body), Err(Error::UnbalancedIndent));
    });
}

#[test]
fn plex_rejects_layout_when_indentation_is_disabled() {
    let mut config = decoder().into_config();
    config.post_process.indent = false;
    let decoder = Decoder::new(config).unwrap();
    with_token_buf(|buf| {
        let mut wire = [0; 64];
        for tag in [0x61, 0x62, 0x63] {
            let input = frame(&decoder, &mut wire, &[tag]);
            assert!(matches!(
                decoder.decode_format(StreamFormat::Plex, input, NullIo, buf),
                Err(Error::InvalidTokenPayload { tag: found, .. }) if found == tag
            ));
        }
    });
}

#[test]
fn plex_accepts_the_full_u16_nesting_limit() {
    // Synthesize the half-megabyte body one bracket at a time on a fixed stack.
    struct Nested<'a> {
        header: &'a [u8],
        pos: usize,
    }

    impl Read for Nested<'_> {
        fn read(&mut self, dst: &mut [u8]) -> IoResult<usize> {
            if !self.header.is_empty() {
                return self.header.read(dst);
            }
            const MAX: usize = u16::MAX as usize;
            let i = self.pos / 4;
            if i == MAX * 2 {
                return Ok(0);
            }
            let (tag, depth) = if i < MAX {
                (0x70, i)
            } else {
                (0x71, MAX * 2 - i - 1)
            };
            let [lo, hi] = (depth as u16).to_le_bytes();
            let n = (&[tag, lo % 4, lo, hi][self.pos % 4..]).read(dst)?;
            self.pos += n;
            Ok(n)
        }
    }

    let decoder = decoder();
    with_token_buf(|buf| {
        let mut wire = [0; 64];
        let input = Nested {
            header: frame(&decoder, &mut wire, &[]),
            pos: 0,
        };
        assert_eq!(
            decoder.decode_format(StreamFormat::Plex, input, NullIo, buf),
            Ok(2 * u64::from(u16::MAX))
        );
    });
}
