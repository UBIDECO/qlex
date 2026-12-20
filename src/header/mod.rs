//! Language identity and the strict-encoded header of a `.qlex` stream.
//!
//! [`LangName`] and [`Version`] identify the [`Config`](crate::Config) that
//! the decoder needs. String rule keys use the same [`AsciiName`] type
//! with a smaller byte limit.

#[cfg(test)]
mod tests;

pub use amplify::ascii::AsciiGraphic;
use amplify::confined::{NonEmptyHeaplessAscii, U8MAX};
use strict_encoding::{StrictDecode, StrictEncode};

/// Charset reported for disallowed name characters.
pub const CHARSET_ASCII_GRAPHIC: &str = AsciiGraphic::CHARSET_NAME;

/// Returns whether a byte is graphic ASCII (`0x21..=0x7E`).
pub const fn is_ascii_graphic_byte(b: u8) -> bool { AsciiGraphic::contains(b) }

/// A nonempty graphic ASCII name stored inline with a one-byte length.
pub type AsciiName<const MAX: usize = U8MAX> =
    NonEmptyHeaplessAscii<MAX, AsciiGraphic, AsciiGraphic, u8>;

/// Language names hold up to 255 graphic ASCII bytes.
pub type LangName = AsciiName;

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

/// Binary header written at offset `0` of every `.qlex` stream.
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
