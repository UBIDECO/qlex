//! Graphic ASCII charset shared by language names and string rule keys.

use amplify::ascii::{AsciiChar, AsciiCharset, AsciiPrintable, InvalidAsciiChar};

/// Canonical charset identifier reported in [`InvalidAsciiChar::Disallowed`]
/// for [`AsciiGraphic`] and [`AsciiName`](super::AsciiName).
pub const CHARSET_ASCII_GRAPHIC: &str = "AsciiGraphic";

/// Graphic 7-bit ASCII character set (`0x21..=0x7E`: ASCII alphanumeric +
/// punctuation, excluding space `0x20` and control bytes `0x00..=0x1F`,
/// `0x7F`).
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
    const fn fmt_char(&self) -> char { (*self as u8) as char }

    /// Returns `true` if `byte` belongs to `0x21..=0x7E`.
    #[inline]
    pub const fn contains(byte: u8) -> bool { byte < 128 && Self::ALLOWED[byte as usize] }

    /// Returns `true` if `ch` belongs to `0x21..=0x7E`.
    #[inline]
    pub const fn contains_char(ch: char) -> bool { ch.is_ascii() && Self::ALLOWED[ch as usize] }

    /// Returns the underlying 7-bit ASCII byte (`0x21..=0x7E`).
    #[inline]
    pub const fn as_byte(self) -> u8 { self as u8 }

    /// Returns this character as a Rust `char`.
    #[inline]
    pub const fn as_char(self) -> char { (self as u8) as char }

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

    /// Converts a Rust `char` into [`AsciiGraphic`] if it lies in
    /// `0x21..=0x7E`.
    #[inline]
    pub const fn from_char(ch: char) -> Result<Self, InvalidAsciiChar> {
        if ch.is_ascii() {
            Self::from_byte(ch as u8)
        } else {
            Err(InvalidAsciiChar::NonAsciiChar(ch))
        }
    }

    /// Converts an [`AsciiChar`] into [`AsciiGraphic`] if it lies in
    /// `0x21..=0x7E`.
    #[inline]
    pub const fn from_ascii_char(ch: AsciiChar) -> Result<Self, InvalidAsciiChar> {
        Self::from_byte(ch.as_byte())
    }
}

impl From<AsciiGraphic> for u8 {
    #[inline]
    fn from(ch: AsciiGraphic) -> Self { ch as u8 }
}

impl From<AsciiGraphic> for char {
    #[inline]
    fn from(ch: AsciiGraphic) -> Self { (ch as u8) as char }
}

impl From<AsciiGraphic> for AsciiChar {
    #[inline]
    fn from(ch: AsciiGraphic) -> Self { ch.to_ascii_char() }
}

impl From<AsciiGraphic> for AsciiPrintable {
    #[inline]
    fn from(ch: AsciiGraphic) -> Self { ch.to_printable() }
}

impl TryFrom<u8> for AsciiGraphic {
    type Error = InvalidAsciiChar;

    #[inline]
    fn try_from(value: u8) -> Result<Self, Self::Error> { Self::from_byte(value) }
}

impl TryFrom<char> for AsciiGraphic {
    type Error = InvalidAsciiChar;

    #[inline]
    fn try_from(value: char) -> Result<Self, Self::Error> { Self::from_char(value) }
}

impl TryFrom<AsciiChar> for AsciiGraphic {
    type Error = InvalidAsciiChar;

    #[inline]
    fn try_from(value: AsciiChar) -> Result<Self, Self::Error> { Self::from_ascii_char(value) }
}

impl AsciiCharset for AsciiGraphic {
    const CHARSET_NAME: &'static str = Self::CHARSET_NAME;
    const ALLOWED: [bool; 128] = Self::ALLOWED;
}

/// Returns `true` if `b` is an ASCII alphanumeric or ASCII punctuation byte
/// (`0x21..=0x7E`), excluding ASCII whitespace (`0x20`), control bytes
/// (`0x00..=0x1F`, `0x7F`), and non-ASCII bytes (`0x80..=0xFF`).
#[inline]
pub const fn is_ascii_graphic_byte(b: u8) -> bool { AsciiGraphic::contains(b) }
