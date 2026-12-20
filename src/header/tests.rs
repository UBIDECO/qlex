use amplify::ascii::{AsciiChar, AsciiError, InvalidAsciiChar};
use amplify::confined::{self, U8MAX};

use super::{
    AsciiGraphic, AsciiName, CHARSET_ASCII_GRAPHIC, LangName, QlexHeader, Version,
    is_ascii_graphic_byte,
};
use crate::error::AsciiNameError;

#[test]
fn ascii_graphic_predicate_matches_exact_0x21_to_0x7e_range() {
    assert_eq!(AsciiGraphic::CHARSET_NAME, CHARSET_ASCII_GRAPHIC);
    assert_eq!(AsciiGraphic::default(), AsciiGraphic::A);

    for b in 0u8..=255 {
        let expected = (0x21..=0x7E).contains(&b);
        assert_eq!(is_ascii_graphic_byte(b), expected);
        assert_eq!(AsciiGraphic::contains(b), expected);
        assert_eq!(AsciiGraphic::contains_char(b as char), expected);
        if expected {
            let graphic = AsciiGraphic::try_from(b).unwrap();
            assert_eq!(u8::from(graphic), b);
            assert_eq!(char::from(graphic), b as char);
            assert_eq!(AsciiChar::from(graphic).as_byte(), b);
            assert_eq!(amplify::ascii::AsciiPrintable::from(graphic).as_byte(), b);
            assert_eq!(AsciiGraphic::try_from(b as char), Ok(graphic));
        } else {
            assert!(AsciiGraphic::try_from(b).is_err());
        }
    }
    assert_eq!(AsciiGraphic::try_from('λ'), Err(InvalidAsciiChar::NonAsciiChar('λ')));
}

#[test]
fn astr_macro_getters_display_and_stringly_conversions() {
    use core::fmt::{self, Write};

    struct Buf([u8; 64], usize);
    impl Write for Buf {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.0[self.1..self.1 + s.len()].copy_from_slice(s.as_bytes());
            self.1 += s.len();
            Ok(())
        }
    }
    fn fmt_to(out: &mut Buf, val: impl fmt::Display) -> &str {
        out.1 = 0;
        write!(out, "{val}").unwrap();
        core::str::from_utf8(&out.0[..out.1]).unwrap()
    }

    let mut b = Buf([0u8; 64], 0);
    assert_eq!(fmt_to(&mut b, AsciiGraphic::Exclamation), "!");
    assert_eq!(fmt_to(&mut b, AsciiGraphic::Tilde), "~");

    // Compile-time validated `astr!("...", AsciiGraphic)`
    const PT_ASTR: amplify::ascii::AsciiStr<'static, AsciiGraphic> =
        astr!("ParselTongue", AsciiGraphic);
    let cpp_astr = astr!("c++_1.0!", AsciiGraphic);
    assert_eq!(PT_ASTR.first(), Some(AsciiGraphic::P));
    assert_eq!(cpp_astr.first(), Some(AsciiGraphic::c));

    let name: LangName = PT_ASTR.try_into().unwrap();
    assert_eq!(name.as_ascii_str(), PT_ASTR);
    assert_eq!(fmt_to(&mut b, &name), "ParselTongue");
    assert_eq!(LangName::try_from_str("ParselTongue").unwrap(), name);

    let rule_name: AsciiName<64> = "tripple".try_into().unwrap();
    assert_eq!(fmt_to(&mut b, &rule_name), "tripple");

    let ver = Version::new(1, 2, 3);
    assert_eq!(ver.major(), 1);
    assert_eq!(ver.minor(), 2);
    assert_eq!(ver.patch(), 3);
    assert_eq!(fmt_to(&mut b, ver), "1.2.3");

    let hdr = QlexHeader::new(name.clone(), ver);
    assert_eq!(hdr.name(), &name);
    assert_eq!(hdr.version(), ver);
    assert_eq!(fmt_to(&mut b, &hdr), "ParselTongue v1.2.3");

    #[cfg(feature = "alloc")]
    {
        use alloc::borrow::Cow;
        use alloc::boxed::Box;
        use alloc::string::String;

        let owned = String::from(name.clone());
        assert_eq!(owned, "ParselTongue");
        assert_eq!(TryInto::<LangName>::try_into(owned).unwrap(), name);
        assert_eq!(
            TryInto::<LangName>::try_into(Cow::<'_, str>::Borrowed("ParselTongue")).unwrap(),
            name
        );
        let boxed: Box<str> = Box::from(rule_name.clone());
        assert_eq!(&*boxed, "tripple");
        assert_eq!(TryInto::<AsciiName<64>>::try_into(boxed).unwrap(), rule_name);
    }
}

#[test]
fn lang_name_accepts_alphanumeric_and_punctuation() {
    for valid in [
        "ParselTongue",
        "c++",
        "parsel-tongue_1.0",
        "!",
        "~",
        r##"!"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\]^_`abcdefghijklmnopqrstuvwxyz{|}~"##,
    ] {
        let name = LangName::try_from_str(valid).unwrap();
        assert_eq!(name.as_str(), valid);
        assert_eq!(name, valid);
        assert_eq!(name.len(), valid.len());
        assert!(!name.is_empty());
        assert_eq!(name.as_ascii_str().as_str(), valid);
        assert_eq!(name.as_printable_str().as_str(), valid);
    }

    // Exact max boundary: 255 bytes succeeds; 256 bytes fails.
    let max_bytes = [b'x'; U8MAX];
    let max_name = LangName::try_from_bytes(&max_bytes).unwrap();
    assert_eq!(max_name.len(), U8MAX);

    let over_bytes = [b'x'; U8MAX + 1];
    assert_eq!(
        LangName::try_from_bytes(&over_bytes),
        Err(AsciiNameError::Confinement(confined::Error::Oversize {
            len: U8MAX + 1,
            max_len: U8MAX,
        }))
    );

    // AsciiName<64> boundary check for string rule keys.
    let ok_64 = AsciiName::<64>::try_from_bytes(&[b'k'; 64]).unwrap();
    assert_eq!(ok_64.len(), 64);
    assert_eq!(
        AsciiName::<64>::try_from_bytes(&[b'k'; 65]),
        Err(AsciiNameError::Confinement(confined::Error::Oversize {
            len: 65,
            max_len: 64,
        }))
    );
}

