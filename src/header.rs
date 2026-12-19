//! Confined graphic-ASCII language names, semantic versions, and `.qlex` stream headers.

use core::borrow::Borrow;
#[cfg(feature = "serde")]
use core::fmt::{self, Formatter};
use core::ops::Deref;
use core::str::FromStr;

use amplify::ascii::{AsciiChar, AsciiCharset, AsciiPrintable, AsciiStr, InvalidAsciiChar};
use amplify::confined::{self, Confined, HeaplessString, heapless, U8MAX};
use amplify::io::IoError;
use strict_encoding::{
    DecodeError, MaxLen, ReadRaw, StrictDecode, StrictDeserialize, StrictEncode, StrictSerialize,
    WriteRaw,
};

use crate::error::AsciiNameError;

/// Canonical charset identifier reported in [`InvalidAsciiChar::Disallowed`] for [`AsciiGraphic`]
/// and [`AsciiName`].
pub const CHARSET_ASCII_GRAPHIC: &str = "AsciiGraphic";

/// Graphic 7-bit ASCII character set (`0x21..=0x7E`: ASCII alphanumeric + punctuation, excluding
/// space `0x20` and control bytes `0x00..=0x1F`, `0x7F`).
///
/// Defaults to [`AsciiGraphic::A`] (`0x41`).
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default, Display)]
#[display(AsciiGraphic::fmt_char)]
#[repr(u8)]
#[allow(non_camel_case_types)]
pub enum AsciiGraphic {
    /// Exclamation mark (`'!'`, `0x21`).
    Exclamation = 33,
    /// Double quote (`'"'`, `0x22`).
    Quotes = 34,
    /// Number sign / hash (`'#'`, `0x23`).
    Hash = 35,
    /// Dollar sign (`'$'`, `0x24`).
    Dollar = 36,
    /// Percent sign (`'%'`, `0x25`).
    Percent = 37,
    /// Ampersand (`'&'`, `0x26`).
    Ampersand = 38,
    /// Apostrophe / single quote (`'\''`, `0x27`).
    Apostrophe = 39,
    /// Opening parenthesis (`'('`, `0x28`).
    ParenOpen = 40,
    /// Closing parenthesis (`')'`, `0x29`).
    ParenClose = 41,
    /// Asterisk (`'*'`, `0x2A`).
    Asterisk = 42,
    /// Plus sign (`'+'`, `0x2B`).
    Plus = 43,
    /// Comma (`','`, `0x2C`).
    Comma = 44,
    /// Hyphen-minus / dash (`'-'`, `0x2D`).
    Dash = 45,
    /// Period / dot (`'.'`, `0x2E`).
    Dot = 46,
    /// Solidus / forward slash (`'/'`, `0x2F`).
    Slash = 47,
    /// Digit `'0'` (`0x30`).
    Zero = 48,
    /// Digit `'1'` (`0x31`).
    One = 49,
    /// Digit `'2'` (`0x32`).
    Two = 50,
    /// Digit `'3'` (`0x33`).
    Three = 51,
    /// Digit `'4'` (`0x34`).
    Four = 52,
    /// Digit `'5'` (`0x35`).
    Five = 53,
    /// Digit `'6'` (`0x36`).
    Six = 54,
    /// Digit `'7'` (`0x37`).
    Seven = 55,
    /// Digit `'8'` (`0x38`).
    Eight = 56,
    /// Digit `'9'` (`0x39`).
    Nine = 57,
    /// Colon (`':'`, `0x3A`).
    Colon = 58,
    /// Semicolon (`';'`, `0x3B`).
    Semicolon = 59,
    /// Less-than sign (`'<'`, `0x3C`).
    Less = 60,
    /// Equals sign (`'='`, `0x3D`).
    Equal = 61,
    /// Greater-than sign (`'>'`, `0x3E`).
    Greater = 62,
    /// Question mark (`'?'`, `0x3F`).
    Question = 63,
    /// Commercial at (`'@'`, `0x40`).
    At = 64,
    /// Uppercase `'A'` (`0x41`).
    #[default]
    A = 65,
    /// Uppercase `'B'` (`0x42`).
    B = 66,
    /// Uppercase `'C'` (`0x43`).
    C = 67,
    /// Uppercase `'D'` (`0x44`).
    D = 68,
    /// Uppercase `'E'` (`0x45`).
    E = 69,
    /// Uppercase `'F'` (`0x46`).
    F = 70,
    /// Uppercase `'G'` (`0x47`).
    G = 71,
    /// Uppercase `'H'` (`0x48`).
    H = 72,
    /// Uppercase `'I'` (`0x49`).
    I = 73,
    /// Uppercase `'J'` (`0x4A`).
    J = 74,
    /// Uppercase `'K'` (`0x4B`).
    K = 75,
    /// Uppercase `'L'` (`0x4C`).
    L = 76,
    /// Uppercase `'M'` (`0x4D`).
    M = 77,
    /// Uppercase `'N'` (`0x4E`).
    N = 78,
    /// Uppercase `'O'` (`0x4F`).
    O = 79,
    /// Uppercase `'P'` (`0x50`).
    P = 80,
    /// Uppercase `'Q'` (`0x51`).
    Q = 81,
    /// Uppercase `'R'` (`0x52`).
    R = 82,
    /// Uppercase `'S'` (`0x53`).
    S = 83,
    /// Uppercase `'T'` (`0x54`).
    T = 84,
    /// Uppercase `'U'` (`0x55`).
    U = 85,
    /// Uppercase `'V'` (`0x56`).
    V = 86,
    /// Uppercase `'W'` (`0x57`).
    W = 87,
    /// Uppercase `'X'` (`0x58`).
    X = 88,
    /// Uppercase `'Y'` (`0x59`).
    Y = 89,
    /// Uppercase `'Z'` (`0x5A`).
    Z = 90,
    /// Opening square bracket (`'['`, `0x5B`).
    BracketOpen = 91,
    /// Reverse solidus / backslash (`'\\'`, `0x5C`).
    Backslash = 92,
    /// Closing square bracket (`']'`, `0x5D`).
    BracketClose = 93,
    /// Circumflex accent / caret (`'^'`, `0x5E`).
    Caret = 94,
    /// Low line / underscore (`'_'`, `0x5F`).
    Underscore = 95,
    /// Grave accent / backtick (`` '`' ``, `0x60`).
    Grave = 96,
    /// Lowercase `'a'` (`0x61`).
    a = 97,
    /// Lowercase `'b'` (`0x62`).
    b = 98,
    /// Lowercase `'c'` (`0x63`).
    c = 99,
    /// Lowercase `'d'` (`0x64`).
    d = 100,
    /// Lowercase `'e'` (`0x65`).
    e = 101,
    /// Lowercase `'f'` (`0x66`).
    f = 102,
    /// Lowercase `'g'` (`0x67`).
    g = 103,
    /// Lowercase `'h'` (`0x68`).
    h = 104,
    /// Lowercase `'i'` (`0x69`).
    i = 105,
    /// Lowercase `'j'` (`0x6A`).
    j = 106,
    /// Lowercase `'k'` (`0x6B`).
    k = 107,
    /// Lowercase `'l'` (`0x6C`).
    l = 108,
    /// Lowercase `'m'` (`0x6D`).
    m = 109,
    /// Lowercase `'n'` (`0x6E`).
    n = 110,
    /// Lowercase `'o'` (`0x6F`).
    o = 111,
    /// Lowercase `'p'` (`0x70`).
    p = 112,
    /// Lowercase `'q'` (`0x71`).
    q = 113,
    /// Lowercase `'r'` (`0x72`).
    r = 114,
    /// Lowercase `'s'` (`0x73`).
    s = 115,
    /// Lowercase `'t'` (`0x74`).
    t = 116,
    /// Lowercase `'u'` (`0x75`).
    u = 117,
    /// Lowercase `'v'` (`0x76`).
    v = 118,
    /// Lowercase `'w'` (`0x77`).
    w = 119,
    /// Lowercase `'x'` (`0x78`).
    x = 120,
    /// Lowercase `'y'` (`0x79`).
    y = 121,
    /// Lowercase `'z'` (`0x7A`).
    z = 122,
    /// Opening curly brace (`'{'`, `0x7B`).
    BraceOpen = 123,
    /// Vertical bar / pipe (`'|'`, `0x7C`).
    Pipe = 124,
    /// Closing curly brace (`'}'`, `0x7D`).
    BraceClose = 125,
    /// Tilde (`'~'`, `0x7E`).
    Tilde = 126,
}

