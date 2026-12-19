//! Language identity and the strict-encoded header of a `.qlex` stream.
//!
//! [`LangName`] and [`Version`] identify the [`Config`](crate::Config) that
//! the decoder needs. String rule keys use the same [`AsciiName`] type
//! with a smaller byte limit.

mod charset;
mod name;
#[cfg(test)]
mod tests;

pub use charset::{AsciiGraphic, CHARSET_ASCII_GRAPHIC, is_ascii_graphic_byte};
pub use name::{AsciiName, LangName};
use strict_encoding::{StrictDecode, StrictEncode};

/// Semantic language specification version (`major.minor.patch`).
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Display, Getters)]
#[derive(StrictEncode, StrictDecode)]
#[display("{major}.{minor}.{patch}")]
#[getter(as_copy)]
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
