//! String payload sizes, their textual syntax and wire prefix widths.

use core::num::{NonZeroU8, NonZeroU16, NonZeroU32};
use core::str::FromStr;

use amplify::confined::{U8MAX, U16MAX};
use amplify::num::u24;

use crate::MAX_TOKEN_LEN;
use crate::error::LimitError;

/// Maximum string payload in bytes. Parsed limits range from 1 to
/// [`MAX_TOKEN_LEN`].
///
/// [`FromStr`] accepts decimal byte counts and bit widths from `"1bit"`
/// through `"20bit"`. For example, `"8bit"` means 255 bytes. With the `serde`
/// feature, human-readable input also accepts integers. Serialization always
/// writes the byte count as a `u32`.
///
/// ```
/// use qlex::config::Limit;
///
/// let limit = "16bit".parse::<Limit>().unwrap();
/// assert_eq!(limit.as_u32(), 65_535);
/// assert_eq!(limit.len_prefix_bytes(), 2);
/// assert_eq!("1048576".parse::<Limit>(), Ok(Limit::MAX));
/// assert!("1048577".parse::<Limit>().is_err());
/// ```
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Display, From)]
#[display(inner)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(transparent))]
pub struct Limit(
    #[from(NonZeroU8)]
    #[from(NonZeroU16)]
    NonZeroU32,
);

impl Limit {
    /// Minimum supported byte limit (`1` byte).
    pub const MIN: Self = Self(NonZeroU32::MIN);
    /// Maximum supported byte limit (`MAX_TOKEN_LEN = 1 << 20 = 1_048_576`
    /// bytes).
    pub const MAX: Self = Self(NonZeroU32::new(MAX_TOKEN_LEN as u32).unwrap());
    /// `"8bit"` shortcut constant (`2^8 - 1 = 255` bytes).
    pub const BITS_8: Self = Self(NonZeroU32::new(u8::MAX as u32).unwrap());
    /// `"16bit"` shortcut constant (`2^16 - 1 = 65_535` bytes).
    pub const BITS_16: Self = Self(NonZeroU32::new(u16::MAX as u32).unwrap());
    /// `"20bit"` shortcut constant (`2^20 - 1 = 1_048_575` bytes).
    pub const BITS_20: Self = Self(NonZeroU32::new((1 << 20) - 1).unwrap());
    /// Maximum `u24` value (16,777,215). This exceeds [`Self::MAX`], so
    /// [`Config::validate`](super::Config::validate) rejects it as a string limit.
    pub const BITS_24: Self = Self(NonZeroU32::new(u24::MAX.to_u32()).unwrap());

    /// Validates and constructs a [`Limit`] from an exact `u32` byte bound
    /// (`1..=MAX_TOKEN_LEN`).
    #[inline]
    pub const fn try_from_u32(val: u32) -> Result<Self, LimitError> {
        Self::try_from_u64(val as u64)
    }

    /// Validates and constructs a [`Limit`] from an exact `u64` byte bound
    /// (`1..=MAX_TOKEN_LEN`).
    #[inline]
    pub const fn try_from_u64(val: u64) -> Result<Self, LimitError> {
        if val > Self::MAX.as_u32() as u64 {
            return Err(LimitError::Oversize {
                value: val,
                max: Self::MAX.as_u32(),
            });
        }
        match NonZeroU32::new(val as u32) {
            Some(nz) => Ok(Self(nz)),
            None => Err(LimitError::Zero),
        }
    }

    /// Constructs a [`Limit`] from a bit-width shortcut `bits` in `1..=20`,
    /// mapping to `(1 << bits) - 1`.
    #[inline]
    pub const fn from_bits(bits: u8) -> Result<Self, LimitError> {
        if bits == 0 || bits > 20 {
            return Err(LimitError::InvalidBitWidth { bits: bits as u32 });
        }
        Self::try_from_u32((1u32 << bits) - 1)
    }

    /// Returns the byte bound as a `u24`.
    #[inline]
    pub const fn as_u24(self) -> u24 { u24::with(self.0.get()) }

    /// Returns the byte bound as a `u32`.
    #[inline]
    pub const fn as_u32(self) -> u32 { self.0.get() }

    /// Returns the byte bound as a `usize`.
    #[inline]
    pub const fn as_usize(self) -> usize { self.0.get() as usize }