impl AsciiGraphic {
    /// Canonical name of this character set (`"AsciiGraphic"`).
    pub const CHARSET_NAME: &'static str = CHARSET_ASCII_GRAPHIC;

    /// Membership lookup table indexed by 7-bit ASCII byte (`0x00..=0x7F`).
    pub const ALLOWED: [bool; 128] = {
        let mut table = [false; 128];
        let mut b = 0x21usize;
        while b <= 0x7E {
            table[b] = true;
            b += 1;
        }
        table
    };

    #[inline]
    const fn fmt_char(&self) -> char {
        (*self as u8) as char
    }

    /// Returns `true` if `byte` belongs to `0x21..=0x7E`.
    #[inline]
    pub const fn contains(byte: u8) -> bool {
        byte < 128 && Self::ALLOWED[byte as usize]
    }

    /// Returns `true` if `ch` belongs to `0x21..=0x7E`.
    #[inline]
    pub const fn contains_char(ch: char) -> bool {
        ch.is_ascii() && Self::ALLOWED[ch as usize]
    }

    /// Returns the underlying 7-bit ASCII byte (`0x21..=0x7E`).
    #[inline]
    pub const fn as_byte(self) -> u8 {
        self as u8
    }

    /// Returns this character as a Rust `char`.
    #[inline]
    pub const fn as_char(self) -> char {
        (self as u8) as char
    }

