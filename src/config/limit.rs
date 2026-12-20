//! Size limits, their textual syntax and wire prefix widths.

use core::num::NonZeroU32;
use core::str::FromStr;

use amplify::confined::{U8MAX, U16MAX};
use amplify::num::u24;

use crate::MAX_TOKEN_LEN;
use crate::error::LimitError;

/// An upper bound in `1..=TOP`, written as a number or as a bit width.
///
/// [`Limit`] bounds string payloads and [`DepthLimit`](super::DepthLimit)
/// bounds bracket nesting.
///
/// [`FromStr`] accepts a decimal number or a bit width such as `"8bit"`,
/// which stands for `2^8 - 1 = 255`. With the `serde` feature,
/// human-readable input also accepts integers. Serialization always writes
/// the number as a `u32`.
///
/// ```
/// use qlex::config::{DepthLimit, Limit};
///
/// let limit = "16bit".parse::<Limit>().unwrap();
/// assert_eq!(limit.as_u32(), 65_535);
/// assert_eq!(limit.len_prefix_bytes(), 2);
/// assert_eq!("1048576".parse::<Limit>(), Ok(Limit::MAX));
/// assert!("1048577".parse::<Limit>().is_err());
///
/// assert_eq!("16bit".parse::<DepthLimit>(), Ok(DepthLimit::MAX));
/// assert!("17bit".parse::<DepthLimit>().is_err());
/// ```
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Display)]
#[display(inner)]
#[cfg_attr(feature = "serde", derive(Serialize), serde(transparent))]
pub struct Bound<const TOP: u32>(NonZeroU32);

/// Maximum string payload in bytes (`1..=`[`MAX_TOKEN_LEN`]), written as a
/// number or as a bit width from `"1bit"` to `"20bit"`.
pub type Limit = Bound<{ MAX_TOKEN_LEN as u32 }>;

impl<const TOP: u32> Bound<TOP> {
    /// The smallest limit (`1`).
    pub const MIN: Self = Self(NonZeroU32::MIN);
    /// The largest limit (`TOP`).
    pub const MAX: Self = Self(NonZeroU32::new(TOP).unwrap());
    /// The widest bit-width shortcut whose value does not exceed `TOP`.
    pub const MAX_BITS: u32 = (TOP as u64 + 1).ilog2();

    /// Constructs a limit from a number in `1..=TOP`.
    #[inline]
    pub const fn try_from_u32(val: u32) -> Result<Self, LimitError> {
        Self::try_from_u64(val as u64)
    }

    /// Constructs a limit from a number in `1..=TOP`.
    #[inline]
    pub const fn try_from_u64(val: u64) -> Result<Self, LimitError> {
        if val > TOP as u64 {
            return Err(LimitError::Oversize {
                value: val,
                max: TOP,
            });
        }
        match NonZeroU32::new(val as u32) {
            Some(nz) => Ok(Self(nz)),
            None => Err(LimitError::Zero),
        }
    }

    /// Constructs the limit `2^bits - 1` from a bit width in
    /// `1..=`[`Self::MAX_BITS`].
    #[inline]
    pub const fn from_bits(bits: u32) -> Result<Self, LimitError> {
        if bits == 0 || bits > Self::MAX_BITS {
            return Err(LimitError::InvalidBitWidth {
                bits,
                max: Self::MAX_BITS,
            });
        }
        Self::try_from_u64((1u64 << bits) - 1)
    }

    /// Returns the limit as a `u32`.
    #[inline]
    pub const fn as_u32(self) -> u32 { self.0.get() }

    /// Returns the limit as a `usize`.
    #[inline]
    pub const fn as_usize(self) -> usize { self.0.get() as usize }
}

/// Parses a decimal number in `1..=TOP` or a bit width from `"1bit"` to
/// [`Bound::MAX_BITS`].
impl<const TOP: u32> FromStr for Bound<TOP> {
    type Err = LimitError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.as_bytes() {
            [width @ .., b'b', b'i', b't'] => match parse_decimal(width) {
                Some(bits) if bits <= u32::MAX as u64 => Self::from_bits(bits as u32),
                Some(_) => Self::from_bits(u32::MAX),
                None => Err(LimitError::InvalidSyntax),
            },
            number => match parse_decimal(number) {
                Some(val) => Self::try_from_u64(val),
                None => Err(LimitError::InvalidSyntax),
            },
        }
    }
}

impl Limit {
    /// `"8bit"`: 255 bytes.
    pub const BITS_8: Self = Self(NonZeroU32::new(u8::MAX as u32).unwrap());
    /// `"16bit"`: 65,535 bytes.
    pub const BITS_16: Self = Self(NonZeroU32::new(u16::MAX as u32).unwrap());
    /// `"20bit"`: 1,048,575 bytes.
    pub const BITS_20: Self = Self(NonZeroU32::new((1 << 20) - 1).unwrap());

    /// Returns the width in bytes of the length prefix of a payload bounded
    /// by this limit: 1 up to 255 bytes, 2 up to 65,535 bytes and 3 above.
    #[inline]
    pub const fn len_prefix_bytes(self) -> usize {
        let limit = self.as_usize();
        if limit <= U8MAX {
            1
        } else if limit <= U16MAX {
            2
        } else {
            3
        }
    }
}

/// Parses unsigned decimal digits without a sign or separators, saturating at
/// `u64::MAX`.
const fn parse_decimal(digits: &[u8]) -> Option<u64> {
    if digits.is_empty() {
        return None;
    }
    let mut value = 0u64;
    let mut i = 0;
    while i < digits.len() {
        if !digits[i].is_ascii_digit() {
            return None;
        }
        value = value
            .saturating_mul(10)
            .saturating_add((digits[i] - b'0') as u64);
        i += 1;
    }
    Some(value)
}

macro_rules! impl_try_from {
    ($($int:ty => $widen:expr),+ $(,)?) => {$(
        impl<const TOP: u32> TryFrom<$int> for Bound<TOP> {
            type Error = LimitError;

            #[inline]
            fn try_from(value: $int) -> Result<Self, Self::Error> {
                Self::try_from_u64($widen(value))
            }
        }
    )+};
}

impl_try_from! {
    u8 => u64::from,
    u16 => u64::from,
    u24 => |value: u24| u64::from(value.to_u32()),
    u32 => u64::from,
    u64 => u64::from,
    usize => |value| u64::try_from(value).unwrap_or(u64::MAX),
}

amplify::stringly::impl_try_from_stringly_standard!(Limit);
amplify::stringly::impl_into_stringly_standard!(Limit);