#[test]
fn maximum_name_uses_one_length_byte_before_the_version() {
    use strict_encoding::{StrictDecode, StrictEncode, StrictReader, StrictWriter};

    const SIZE: usize = 1 + U8MAX + 6;
    let name = LangName::try_from_bytes(&[b'~'; U8MAX]).unwrap();
    let header = QlexHeader::new(name, Version::new(1, 2, 3));
    let bytes = header
        .strict_encode(StrictWriter::buffer::<SIZE>())
        .unwrap()
        .unbox()
        .release()
        .into_inner();
    assert_eq!(bytes[0], u8::MAX);
    assert_eq!(&bytes[1..=U8MAX], header.name.as_bytes());
    assert_eq!(&bytes[1 + U8MAX..], &[1, 0, 2, 0, 3, 0]);
    let mut reader = StrictReader::in_memory::<SIZE>(&bytes);
    assert_eq!(QlexHeader::strict_decode(&mut reader).unwrap(), header);
}

#[test]
fn derived_header_checks_name_before_version_and_leaves_the_next_field_unread() {
    use strict_encoding::{DecodeError, StrictDecode, StrictReader};

    let mut empty = StrictReader::in_memory::<8>([0, 0xff]);
    assert_eq!(
        QlexHeader::strict_decode(&mut empty),
        Err(DecodeError::Confinement(confined::Error::Undersize { len: 0, min_len: 1 }))
    );
    assert_eq!(empty.into_cursor().position(), 1);

    let mut invalid = StrictReader::in_memory::<8>([2, b'A', b' ', 0xff]);
    assert_eq!(
        QlexHeader::strict_decode(&mut invalid),
        Err(DecodeError::Ascii(AsciiError {
            pos: 1,
            cause: InvalidAsciiChar::Disallowed {
                ch: AsciiChar::Space,
                charset: CHARSET_ASCII_GRAPHIC,
            },
        }))
    );
    assert_eq!(invalid.into_cursor().position(), 3);

    let wire = [1, b'!', 1, 0, 2, 0, 3, 0, 0xee];
    for end in 0..8 {
        let mut truncated = StrictReader::in_memory::<9>(&wire[..end]);
        assert!(matches!(QlexHeader::strict_decode(&mut truncated), Err(DecodeError::Io(_))));
    }
    let mut input = StrictReader::in_memory::<9>(wire);
    let header = QlexHeader::strict_decode(&mut input).unwrap();
    assert_eq!(header.name, "!");
    assert_eq!(header.version, Version::new(1, 2, 3));
    assert_eq!(u8::strict_decode(&mut input).unwrap(), 0xee);
}

#[test]
fn lang_name_rejects_empty_spaces_controls_and_non_ascii() {
    // Empty string
    assert_eq!(
        LangName::try_from_str(""),
        Err(AsciiNameError::Confinement(confined::Error::Undersize { len: 0, min_len: 1 }))
    );

    // Spaces anywhere
    for (input, pos) in [("my lang", 2usize), (" ", 0), (" a", 0), ("a ", 1)] {
        assert_eq!(
            LangName::try_from_str(input),
            Err(AsciiNameError::Ascii(AsciiError {
                pos,
                cause: InvalidAsciiChar::Disallowed {
                    ch: AsciiChar::Space,
                    charset: CHARSET_ASCII_GRAPHIC,
                },
            }))
        );
    }

    // Control bytes (0x00..=0x1F and 0x7F)
    for ctrl in (0x00u8..=0x1F).chain(core::iter::once(0x7F)) {
        let bytes = [b'a', ctrl, b'b'];
        let err = LangName::try_from_bytes(&bytes).unwrap_err();
        assert_eq!(
            err,
            AsciiNameError::Ascii(AsciiError {
                pos: 1,
                cause: InvalidAsciiChar::Disallowed {
                    ch: AsciiChar::from_byte(ctrl).unwrap(),
                    charset: CHARSET_ASCII_GRAPHIC,
                },
            })
        );
    }

    // Non-ASCII UTF-8 strings
    assert_eq!(
        LangName::try_from_str("λang"),
        Err(AsciiNameError::Ascii(AsciiError {
            pos: 0,
            cause: InvalidAsciiChar::NonAsciiChar('λ'),
        }))
    );
    assert_eq!(
        LangName::try_from_str("rs🦀"),
        Err(AsciiNameError::Ascii(AsciiError {
            pos: 2,
            cause: InvalidAsciiChar::NonAsciiChar('🦀'),
        }))
    );

    // Raw non-ASCII bytes (0x80..=0xFF)
    for high in [0x80u8, 0xCE, 0xFE, 0xFF] {
        assert_eq!(
            LangName::try_from_bytes(&[b'q', high]),
            Err(AsciiNameError::Ascii(AsciiError {
                pos: 1,
                cause: InvalidAsciiChar::NonAsciiByte(high),
            }))
        );
    }
}