    /// Widens `self` infallibly into an unrestricted [`AsciiChar`].
    #[inline]
    pub const fn to_ascii_char(self) -> AsciiChar {
        match AsciiChar::from_byte(self as u8) {
            Ok(ch) => ch,
            Err(_) => unreachable!(),
        }
    }

    /// Widens `self` infallibly into [`AsciiPrintable`].
    #[inline]
    pub const fn to_printable(self) -> AsciiPrintable {
        match AsciiPrintable::from_byte(self as u8) {
            Ok(ch) => ch,
            Err(_) => unreachable!(),
        }
    }

    /// Converts a raw byte into [`AsciiGraphic`] if it lies in `0x21..=0x7E`.
    pub const fn from_byte(byte: u8) -> Result<Self, InvalidAsciiChar> {
        Ok(match byte {
            33 => Self::Exclamation,
            34 => Self::Quotes,
            35 => Self::Hash,
            36 => Self::Dollar,
            37 => Self::Percent,
            38 => Self::Ampersand,
            39 => Self::Apostrophe,
            40 => Self::ParenOpen,
            41 => Self::ParenClose,
            42 => Self::Asterisk,
            43 => Self::Plus,
            44 => Self::Comma,
            45 => Self::Dash,
            46 => Self::Dot,
            47 => Self::Slash,
            48 => Self::Zero,
            49 => Self::One,
            50 => Self::Two,
            51 => Self::Three,
            52 => Self::Four,
            53 => Self::Five,
            54 => Self::Six,
            55 => Self::Seven,
            56 => Self::Eight,
            57 => Self::Nine,
            58 => Self::Colon,
            59 => Self::Semicolon,
            60 => Self::Less,
            61 => Self::Equal,
            62 => Self::Greater,
            63 => Self::Question,
            64 => Self::At,
            65 => Self::A,
            66 => Self::B,
            67 => Self::C,
            68 => Self::D,
            69 => Self::E,
            70 => Self::F,
            71 => Self::G,
            72 => Self::H,
            73 => Self::I,
            74 => Self::J,
            75 => Self::K,
            76 => Self::L,
            77 => Self::M,
            78 => Self::N,
            79 => Self::O,
            80 => Self::P,
            81 => Self::Q,
            82 => Self::R,
            83 => Self::S,
            84 => Self::T,
            85 => Self::U,
            86 => Self::V,
            87 => Self::W,
            88 => Self::X,
            89 => Self::Y,
            90 => Self::Z,
            91 => Self::BracketOpen,
            92 => Self::Backslash,
            93 => Self::BracketClose,
            94 => Self::Caret,
            95 => Self::Underscore,
            96 => Self::Grave,
            97 => Self::a,
            98 => Self::b,
            99 => Self::c,
            100 => Self::d,
            101 => Self::e,
            102 => Self::f,
            103 => Self::g,
            104 => Self::h,
            105 => Self::i,
            106 => Self::j,
            107 => Self::k,
            108 => Self::l,
            109 => Self::m,
            110 => Self::n,
            111 => Self::o,
            112 => Self::p,
            113 => Self::q,
            114 => Self::r,
            115 => Self::s,
            116 => Self::t,
            117 => Self::u,
            118 => Self::v,
            119 => Self::w,
            120 => Self::x,
            121 => Self::y,
            122 => Self::z,
            123 => Self::BraceOpen,
            124 => Self::Pipe,
            125 => Self::BraceClose,
            126 => Self::Tilde,
            b @ (0..=32 | 127) => {
                let ch = match AsciiChar::from_byte(b) {
                    Ok(ch) => ch,
                    Err(_) => unreachable!(),
                };
                return Err(InvalidAsciiChar::Disallowed {
                    ch,
                    charset: Self::CHARSET_NAME,
                });
            }
            b @ 128..=255 => return Err(InvalidAsciiChar::NonAsciiByte(b)),
        })
    }

    /// Converts a Rust `char` into [`AsciiGraphic`] if it lies in `0x21..=0x7E`.
    #[inline]
    pub const fn from_char(ch: char) -> Result<Self, InvalidAsciiChar> {
        if ch.is_ascii() {
            Self::from_byte(ch as u8)
        } else {
            Err(InvalidAsciiChar::NonAsciiChar(ch))
        }
    }

    /// Converts an [`AsciiChar`] into [`AsciiGraphic`] if it lies in `0x21..=0x7E`.
    #[inline]
    pub const fn from_ascii_char(ch: AsciiChar) -> Result<Self, InvalidAsciiChar> {
        Self::from_byte(ch.as_byte())
    }
}

