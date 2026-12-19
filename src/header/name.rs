//! Bounded names and their strict wire encoding.

use core::borrow::Borrow;
use core::ops::Deref;
use core::str::FromStr;

use amplify::ascii::{AsciiPrintable, AsciiStr};
use amplify::confined::{self, Confined, HeaplessString, U8MAX, heapless};
use amplify::io::IoError;
use strict_encoding::{DecodeError, ReadRaw, StrictDecode, StrictEncode, WriteRaw};

use super::AsciiGraphic;
use crate::error::AsciiNameError;

/// Confined ASCII alphanumeric + punctuation string (`0x21..=0x7E`, `1..=MAX`
/// bytes, where `1 <= MAX <= 255`).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Display)]
#[display(inner)]
pub struct AsciiName<const MAX: usize = { U8MAX }>(HeaplessString<MAX, 1, MAX, u8>);

/// Language name confined to `1..=255` (`1..=U8MAX`) ASCII alphanumeric and
/// punctuation characters (`0x21..=0x7E`).
pub type LangName = AsciiName<{ U8MAX }>;

impl<const MAX: usize> AsciiName<MAX> {
    const ASSERT_BOUNDS: () = {
        assert!(
            MAX >= 1 && MAX <= U8MAX,
            "AsciiName MAX bound must lie within 1..=U8MAX (1..=255)"
        );
    };

    /// Constructs an [`AsciiName`] from a pre-validated [`AsciiStr<'_,
    /// AsciiGraphic>`], enforcing only the `1..=MAX` length bound without heap
    /// allocation.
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

    /// Validates and constructs an [`AsciiName`] from a UTF-8 `&str` without
    /// heap allocation.
    #[inline]
    pub fn try_from_str(s: &str) -> Result<Self, AsciiNameError> {
        let () = Self::ASSERT_BOUNDS;
        if s.is_empty() {
            return Err(confined::Error::Undersize { len: 0, min_len: 1 }.into());
        }
        let ascii = AsciiStr::<AsciiGraphic>::try_from_str(s)?;
        Self::from_ascii_str(ascii)
    }

    /// Validates and constructs an [`AsciiName`] from raw ASCII bytes `&[u8]`
    /// without heap allocation.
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
    pub fn as_str(&self) -> &str { self.0.as_str() }

    /// Returns the name as a raw ASCII byte slice `&[u8]`.
    #[inline]
    pub fn as_bytes(&self) -> &[u8] { self.0.as_bytes() }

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
    pub fn len(&self) -> usize { self.0.len() }

    /// Always returns `false`, as [`AsciiName`] is confined to at least 1
    /// character.
    #[inline]
    pub const fn is_empty(&self) -> bool { false }

    /// Borrows the underlying confined [`HeaplessString`].
    #[inline]
    pub const fn as_confined(&self) -> &HeaplessString<MAX, 1, MAX, u8> { &self.0 }

    /// Consumes this [`AsciiName`] and returns the underlying confined
    /// [`HeaplessString`].
    #[inline]
    pub fn into_inner(self) -> HeaplessString<MAX, 1, MAX, u8> { self.0 }
}

impl<const MAX: usize> Deref for AsciiName<MAX> {
    type Target = str;

    #[inline]
    fn deref(&self) -> &Self::Target { self.0.as_str() }
}

impl<const MAX: usize> AsRef<str> for AsciiName<MAX> {
    #[inline]
    fn as_ref(&self) -> &str { self.0.as_str() }
}

impl<const MAX: usize> AsRef<[u8]> for AsciiName<MAX> {
    #[inline]
    fn as_ref(&self) -> &[u8] { self.0.as_bytes() }
}

impl<const MAX: usize> Borrow<str> for AsciiName<MAX> {
    #[inline]
    fn borrow(&self) -> &str { self.0.as_str() }
}

impl<const MAX: usize> FromStr for AsciiName<MAX> {
    type Err = AsciiNameError;

    #[inline]
    fn from_str(s: &str) -> Result<Self, Self::Err> { Self::try_from_str(s) }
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
    fn try_from(value: &[u8]) -> Result<Self, Self::Error> { Self::try_from_bytes(value) }
}

amplify::stringly::impl_try_from_stringly_standard!(LangName);
amplify::stringly::impl_into_stringly_standard!(LangName);
amplify::stringly::impl_try_from_stringly_standard!(
    AsciiName<{ crate::config::MAX_RULE_NAME_LEN }>
);
amplify::stringly::impl_into_stringly_standard!(AsciiName<{ crate::config::MAX_RULE_NAME_LEN }>);

impl<const MAX: usize> PartialEq<str> for AsciiName<MAX> {
    #[inline]
    fn eq(&self, other: &str) -> bool { self.0.as_str() == other }
}

impl<const MAX: usize> PartialEq<&str> for AsciiName<MAX> {
    #[inline]
    fn eq(&self, other: &&str) -> bool { self.0.as_str() == *other }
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
