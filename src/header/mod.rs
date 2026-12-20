//! Language identity at the start of every stream, and the signature of a
//! file which holds one.
//!
//! [`StreamFormat`] tells lexical and post-processed streams apart.
//! [`LangName`] and [`Version`] identify the [`Config`](crate::Config) that
//! the decoder needs. String rule keys use the same [`AsciiName`] type
//! with a smaller byte limit.

#![allow(clippy::result_large_err)] // Header errors preserve inline names without alloc.

#[cfg(test)]
mod tests;

#[cfg(feature = "std")]
use std::fs::File;
#[cfg(feature = "std")]
use std::io::{Read, Write};

pub use amplify::ascii::AsciiGraphic;
use amplify::confined::{NonEmptyHeaplessAscii, U8MAX};

/// Charset reported for disallowed name characters.
pub const CHARSET_ASCII_GRAPHIC: &str = AsciiGraphic::CHARSET_NAME;

/// Returns whether a byte is graphic ASCII (`0x21..=0x7E`).
pub const fn is_ascii_graphic_byte(b: u8) -> bool { AsciiGraphic::contains(b) }

/// A nonempty graphic ASCII name stored inline with a one-byte length.
pub type AsciiName<const MAX: usize = U8MAX> =
    NonEmptyHeaplessAscii<MAX, AsciiGraphic, AsciiGraphic, u8>;

/// Language names hold up to 255 graphic ASCII bytes.
pub type LangName = AsciiName;

/// The kind of records in a stream. With `std`, a file holding a stream
/// starts with the four-byte signature of its format.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Display)]
#[display(lowercase)]
pub enum StreamFormat {
    /// Lexical records produced by [`Lexer`](crate::Lexer), in files signed
    /// `QLEX`.
    Qlex,
    /// Lexical, bracket and layout records produced by
    /// [`PostProcessor`](crate::PostProcessor), in files signed `PLEX`.
    Plex,
}

#[cfg(feature = "std")]
impl StreamFormat {
    /// The signature which starts a file of this format.
    #[inline]
    pub const fn magic(self) -> [u8; 4] {
        match self {
            Self::Qlex => *b"QLEX",
            Self::Plex => *b"PLEX",
        }
    }

    /// Identifies the format of a file by its signature.
    #[inline]
    pub const fn from_magic(magic: [u8; 4]) -> Option<Self> {
        match &magic {
            b"QLEX" => Some(Self::Qlex),
            b"PLEX" => Some(Self::Plex),
            _ => None,
        }
    }

    /// Writes the signature of this format at the start of a file.
    pub fn write_magic(self, mut file: &File) -> std::io::Result<()> {
        file.write_all(&self.magic())
    }

    /// Reads the signature at the start of a file. A file which is too short
    /// or starts with other bytes fails with
    /// [`InvalidMagic`](crate::DecodeStreamError::InvalidMagic).
    pub fn read_magic(mut file: &File) -> Result<Self, crate::DecodeStreamError> {
        let mut magic = [0; 4];
        match file.read_exact(&mut magic) {
            Ok(()) => Self::from_magic(magic).ok_or(crate::DecodeStreamError::InvalidMagic),
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                Err(crate::DecodeStreamError::InvalidMagic)
            }
            Err(err) => Err(err.into()),
        }
    }

    /// Reads the signature of a file which must have this format.
    pub fn expect_magic(self, file: &File) -> Result<(), crate::DecodeStreamError> {
        match Self::read_magic(file)? {
            found if found == self => Ok(()),
            found => Err(crate::DecodeStreamError::FormatMismatch {
                expected: self,
                found,
            }),
        }
    }
}

/// Semantic language specification version (`major.minor.patch`).
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Display, Getters)]
#[derive(StrictEncode, StrictDecode)]
#[display("{major}.{minor}.{patch}")]
#[getter(as_copy)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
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

/// The language header at the start of both kinds of token stream.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Display, Getters)]
#[derive(StrictEncode, StrictDecode)]
#[display("{name} v{version}")]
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
    pub const fn new(name: LangName, version: Version) -> Self { Self { name, version } }
}