impl From<AsciiGraphic> for u8 {
    #[inline]
    fn from(ch: AsciiGraphic) -> Self {
        ch as u8
    }
}

impl From<AsciiGraphic> for char {
    #[inline]
    fn from(ch: AsciiGraphic) -> Self {
        (ch as u8) as char
    }
}

impl From<AsciiGraphic> for AsciiChar {
    #[inline]
    fn from(ch: AsciiGraphic) -> Self {
        ch.to_ascii_char()
    }
}

impl From<AsciiGraphic> for AsciiPrintable {
    #[inline]
    fn from(ch: AsciiGraphic) -> Self {
        ch.to_printable()
    }
}

impl TryFrom<u8> for AsciiGraphic {
    type Error = InvalidAsciiChar;

    #[inline]
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_byte(value)
    }
}

impl TryFrom<char> for AsciiGraphic {
    type Error = InvalidAsciiChar;

    #[inline]
    fn try_from(value: char) -> Result<Self, Self::Error> {
        Self::from_char(value)
    }
}

impl TryFrom<AsciiChar> for AsciiGraphic {
    type Error = InvalidAsciiChar;

    #[inline]
    fn try_from(value: AsciiChar) -> Result<Self, Self::Error> {
        Self::from_ascii_char(value)
    }
}

impl AsciiCharset for AsciiGraphic {
    const CHARSET_NAME: &'static str = Self::CHARSET_NAME;
    const ALLOWED: [bool; 128] = Self::ALLOWED;
}

/// Returns `true` if `b` is an ASCII alphanumeric or ASCII punctuation byte (`0x21..=0x7E`),
/// excluding ASCII whitespace (`0x20`), control bytes (`0x00..=0x1F`, `0x7F`), and non-ASCII
/// bytes (`0x80..=0xFF`).
#[inline]
pub const fn is_ascii_graphic_byte(b: u8) -> bool {
    AsciiGraphic::contains(b)
}

/// Confined ASCII alphanumeric + punctuation string (`0x21..=0x7E`, `1..=MAX` bytes, where
/// `1 <= MAX <= 255`).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Display)]
#[display(inner)]
pub struct AsciiName<const MAX: usize = { U8MAX }>(HeaplessString<MAX, 1, MAX, u8>);

/// Language name confined to `1..=255` (`1..=U8MAX`) ASCII alphanumeric and punctuation characters
/// (`0x21..=0x7E`).
pub type LangName = AsciiName<{ U8MAX }>;

impl<const MAX: usize> AsciiName<MAX> {
    const ASSERT_BOUNDS: () = {
        assert!(
            MAX >= 1 && MAX <= U8MAX,
            "AsciiName MAX bound must lie within 1..=U8MAX (1..=255)"
        );
    };

    /// Constructs an [`AsciiName`] from a pre-validated [`AsciiStr<'_, AsciiGraphic>`], enforcing
    /// only the `1..=MAX` length bound without heap allocation.
    pub fn from_ascii_str(s: AsciiStr<'_, AsciiGraphic>) -> Result<Self, AsciiNameError> {
        let () = Self::ASSERT_BOUNDS;
        if s.is_empty() {
            return Err(confined::Error::Undersize { len: 0, min_len: 1 }.into());
        }
        if s.len() > MAX {
            return Err(confined::Error::Oversize {
                len: s.len(),
                max_len: MAX,
            }
            .into());
        }
        let mut raw = heapless::Vec::<u8, MAX, u8>::new();
        raw.extend_from_slice(s.as_bytes())
            .map_err(|_| confined::Error::CapacityExceeded { len: MAX })?;
        let hs = heapless::String::<MAX, u8>::from_utf8(raw).unwrap_or_else(|_| unreachable!());
        let confined = Confined::try_from(hs)?;
        Ok(Self(confined))
    }

    /// Validates and constructs an [`AsciiName`] from a UTF-8 `&str` without heap allocation.
    #[inline]
    pub fn try_from_str(s: &str) -> Result<Self, AsciiNameError> {
        let () = Self::ASSERT_BOUNDS;
        if s.is_empty() {
            return Err(confined::Error::Undersize { len: 0, min_len: 1 }.into());
        }
        let ascii = AsciiStr::<AsciiGraphic>::try_from_str(s)?;
        Self::from_ascii_str(ascii)
    }

    /// Validates and constructs an [`AsciiName`] from raw ASCII bytes `&[u8]` without heap
    /// allocation.
    #[inline]
    pub fn try_from_bytes(bytes: &[u8]) -> Result<Self, AsciiNameError> {
        let () = Self::ASSERT_BOUNDS;
        if bytes.is_empty() {
            return Err(confined::Error::Undersize { len: 0, min_len: 1 }.into());
        }
        let ascii = AsciiStr::<AsciiGraphic>::try_from_bytes(bytes)?;
        Self::from_ascii_str(ascii)
    }