    /// Returns the canonical `.qlex` wire length-prefix width in bytes (`1` for
    /// `<= U8MAX`, `2` for `<= U16MAX`, `3` for `<= MAX_TOKEN_LEN`) used when
    /// framing `Token::String` payloads bounded by this [`Limit`].
    #[inline]
    pub const fn len_prefix_bytes(self) -> usize {
        let v = self.as_usize();
        if v <= U8MAX {
            1
        } else if v <= U16MAX {
            2
        } else {
            3
        }
    }

    /// Parses a [`Limit`] at compile time or runtime from an ASCII base-10
    /// integer (`"1"`..=`"1048576"`) or a bit-width shortcut
    /// (`"1bit"`..=`"20bit"`).
    pub const fn parse_str(s: &str) -> Result<Self, LimitError> {
        let bytes = s.as_bytes();
        let n = bytes.len();
        if n >= 3 && bytes[n - 3] == b'b' && bytes[n - 2] == b'i' && bytes[n - 1] == b't' {
            let prefix = bytes.split_at(n - 3).0;
            match parse_ascii_u64(prefix) {
                Ok(bits) => {
                    if bits == 0 || bits > 20 {
                        let capped = if bits > u32::MAX as u64 {
                            u32::MAX
                        } else {
                            bits as u32
                        };
                        return Err(LimitError::InvalidBitWidth { bits: capped });
                    }
                    Self::from_bits(bits as u8)
                }
                Err(Some(_overflow)) => Err(LimitError::InvalidBitWidth { bits: u32::MAX }),
                Err(None) => Err(LimitError::InvalidSyntax),
            }
        } else {
            match parse_ascii_u64(bytes) {
                Ok(val) => Self::try_from_u64(val),
                Err(Some(overflow)) => Err(LimitError::Oversize {
                    value: overflow,
                    max: MAX_TOKEN_LEN as u32,
                }),
                Err(None) => Err(LimitError::InvalidSyntax),
            }
        }
    }
}

/// Parses an unsigned ASCII base-10 integer without permitting leading `+`,
/// signs, or underscores.
const fn parse_ascii_u64(bytes: &[u8]) -> Result<u64, Option<u64>> {
    if bytes.is_empty() {
        return Err(None);
    }
    let mut acc: u64 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if !b.is_ascii_digit() {
            return Err(None);
        }
        let digit = (b - b'0') as u64;
        let next_opt = match acc.checked_mul(10) {
            Some(v) => v.checked_add(digit),
            None => None,
        };
        match next_opt {
            Some(next) => acc = next,
            None => {
                // Verify all remaining bytes are still ASCII digits so
                // non-numeric garbage like `"999999999999999999999xyz"` reports
                // `InvalidSyntax` (`Err(None)`) rather than numeric overflow
                // (`Err(Some(u64::MAX))`).
                let mut j = i + 1;
                while j < bytes.len() {
                    if !bytes[j].is_ascii_digit() {
                        return Err(None);
                    }
                    j += 1;
                }
                return Err(Some(u64::MAX));
            }
        }
        i += 1;
    }
    Ok(acc)
}

impl FromStr for Limit {
    type Err = LimitError;

    #[inline]
    fn from_str(s: &str) -> Result<Self, Self::Err> { Self::parse_str(s) }
}

amplify::stringly::impl_try_from_stringly_standard!(Limit);
amplify::stringly::impl_into_stringly_standard!(Limit);

impl TryFrom<u8> for Limit {
    type Error = LimitError;

    #[inline]
    fn try_from(value: u8) -> Result<Self, Self::Error> { Self::try_from_u32(u32::from(value)) }
}

impl TryFrom<u16> for Limit {
    type Error = LimitError;

    #[inline]
    fn try_from(value: u16) -> Result<Self, Self::Error> { Self::try_from_u32(u32::from(value)) }
}

impl TryFrom<u24> for Limit {
    type Error = LimitError;

    #[inline]
    fn try_from(value: u24) -> Result<Self, Self::Error> { Self::try_from_u32(value.to_u32()) }
}

impl TryFrom<u32> for Limit {
    type Error = LimitError;

    #[inline]
    fn try_from(value: u32) -> Result<Self, Self::Error> { Self::try_from_u32(value) }
}

impl TryFrom<u64> for Limit {
    type Error = LimitError;

    #[inline]
    fn try_from(value: u64) -> Result<Self, Self::Error> { Self::try_from_u64(value) }
}

impl TryFrom<usize> for Limit {
    type Error = LimitError;

    #[inline]
    fn try_from(value: usize) -> Result<Self, Self::Error> {
        let v = u64::try_from(value).unwrap_or(u64::MAX);
        Self::try_from_u64(v)
    }
}