    /// Returns the name as a `&str`.
    #[inline]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Returns the name as a raw ASCII byte slice `&[u8]`.
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }

    /// Borrows the name as a validated [`AsciiStr<'_, AsciiGraphic>`].
    #[inline]
    pub fn as_ascii_str(&self) -> AsciiStr<'_, AsciiGraphic> {
        AsciiStr::try_from_str(self.0.as_str()).unwrap_or_else(|_| unreachable!())
    }

    /// Borrows the name as a validated [`AsciiStr<'_, AsciiPrintable>`].
    #[inline]
    pub fn as_printable_str(&self) -> AsciiStr<'_, AsciiPrintable> {
        AsciiStr::try_from_str(self.0.as_str()).unwrap_or_else(|_| unreachable!())
    }

    /// Returns the length of this name in bytes / ASCII characters (`1..=MAX`).
    #[inline]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Always returns `false`, as [`AsciiName`] is confined to at least 1 character.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        false
    }

    /// Borrows the underlying confined [`HeaplessString`].
    #[inline]
    pub const fn as_confined(&self) -> &HeaplessString<MAX, 1, MAX, u8> {
        &self.0
    }

    /// Consumes this [`AsciiName`] and returns the underlying confined [`HeaplessString`].
    #[inline]
    pub fn into_inner(self) -> HeaplessString<MAX, 1, MAX, u8> {
        self.0
    }
}

impl<const MAX: usize> Deref for AsciiName<MAX> {
    type Target = str;

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.0.as_str()
    }
}

impl<const MAX: usize> AsRef<str> for AsciiName<MAX> {
    #[inline]
    fn as_ref(&self) -> &str {
        self.0.as_str()
    }
}

impl<const MAX: usize> AsRef<[u8]> for AsciiName<MAX> {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl<const MAX: usize> Borrow<str> for AsciiName<MAX> {
    #[inline]
    fn borrow(&self) -> &str {
        self.0.as_str()
    }
}

impl<const MAX: usize> FromStr for AsciiName<MAX> {
    type Err = AsciiNameError;

    #[inline]
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::try_from_str(s)
    }
}

impl<const MAX: usize> TryFrom<AsciiStr<'_, AsciiGraphic>> for AsciiName<MAX> {
    type Error = AsciiNameError;

    #[inline]
    fn try_from(value: AsciiStr<'_, AsciiGraphic>) -> Result<Self, Self::Error> {
        Self::from_ascii_str(value)
    }
}

impl<const MAX: usize> TryFrom<&[u8]> for AsciiName<MAX> {
    type Error = AsciiNameError;

    #[inline]
    fn try_from(value: &[u8]) -> Result<Self, Self::Error> {
        Self::try_from_bytes(value)
    }
}

amplify::stringly::impl_try_from_stringly_standard!(LangName);
amplify::stringly::impl_into_stringly_standard!(LangName);
amplify::stringly::impl_try_from_stringly_standard!(AsciiName<{ crate::config::MAX_RULE_NAME_LEN }>);
amplify::stringly::impl_into_stringly_standard!(AsciiName<{ crate::config::MAX_RULE_NAME_LEN }>);

impl<const MAX: usize> PartialEq<str> for AsciiName<MAX> {
    #[inline]
    fn eq(&self, other: &str) -> bool {
        self.0.as_str() == other
    }
}

impl<const MAX: usize> PartialEq<&str> for AsciiName<MAX> {
    #[inline]
    fn eq(&self, other: &&str) -> bool {
        self.0.as_str() == *other
    }
}

impl<const MAX: usize> StrictEncode for AsciiName<MAX> {
    #[inline]
    fn strict_encode<W: WriteRaw>(&self, writer: W) -> Result<W, IoError> {
        let () = Self::ASSERT_BOUNDS;
        self.0.strict_encode(writer)
    }
}

impl<const MAX: usize> StrictDecode for AsciiName<MAX> {
    fn strict_decode(reader: &mut impl ReadRaw) -> Result<Self, DecodeError> {
        let () = Self::ASSERT_BOUNDS;
        let len = reader.read_raw_len::<MAX>()?;
        if len < 1 {
            return Err(confined::Error::Undersize { len, min_len: 1 }.into());
        }
        let mut buf = [0u8; U8MAX];
        reader.read_raw_buf::<MAX>(&mut buf[..len])?;
        Self::try_from_bytes(&buf[..len]).map_err(DecodeError::from)
    }
}

impl<const MAX: usize> StrictSerialize for AsciiName<MAX> {
    type MaxLen = MaxLen<256>;
}
impl<const MAX: usize> StrictDeserialize for AsciiName<MAX> {}

#[cfg(feature = "serde")]
impl<const MAX: usize> serde::Serialize for AsciiName<MAX> {
    #[inline]
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[cfg(feature = "serde")]
impl<'de, const MAX: usize> serde::Deserialize<'de> for AsciiName<MAX> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AsciiNameVisitor<const M: usize>;

        impl<const M: usize> serde::de::Visitor<'_> for AsciiNameVisitor<M> {
            type Value = AsciiName<M>;

            fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
                write!(
                    formatter,
                    "a non-empty graphic ASCII string (0x21..=0x7E) of at most {M} characters"
                )
            }

            #[inline]
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                AsciiName::try_from_str(v).map_err(E::custom)
            }

            #[inline]
            fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Self::Value, E> {
                AsciiName::try_from_bytes(v).map_err(E::custom)
            }
        }

        deserializer.deserialize_str(AsciiNameVisitor::<MAX>)
    }
}

/// Semantic language specification version (`major.minor.patch`).
#[derive(
    Copy,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Debug,
    Display,
    Getters,
    StrictEncode,
    StrictDecode,
    StrictSerialize,
    StrictDeserialize
)]
#[display("{major}.{minor}.{patch}")]
#[getter(as_copy)]
#[strict_type(max_len = 6)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Version {
    /// Major version component.
    pub major: u16,
    /// Minor version component.
    pub minor: u16,
    /// Patch version component.
    pub patch: u16,
}

impl Version {
    /// Constructs a new [`Version`].
    #[inline]
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }
}

/// Binary header written at offset `0` of every `.qlex` stream.
#[derive(
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Debug,
    Display,
    Getters,
    StrictEncode,
    StrictDecode,
    StrictSerialize,
    StrictDeserialize
)]
#[display("{name} v{version}")]
#[strict_type(max_len = 262)]
pub struct QlexHeader {
    /// Strict-encoded graphic-ASCII language name (`1..=255` bytes).
    pub name: LangName,
    /// Strict-encoded semantic version (`3 * u16` LE = `6` bytes).
    #[getter(as_copy)]
    pub version: Version,
}

impl QlexHeader {
    /// Constructs a new [`QlexHeader`].
    #[inline]
    pub const fn new(name: LangName, version: Version) -> Self {
        Self { name, version }
    }
}

#[cfg(test)]
mod tests {
    use amplify::ascii::{AsciiChar, AsciiError, InvalidAsciiChar};
    use amplify::confined::{self, U8MAX};
    use strict_encoding::{
        DecodeError, DeserializeError, StrictDecode, StrictDeserialize, StrictEncode,
        StrictReader, StrictSerialize, StrictWriter,
    };

    use super::{
        is_ascii_graphic_byte, AsciiGraphic, AsciiName, LangName, QlexHeader, Version,
        CHARSET_ASCII_GRAPHIC,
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
        assert_eq!(
            AsciiGraphic::try_from('λ'),
            Err(InvalidAsciiChar::NonAsciiChar('λ'))
        );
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

        let name = LangName::try_from(PT_ASTR).unwrap();
        assert_eq!(name.as_ascii_str(), PT_ASTR);
        assert_eq!(fmt_to(&mut b, &name), "ParselTongue");
        assert_eq!(LangName::try_from("ParselTongue").unwrap(), name);

        let rule_name = AsciiName::<64>::try_from("tripple").unwrap();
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
            assert_eq!(LangName::try_from(owned).unwrap(), name);
            assert_eq!(
                LangName::try_from(Cow::<'_, str>::Borrowed("ParselTongue")).unwrap(),
                name
            );
            let boxed: Box<str> = Box::from(rule_name.clone());
            assert_eq!(&*boxed, "tripple");
            assert_eq!(AsciiName::<64>::try_from(boxed).unwrap(), rule_name);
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

        // AsciiName<64> boundary check (for StringRules keys in Step 2).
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
    fn lang_name_rejects_empty_spaces_controls_and_non_ascii() {
        // Empty string
        assert_eq!(
            LangName::try_from_str(""),
            Err(AsciiNameError::Confinement(confined::Error::Undersize {
                len: 0,
                min_len: 1,
            }))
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

    #[test]
    fn qlex_header_parseltongue_exact_wire_bytes_and_roundtrip() {
        let header = QlexHeader::new(
            "ParselTongue".parse().unwrap(),
            Version::new(1, 0, 0),
        );

        let expected: &[u8] = &[
            12, // u8 length of "ParselTongue"
            b'P', b'a', b'r', b's', b'e', b'l', b'T', b'o', b'n', b'g', b'u', b'e',
            0x01, 0x00, // major = 1 (u16 LE)
            0x00, 0x00, // minor = 0 (u16 LE)
            0x00, 0x00, // patch = 0 (u16 LE)
        ];

        let mut buf = [0u8; 32];
        let written = header.strict_serialize_to_slice(&mut buf).unwrap();
        assert_eq!(&buf[..written], expected);

        let decoded = QlexHeader::from_strict_serialized_slice(&buf[..written]).unwrap();
        assert_eq!(decoded, header);

        // Verify StrictEncode directly on StrictWriter::buffer (no_alloc path).
        let writer = header.strict_encode(StrictWriter::buffer::<32>()).unwrap();
        let cursor = writer.unbox().release();
        let pos = usize::try_from(cursor.position()).unwrap();
        assert_eq!(&cursor.into_inner()[..pos], expected);

        // Also test multi-byte LE version fields and stream trailing-bytes preservation.
        let header2 = QlexHeader::new("c++".parse().unwrap(), Version::new(0x0102, 0x0304, 0x0506));
        let mut stream_buf = [0u8; 16];
        let hdr_len = header2.strict_serialize_to_slice(&mut stream_buf).unwrap();
        assert_eq!(
            &stream_buf[..hdr_len],
            &[3, b'c', b'+', b'+', 0x02, 0x01, 0x04, 0x03, 0x06, 0x05]
        );
        // Append a trailing Token::Ident (0x10) and ensure QlexHeader::strict_decode leaves it.
        stream_buf[hdr_len] = 0x10;
        let mut reader = StrictReader::in_memory::<16>(&stream_buf[..=hdr_len]);
        let decoded2 = QlexHeader::strict_decode(&mut reader).unwrap();
        assert_eq!(decoded2, header2);
        assert_eq!(reader.into_cursor().remaining_slice(), &[0x10]);
    }

    #[test]
    fn qlex_header_strict_decode_rejects_invalid_names() {
        // Empty name (len = 0)
        let empty_hdr = [0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00];
        assert_eq!(
            QlexHeader::from_strict_serialized_slice(&empty_hdr),
            Err(DeserializeError::Decode(DecodeError::Confinement(
                confined::Error::Undersize { len: 0, min_len: 1 }
            )))
        );

        // Space in name: "my lang"
        let space_hdr = [
            7, b'm', b'y', b' ', b'l', b'a', b'n', b'g', 1, 0, 0, 0, 0, 0,
        ];
        assert_eq!(
            QlexHeader::from_strict_serialized_slice(&space_hdr),
            Err(DeserializeError::Decode(DecodeError::Ascii(AsciiError {
                pos: 2,
                cause: InvalidAsciiChar::Disallowed {
                    ch: AsciiChar::Space,
                    charset: CHARSET_ASCII_GRAPHIC,
                },
            })))
        );

        // Control char in name: '\n'
        let ctrl_hdr = [3, b'a', b'\n', b'b', 1, 0, 0, 0, 0, 0];
        assert!(matches!(
            QlexHeader::from_strict_serialized_slice(&ctrl_hdr),
            Err(DeserializeError::Decode(DecodeError::Ascii(_)))
        ));

        // Non-ASCII UTF-8 in name: "λang" ([0xCE, 0xBB, b'a', b'n', b'g'])
        let utf8_hdr = [5, 0xCE, 0xBB, b'a', b'n', b'g', 1, 0, 0, 0, 0, 0];
        assert_eq!(
            QlexHeader::from_strict_serialized_slice(&utf8_hdr),
            Err(DeserializeError::Decode(DecodeError::Ascii(AsciiError {
                pos: 0,
                cause: InvalidAsciiChar::NonAsciiByte(0xCE),
            })))
        );

        // Oversize AsciiName<64> on the wire (len = 65)
        let mut over64 = [b'a'; 66];
        over64[0] = 65;
        let mut reader = StrictReader::in_memory::<128>(&over64[..]);
        assert_eq!(
            AsciiName::<64>::strict_decode(&mut reader),
            Err(DecodeError::Confinement(confined::Error::Oversize {
                len: 65,
                max_len: 64,
            }))
        );
    }

    #[cfg(feature = "serde")]
    mod serde_tests {
        use serde::de::value::{BorrowedStrDeserializer, BytesDeserializer, Error as ValueError};
        use serde::{Deserialize, Serialize};

        use super::LangName;
        #[cfg(feature = "cli")]
        use super::Version;

        /// Minimal zero-allocation string capturing `Serializer` for testing `Serialize` in
        /// `no_std` / `no_alloc` builds.
        struct StrCapture<'a> {
            buf: &'a mut [u8],
            len: usize,
        }

        impl serde::Serializer for &mut StrCapture<'_> {
            type Ok = ();
            type Error = ValueError;
            type SerializeSeq = serde::ser::Impossible<(), ValueError>;
            type SerializeTuple = serde::ser::Impossible<(), ValueError>;
            type SerializeTupleStruct = serde::ser::Impossible<(), ValueError>;
            type SerializeTupleVariant = serde::ser::Impossible<(), ValueError>;
            type SerializeMap = serde::ser::Impossible<(), ValueError>;
            type SerializeStruct = serde::ser::Impossible<(), ValueError>;
            type SerializeStructVariant = serde::ser::Impossible<(), ValueError>;

            fn serialize_str(self, v: &str) -> Result<(), ValueError> {
                self.buf[..v.len()].copy_from_slice(v.as_bytes());
                self.len = v.len();
                Ok(())
            }

            fn serialize_bool(self, _: bool) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_i8(self, _: i8) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_i16(self, _: i16) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_i32(self, _: i32) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_i64(self, _: i64) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_u8(self, _: u8) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_u16(self, _: u16) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_u32(self, _: u32) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_u64(self, _: u64) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_f32(self, _: f32) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_f64(self, _: f64) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_char(self, _: char) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_bytes(self, _: &[u8]) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_none(self) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_unit(self) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_unit_struct(self, _: &'static str) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_unit_variant(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
            ) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_newtype_struct<T: ?Sized + Serialize>(
                self,
                _: &'static str,
                value: &T,
            ) -> Result<(), ValueError> {
                value.serialize(self)
            }
            fn serialize_newtype_variant<T: ?Sized + Serialize>(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
                _: &T,
            ) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_tuple_struct(
                self,
                _: &'static str,
                _: usize,
            ) -> Result<Self::SerializeTupleStruct, ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_tuple_variant(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
                _: usize,
            ) -> Result<Self::SerializeTupleVariant, ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_struct(
                self,
                _: &'static str,
                _: usize,
            ) -> Result<Self::SerializeStruct, ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            fn serialize_struct_variant(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
                _: usize,
            ) -> Result<Self::SerializeStructVariant, ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
            #[cfg(not(feature = "alloc"))]
            fn collect_str<T: ?Sized + core::fmt::Display>(self, _: &T) -> Result<(), ValueError> {
                Err(serde::ser::Error::custom("unsupported"))
            }
        }

        #[test]
        fn no_alloc_serde_lang_name_roundtrip_and_rejection() {
            for valid in ["ParselTongue", "c++", "parsel-tongue_1.0"] {
                let de = BorrowedStrDeserializer::<ValueError>::new(valid);
                let name = LangName::deserialize(de).unwrap();
                assert_eq!(name.as_str(), valid);

                let mut raw = [0u8; 64];
                let mut ser = StrCapture {
                    buf: &mut raw,
                    len: 0,
                };
                name.serialize(&mut ser).unwrap();
                assert_eq!(&ser.buf[..ser.len], valid.as_bytes());
            }

            let bytes_de = BytesDeserializer::<ValueError>::new(b"ParselTongue");
            assert_eq!(
                LangName::deserialize(bytes_de).unwrap().as_str(),
                "ParselTongue"
            );

            for invalid in ["", "my lang", "a\tb", "a\nb", "\x7F", "λang"] {
                let de = BorrowedStrDeserializer::<ValueError>::new(invalid);
                assert!(LangName::deserialize(de).is_err(), "expected {invalid:?} to fail");
            }
        }

        #[cfg(feature = "cli")]
        #[test]
        fn toml_header_fields_roundtrip_and_reject_invalid() {
            #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
            struct HeaderDoc {
                name: LangName,
                version: Version,
            }

            let doc: HeaderDoc = toml::from_str(
                r#"
                name = "ParselTongue"
                version = { major = 1, minor = 0, patch = 0 }
                "#,
            )
            .unwrap();
            assert_eq!(doc.name, "ParselTongue");
            assert_eq!(doc.version, Version::new(1, 0, 0));

            let encoded = toml::to_string(&doc).unwrap();
            let decoded: HeaderDoc = toml::from_str(&encoded).unwrap();
            assert_eq!(decoded, doc);

            // Escaped string in TOML triggers visit_str / visit_string (non-borrowed) path.
            let escaped: HeaderDoc = toml::from_str(
                r#"
                name = "c\u002B\u002B"
                version = { major = 2, minor = 3, patch = 4 }
                "#,
            )
            .unwrap();
            assert_eq!(escaped.name, "c++");
            assert_eq!(escaped.version, Version::new(2, 3, 4));

            for bad_toml in [
                r#"name = ""
                   version = { major = 1, minor = 0, patch = 0 }"#,
                r#"name = "my lang"
                   version = { major = 1, minor = 0, patch = 0 }"#,
                r#"name = "λang"
                   version = { major = 1, minor = 0, patch = 0 }"#,
                r#"name = "ok"
                   version = { major = 1, minor = 0, patch = 0, extra = 1 }"#,
            ] {
                assert!(toml::from_str::<HeaderDoc>(bad_toml).is_err());
            }
        }
    }
}
