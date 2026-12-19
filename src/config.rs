//! Format-agnostic `no_std` / `no_alloc` lexer and decoder configuration types.
//!
//! All types in this module are strictly independent of token wire types (`crate::token`) and
//! support deterministic `StrictEncode` / `StrictDecode` binary serialization as well as optional
//! zero-allocation `serde` serialization and deserialization (`feature = "serde"`).

use core::cmp::Ordering;
#[cfg(feature = "serde")]
use core::fmt::{self, Formatter};
use core::num::{NonZeroU16, NonZeroU32, NonZeroU8};
use core::ops::Deref;
use core::str::FromStr;

use amplify::confined::{self, Confined, HeaplessString, HeaplessVec, heapless, U16MAX, U8MAX};
use amplify::io::IoError;
use amplify::num::{u24, u4};
use strict_encoding::{
    DecodeError, MaxLen, ReadRaw, StrictDecode, StrictDeserialize, StrictEncode, StrictSerialize,
    WriteRaw,
};

use crate::error::{ConfigError, LimitError};
use crate::header::{AsciiName, LangName, QlexHeader, Version};
use crate::MAX_TOKEN_LEN;

/// Maximum length in Unicode scalar values (`char`s) of any configured delimiter, comment marker,
/// escape sequence, or multi-character line ending.
pub const MAX_SENTINEL_CHARS: usize = 16;

/// Maximum UTF-8 byte length of any configured sentinel (`MAX_SENTINEL_CHARS * 4 = 64`).
pub const MAX_SENTINEL_BYTES: usize = 64;

/// Maximum number of named string rules in [`StringRules`] (`u4` IDs `0..=15`).
pub const MAX_STRING_RULES: usize = 16;

/// Maximum ASCII byte length of a string rule key in [`StringRules`].
pub const MAX_RULE_NAME_LEN: usize = 64;

/// Confined non-empty UTF-8 delimiter or comment/escape sentinel (`1..=64` UTF-8 bytes).
pub type Delim = HeaplessString<MAX_SENTINEL_BYTES, 1, MAX_SENTINEL_BYTES, u8>;

/// Constructs a [`Delim`] (`1..=64` UTF-8 bytes) from a `&str` without heap allocation.
///
/// Note that character-count bounds (`1..=MAX_SENTINEL_CHARS`, i.e. `1..=16` Unicode scalar values)
/// are enforced during configuration compilation (`Config::validate` / `SentinelTable::compile`).
pub fn delim_from_str(s: &str) -> Result<Delim, confined::Error> {
    if s.is_empty() {
        return Err(confined::Error::Undersize { len: 0, min_len: 1 });
    }
    if s.len() > MAX_SENTINEL_BYTES {
        return Err(confined::Error::Oversize {
            len: s.len(),
            max_len: MAX_SENTINEL_BYTES,
        });
    }
    let mut raw = heapless::Vec::<u8, MAX_SENTINEL_BYTES, u8>::new();
    raw.extend_from_slice(s.as_bytes())
        .map_err(|_| confined::Error::CapacityExceeded {
            len: MAX_SENTINEL_BYTES,
        })?;
    let hs =
        heapless::String::<MAX_SENTINEL_BYTES, u8>::from_utf8(raw).unwrap_or_else(|_| unreachable!());
    Confined::try_from(hs)
}

/// Confined byte-length limit (`1..=MAX_TOKEN_LEN`, i.e. `1..=(1 << 20)` = `1..=1_048_576`).
///
/// Strict-encodes as a 3-byte little-endian `u24` validated in `1..=MAX_TOKEN_LEN`.
/// Parses (`FromStr` / `serde::Deserialize`) from either an unsigned base-10 integer
/// (`1..=1_048_576`) or a bit-width shortcut `"<N>bit"` (`1 <= N <= 20`, yielding `(1 << N) - 1`,
/// e.g. `"8bit"` = `255`, `"16bit"` = `65_535`, `"20bit"` = `1_048_575`).
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Display, From)]
#[display(inner)]
pub struct Limit(
    #[from(NonZeroU8)]
    #[from(NonZeroU16)]
    NonZeroU32,
);

impl Limit {
    /// Minimum supported byte limit (`1` byte).
    pub const MIN: Self = Self(NonZeroU32::MIN);
    /// Maximum supported byte limit (`MAX_TOKEN_LEN = 1 << 20 = 1_048_576` bytes).
    pub const MAX: Self = Self(NonZeroU32::new(MAX_TOKEN_LEN as u32).unwrap());
    /// `"8bit"` shortcut constant (`2^8 - 1 = 255` bytes).
    pub const BITS_8: Self = Self(NonZeroU32::new(u8::MAX as u32).unwrap());
    /// `"16bit"` shortcut constant (`2^16 - 1 = 65_535` bytes).
    pub const BITS_16: Self = Self(NonZeroU32::new(u16::MAX as u32).unwrap());
    /// `"20bit"` shortcut constant (`2^20 - 1 = 1_048_575` bytes).
    pub const BITS_20: Self = Self(NonZeroU32::new((1 << 20) - 1).unwrap());

    /// Validates and constructs a [`Limit`] from an exact `u32` byte bound (`1..=MAX_TOKEN_LEN`).
    #[inline]
    pub const fn try_from_u32(val: u32) -> Result<Self, LimitError> {
        let Some(nz) = NonZeroU32::new(val) else {
            return Err(LimitError::Zero);
        };
        if val > MAX_TOKEN_LEN as u32 {
            return Err(LimitError::Oversize {
                value: val as u64,
                max: MAX_TOKEN_LEN as u32,
            });
        }
        Ok(Self(nz))
    }

    /// Validates and constructs a [`Limit`] from an exact `u64` byte bound (`1..=MAX_TOKEN_LEN`).
    #[inline]
    pub const fn try_from_u64(val: u64) -> Result<Self, LimitError> {
        if val == 0 {
            return Err(LimitError::Zero);
        }
        if val > MAX_TOKEN_LEN as u64 {
            return Err(LimitError::Oversize {
                value: val,
                max: MAX_TOKEN_LEN as u32,
            });
        }
        let Some(nz) = NonZeroU32::new(val as u32) else {
            unreachable!();
        };
        Ok(Self(nz))
    }

    /// Constructs a [`Limit`] from a bit-width shortcut `bits` in `1..=20`, mapping to
    /// `(1 << bits) - 1`.
    #[inline]
    pub const fn from_bits(bits: u8) -> Result<Self, LimitError> {
        if bits == 0 || bits > 20 {
            return Err(LimitError::InvalidBitWidth { bits: bits as u32 });
        }
        let Some(nz) = NonZeroU32::new((1u32 << bits) - 1) else {
            unreachable!();
        };
        Ok(Self(nz))
    }

    /// Returns the underlying `u24` byte bound (`1..=1_048_576`).
    #[inline]
    pub const fn as_u24(self) -> u24 {
        u24::with(self.0.get())
    }

    /// Returns the byte bound as `u32` (`1..=1_048_576`).
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0.get()
    }

    /// Returns the byte bound as `usize` (`1..=1_048_576`).
    #[inline]
    pub const fn as_usize(self) -> usize {
        self.0.get() as usize
    }

    /// Returns the canonical `.qlex` wire length-prefix width in bytes (`1` for `<= U8MAX`, `2`
    /// for `<= U16MAX`, `3` for `<= MAX_TOKEN_LEN`) used when framing `Token::String` payloads
    /// bounded by this [`Limit`].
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
    /// Parses a [`Limit`] at compile time or runtime from an ASCII base-10 integer
    /// (`"1"`..=`"1048576"`) or a bit-width shortcut (`"1bit"`..=`"20bit"`).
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

/// Parses an unsigned ASCII base-10 integer without permitting leading `+`, signs, or underscores.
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
                // Verify all remaining bytes are still ASCII digits so non-numeric garbage like
                // `"999999999999999999999xyz"` reports `InvalidSyntax` (`Err(None)`) rather than
                // numeric overflow (`Err(Some(u64::MAX))`).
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
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_str(s)
    }
}

amplify::stringly::impl_try_from_stringly_standard!(Limit);
amplify::stringly::impl_into_stringly_standard!(Limit);

impl TryFrom<u8> for Limit {
    type Error = LimitError;

    #[inline]
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::try_from_u32(u32::from(value))
    }
}

impl TryFrom<u16> for Limit {
    type Error = LimitError;

    #[inline]
    fn try_from(value: u16) -> Result<Self, Self::Error> {
        Self::try_from_u32(u32::from(value))
    }
}

impl TryFrom<u24> for Limit {
    type Error = LimitError;

    #[inline]
    fn try_from(value: u24) -> Result<Self, Self::Error> {
        Self::try_from_u32(value.to_u32())
    }
}

impl TryFrom<u32> for Limit {
    type Error = LimitError;

    #[inline]
    fn try_from(value: u32) -> Result<Self, Self::Error> {
        Self::try_from_u32(value)
    }
}

impl TryFrom<u64> for Limit {
    type Error = LimitError;

    #[inline]
    fn try_from(value: u64) -> Result<Self, Self::Error> {
        Self::try_from_u64(value)
    }
}

impl TryFrom<usize> for Limit {
    type Error = LimitError;

    #[inline]
    fn try_from(value: usize) -> Result<Self, Self::Error> {
        let v = u64::try_from(value).unwrap_or(u64::MAX);
        Self::try_from_u64(v)
    }
}

impl StrictEncode for Limit {
    #[inline]
    fn strict_encode<W: WriteRaw>(&self, writer: W) -> Result<W, IoError> {
        self.as_u24().strict_encode(writer)
    }
}

impl StrictDecode for Limit {
    #[inline]
    fn strict_decode(reader: &mut impl ReadRaw) -> Result<Self, DecodeError> {
        let raw = u24::strict_decode(reader)?;
        let val = raw.to_u32();
        let Some(nz) = NonZeroU32::new(val) else {
            return Err(DecodeError::ZeroNatural);
        };
        if val as usize > MAX_TOKEN_LEN {
            return Err(confined::Error::Oversize {
                len: val as usize,
                max_len: MAX_TOKEN_LEN,
            }
            .into());
        }
        Ok(Self(nz))
    }
}

impl StrictSerialize for Limit {
    type MaxLen = MaxLen<3>;
}
impl StrictDeserialize for Limit {}

#[cfg(feature = "serde")]
impl serde::Serialize for Limit {
    #[inline]
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(self.as_u32())
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Limit {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct LimitVisitor;

        impl serde::de::Visitor<'_> for LimitVisitor {
            type Value = Limit;

            fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
                formatter.write_str(
                    "a byte limit integer in 1..=1048576 or a bit-width shortcut `<1..=20>bit`",
                )
            }

            #[inline]
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Limit::try_from_u64(v).map_err(E::custom)
            }

            #[inline]
            fn visit_u128<E: serde::de::Error>(self, v: u128) -> Result<Self::Value, E> {
                let capped = u64::try_from(v).unwrap_or(u64::MAX);
                Limit::try_from_u64(capped).map_err(E::custom)
            }

            #[inline]
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                let u = u64::try_from(v).map_err(|_| E::custom(LimitError::InvalidSyntax))?;
                Limit::try_from_u64(u).map_err(E::custom)
            }

            #[inline]
            fn visit_i128<E: serde::de::Error>(self, v: i128) -> Result<Self::Value, E> {
                let u = u128::try_from(v).map_err(|_| E::custom(LimitError::InvalidSyntax))?;
                self.visit_u128(u)
            }

            #[inline]
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Limit::from_str(v).map_err(E::custom)
            }

            #[inline]
            fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Self::Value, E> {
                let s = core::str::from_utf8(v).map_err(E::custom)?;
                Limit::from_str(s).map_err(E::custom)
            }
        }

        deserializer.deserialize_any(LimitVisitor)
    }
}

#[cfg(feature = "serde")]
mod serde_delim {
    use core::fmt::{self, Formatter};

    use super::{delim_from_str, Delim, MAX_SENTINEL_BYTES};

    #[inline]
    pub fn serialize<S: serde::Serializer>(val: &Delim, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(val.as_str())
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Delim, D::Error> {
        struct DelimVisitor;

        impl serde::de::Visitor<'_> for DelimVisitor {
            type Value = Delim;

            fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
                write!(
                    formatter,
                    "a non-empty UTF-8 delimiter string of at most {MAX_SENTINEL_BYTES} bytes"
                )
            }

            #[inline]
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                delim_from_str(v).map_err(E::custom)
            }

            #[inline]
            fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Self::Value, E> {
                let s = core::str::from_utf8(v).map_err(E::custom)?;
                delim_from_str(s).map_err(E::custom)
            }
        }

        deserializer.deserialize_str(DelimVisitor)
    }
}

#[cfg(feature = "serde")]
mod serde_opt_delim {
    use core::fmt::{self, Formatter};

    use super::{delim_from_str, serde_delim, Delim, MAX_SENTINEL_BYTES};

    #[inline]
    pub fn serialize<S: serde::Serializer>(
        val: &Option<Delim>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match val {
            Some(d) => serializer.serialize_some(d.as_str()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Delim>, D::Error> {
        struct OptDelimVisitor;

        impl<'de> serde::de::Visitor<'de> for OptDelimVisitor {
            type Value = Option<Delim>;

            fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
                write!(
                    formatter,
                    "an optional non-empty UTF-8 delimiter string of at most {MAX_SENTINEL_BYTES} bytes"
                )
            }

            #[inline]
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            #[inline]
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            #[inline]
            fn visit_some<D2: serde::Deserializer<'de>>(
                self,
                deserializer: D2,
            ) -> Result<Self::Value, D2::Error> {
                serde_delim::deserialize(deserializer).map(Some)
            }

            #[inline]
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                delim_from_str(v).map(Some).map_err(E::custom)
            }

            #[inline]
            fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Self::Value, E> {
                let s = core::str::from_utf8(v).map_err(E::custom)?;
                delim_from_str(s).map(Some).map_err(E::custom)
            }
        }

        deserializer.deserialize_option(OptDelimVisitor)
    }
}

/// Horizontal tab handling configuration (`[whitespace.tab]`).
#[derive(
    Copy,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Debug,
    StrictEncode,
    StrictDecode,
    StrictSerialize,
    StrictDeserialize
)]
#[strict_type(max_len = 2)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct TabConfig {
    /// Number of space columns represented by a single `\t` character.
    pub spaces: u8,
    /// When `true`, `\t` expands into `spaces` `' '` characters and merges with adjacent spaces
    /// into `Whitespace::Spaces`; when `false`, `\t` runs emit `Whitespace::Tabs`.
    #[cfg_attr(feature = "serde", serde(default))]
    pub join: bool,
}

impl TabConfig {
    /// Constructs a new [`TabConfig`].
    #[inline]
    pub const fn new(spaces: u8, join: bool) -> Self {
        Self { spaces, join }
    }
}

impl Default for TabConfig {
    #[inline]
    fn default() -> Self {
        Self {
            spaces: 4,
            join: false,
        }
    }
}

/// Whitespace and line-ending configuration (`[whitespace]`).
#[derive(
    Copy,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Debug,
    StrictEncode,
    StrictDecode,
    StrictSerialize,
    StrictDeserialize
)]
#[strict_type(max_len = 6)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct WhitespaceConfig {
    /// Recognize bare `\r` (`0x0D`) as a line ending.
    #[cfg_attr(feature = "serde", serde(default))]
    pub cr: bool,
    /// Recognize `\n` (`0x0A`) as a line ending.
    #[cfg_attr(feature = "serde", serde(default))]
    pub lf: bool,
    /// Recognize `\n\r` (`0x0A 0x0D`) as a single coalesced line ending.
    #[cfg_attr(feature = "serde", serde(default))]
    pub lfcr: bool,
    /// Recognize `\r\n` (`0x0D 0x0A`) as a single coalesced line ending.
    #[cfg_attr(feature = "serde", serde(default))]
    pub crlf: bool,
    /// Horizontal tab expansion and joining policy.
    #[cfg_attr(feature = "serde", serde(default))]
    pub tab: TabConfig,
}

impl WhitespaceConfig {
    /// Returns `true` if at least one line-ending sequence (`lf`, `crlf`, `lfcr`, or `cr`) is
    /// enabled.
    #[inline]
    pub const fn has_any_newline(&self) -> bool {
        self.lf || self.crlf || self.lfcr || self.cr
    }

    /// Returns the canonical line-ending sequence used when reconstructing `Whitespace::Newline`
    /// tokens during decoding (`"\n"` > `"\r\n"` > `"\n\r"` > `"\r"`), or `None` if all line
    /// endings are disabled.
    #[inline]
    pub const fn canonical_newline(&self) -> Option<&'static str> {
        if self.lf {
            Some("\n")
        } else if self.crlf {
            Some("\r\n")
        } else if self.lfcr {
            Some("\n\r")
        } else if self.cr {
            Some("\r")
        } else {
            None
        }
    }
}

impl Default for WhitespaceConfig {
    #[inline]
    fn default() -> Self {
        Self {
            cr: false,
            lf: true,
            lfcr: false,
            crlf: false,
            tab: TabConfig::default(),
        }
    }
}

/// Configuration for a single named string literal rule (`[strings.<name>]`).
#[derive(
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Debug,
    StrictEncode,
    StrictDecode,
    StrictSerialize,
    StrictDeserialize
)]
#[strict_type(max_len = 137)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct StringConfig {
    /// 4-bit string subtype identifier (`0..=15`) encoded in the low nibble of `Token::String`.
    pub id: u4,
    /// Opening and closing delimiter sentinel (`1..=16` chars, `1..=64` UTF-8 bytes).
    #[cfg_attr(feature = "serde", serde(with = "serde_delim"))]
    pub delim: Delim,
    /// Maximum UTF-8 byte length of the string payload (`1..=MAX_TOKEN_LEN`).
    pub limit: Limit,
    /// Whether raw line endings are permitted inside the string literal.
    #[cfg_attr(feature = "serde", serde(default))]
    pub multiline: bool,
    /// Whether common leading indentation across non-empty lines following a newline is stripped.
    #[cfg_attr(feature = "serde", serde(default, rename = "newline-unindent"))]
    pub newline_unindent: bool,
    /// Optional escape prefix sentinel (e.g. `"\\"`).
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "serde_opt_delim"
        )
    )]
    pub escape: Option<Delim>,
}

/// Key-sorted `no_alloc` map of up to 16 named string rules (`u4` IDs `0..=15`).
///
/// Entries are maintained in strictly ascending `AsciiName<64>` key order across programmatic
/// insertion, `serde` deserialization, and `StrictDecode` (which rejects unsorted or duplicate
/// keys with [`DecodeError::BrokenMapOrder`] and [`DecodeError::RepeatedMapValue`]).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct StringRules(
    HeaplessVec<(AsciiName<MAX_RULE_NAME_LEN>, StringConfig), MAX_STRING_RULES, 0, MAX_STRING_RULES, u8>,
);

impl StringRules {
    /// Constructs an empty [`StringRules`] map.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of configured string rules (`0..=16`).
    #[inline]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if no string rules are configured.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns the sorted `(name, rule)` slice.
    #[inline]
    pub fn as_slice(&self) -> &[(AsciiName<MAX_RULE_NAME_LEN>, StringConfig)] {
        self.0.as_slice()
    }

    /// Iterates over `(name, rule)` pairs in ascending key order.
    #[inline]
    pub fn iter(&self) -> core::slice::Iter<'_, (AsciiName<MAX_RULE_NAME_LEN>, StringConfig)> {
        self.0.as_slice().iter()
    }

    /// Looks up a [`StringConfig`] by rule name in `O(log N)` via binary search.
    #[inline]
    pub fn get(&self, name: &str) -> Option<&StringConfig> {
        let slice = self.0.as_slice();
        let idx = slice
            .binary_search_by(|(k, _)| k.as_str().cmp(name))
            .ok()?;
        Some(&slice[idx].1)
    }

    /// Looks up the `(name, rule)` entry at sorted position `index`.
    #[inline]
    pub fn get_index(&self, index: usize) -> Option<&(AsciiName<MAX_RULE_NAME_LEN>, StringConfig)> {
        self.0.as_slice().get(index)
    }

    /// Looks up the first `(name, rule)` entry matching the 4-bit rule identifier `id`.
    #[inline]
    pub fn get_by_id(&self, id: u4) -> Option<(&AsciiName<MAX_RULE_NAME_LEN>, &StringConfig)> {
        self.0
            .as_slice()
            .iter()
            .find(|(_, cfg)| cfg.id == id)
            .map(|(k, v)| (k, v))
    }

    /// Inserts or replaces a named [`StringConfig`] while preserving strictly sorted key order.
    ///
    /// Returns `Ok(Some(previous))` if `name` was already present, `Ok(None)` if inserted, or
    /// [`confined::Error::Oversize`] if 16 distinct rules are already present.
    pub fn insert(
        &mut self,
        name: AsciiName<MAX_RULE_NAME_LEN>,
        rule: StringConfig,
    ) -> Result<Option<StringConfig>, confined::Error> {
        match self.0.as_slice().binary_search_by(|(k, _)| k.cmp(&name)) {
            Ok(idx) => {
                let prev = core::mem::replace(&mut self.0.as_mut()[idx].1, rule);
                Ok(Some(prev))
            }
            Err(idx) => {
                if self.0.len() >= MAX_STRING_RULES {
                    return Err(confined::Error::Oversize {
                        len: self.0.len() + 1,
                        max_len: MAX_STRING_RULES,
                    });
                }
                self.0.push((name, rule))?;
                self.0.as_mut()[idx..].rotate_right(1);
                Ok(None)
            }
        }
    }

    /// Builds a [`StringRules`] map from an iterator of `(name, rule)` pairs, rejecting duplicate
    /// rule names with [`ConfigError::DuplicateRuleName`] and `> 16` rules with
    /// [`ConfigError::Confinement`].
    pub fn try_from_entries<I>(iter: I) -> Result<Self, ConfigError>
    where
        I: IntoIterator<Item = (AsciiName<MAX_RULE_NAME_LEN>, StringConfig)>,
    {
        let mut rules = Self::new();
        for (name, cfg) in iter {
            if rules.get(name.as_str()).is_some() {
                return Err(ConfigError::DuplicateRuleName);
            }
            rules.insert(name, cfg)?;
        }
        Ok(rules)
    }
}

impl Deref for StringRules {
    type Target = [(AsciiName<MAX_RULE_NAME_LEN>, StringConfig)];

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.0.as_slice()
    }
}

impl<'a> IntoIterator for &'a StringRules {
    type Item = &'a (AsciiName<MAX_RULE_NAME_LEN>, StringConfig);
    type IntoIter = core::slice::Iter<'a, (AsciiName<MAX_RULE_NAME_LEN>, StringConfig)>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for StringRules {
    type Item = (AsciiName<MAX_RULE_NAME_LEN>, StringConfig);
    type IntoIter =
        <heapless::Vec<(AsciiName<MAX_RULE_NAME_LEN>, StringConfig), MAX_STRING_RULES, u8> as IntoIterator>::IntoIter;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl StrictEncode for StringRules {
    #[inline]
    fn strict_encode<W: WriteRaw>(&self, writer: W) -> Result<W, IoError> {
        self.0.strict_encode(writer)
    }
}

impl StrictDecode for StringRules {
    fn strict_decode(reader: &mut impl ReadRaw) -> Result<Self, DecodeError> {
        let len = reader.read_raw_len::<MAX_STRING_RULES>()?;
        let mut col = heapless::Vec::<
            (AsciiName<MAX_RULE_NAME_LEN>, StringConfig),
            MAX_STRING_RULES,
            u8,
        >::new();
        for _ in 0..len {
            let key = AsciiName::<MAX_RULE_NAME_LEN>::strict_decode(reader)?;
            if let Some((last, _)) = col.last() {
                match last.cmp(&key) {
                    Ordering::Greater => return Err(DecodeError::BrokenMapOrder),
                    Ordering::Equal => return Err(DecodeError::RepeatedMapValue),
                    Ordering::Less => {}
                }
            }
            let val = StringConfig::strict_decode(reader)?;
            col.push((key, val)).map_err(|_| {
                DecodeError::Confinement(confined::Error::CapacityExceeded {
                    len: MAX_STRING_RULES,
                })
            })?;
        }
        Confined::try_from(col).map(Self).map_err(DecodeError::from)
    }
}

impl StrictSerialize for StringRules {
    type MaxLen = MaxLen<3233>;
}
impl StrictDeserialize for StringRules {}

#[cfg(feature = "serde")]
impl serde::Serialize for StringRules {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(self.len()))?;
        for (name, rule) in self.as_slice() {
            map.serialize_entry(name, rule)?;
        }
        map.end()
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for StringRules {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StringRulesVisitor;

        impl<'de> serde::de::Visitor<'de> for StringRulesVisitor {
            type Value = StringRules;

            fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
                write!(
                    formatter,
                    "a map of at most {MAX_STRING_RULES} named string rules"
                )
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut access: M,
            ) -> Result<Self::Value, M::Error> {
                let mut rules = StringRules::new();
                while let Some((name, cfg)) =
                    access.next_entry::<AsciiName<MAX_RULE_NAME_LEN>, StringConfig>()?
                {
                    if rules.get(name.as_str()).is_some() {
                        return Err(serde::de::Error::custom(ConfigError::DuplicateRuleName));
                    }
                    rules.insert(name, cfg).map_err(serde::de::Error::custom)?;
                }
                Ok(rules)
            }
        }

        deserializer.deserialize_map(StringRulesVisitor)
    }
}

/// Asymmetric opening/closing delimiter pair (`{ start, end }`) used for multi-line comments.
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
#[display("{start}...{end}")]
#[strict_type(max_len = 130)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct DelimPair {
    /// Opening delimiter sentinel (`1..=16` chars, `1..=64` UTF-8 bytes).
    #[cfg_attr(feature = "serde", serde(with = "serde_delim"))]
    pub start: Delim,
    /// Closing delimiter sentinel (`1..=16` chars, `1..=64` UTF-8 bytes).
    #[cfg_attr(feature = "serde", serde(with = "serde_delim"))]
    pub end: Delim,
}

impl DelimPair {
    /// Constructs a new [`DelimPair`] from validated [`Delim`] bounds.
    #[inline]
    pub const fn new(start: Delim, end: Delim) -> Self {
        Self { start, end }
    }

    /// Constructs a [`DelimPair`] from UTF-8 `&str` slices without heap allocation.
    pub fn try_from_strs(start: &str, end: &str) -> Result<Self, confined::Error> {
        Ok(Self {
            start: delim_from_str(start)?,
            end: delim_from_str(end)?,
        })
    }
}

/// Single-line, multi-line, and documentation comment configuration (`[comments]`).
#[derive(
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Debug,
    Default,
    StrictEncode,
    StrictDecode,
    StrictSerialize,
    StrictDeserialize
)]
#[strict_type(max_len = 394)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct CommentsConfig {
    /// Prefix marker for single-line regular comments (e.g. `"--"`).
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "serde_opt_delim"
        )
    )]
    pub singleline: Option<Delim>,
    /// Prefix marker for single-line documentation comments (e.g. `"---"`).
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            rename = "doc-singleline",
            skip_serializing_if = "Option::is_none",
            with = "serde_opt_delim"
        )
    )]
    pub doc_singleline: Option<Delim>,
    /// Opening and closing markers for multi-line regular comments (e.g. `"{-"` / `"-}"`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub multiline: Option<DelimPair>,
    /// Opening and closing markers for multi-line documentation comments (e.g. `"{--"` / `"--}"`).
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            rename = "doc-multiline",
            skip_serializing_if = "Option::is_none"
        )
    )]
    pub doc_multiline: Option<DelimPair>,
}

/// Complete format-agnostic lexical language specification (`no_std` / `no_alloc`).
#[derive(
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Debug,
    StrictEncode,
    StrictDecode,
    StrictSerialize,
    StrictDeserialize
)]
#[strict_type(max_len = 3895)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Config {
    /// Graphic-ASCII language identifier (`1..=255` bytes in `0x21..=0x7E`).
    pub name: LangName,
    /// Language specification semantic version.
    pub version: Version,
    /// Whitespace, tab, and line-ending rules.
    pub whitespace: WhitespaceConfig,
    /// Key-sorted map of up to 16 named string literal rules.
    #[cfg_attr(feature = "serde", serde(default))]
    pub strings: StringRules,
    /// Single-line, multi-line, and documentation comment rules.
    #[cfg_attr(feature = "serde", serde(default))]
    pub comments: CommentsConfig,
}

impl Config {
    /// Returns the `.qlex` binary stream header corresponding to this [`Config`].
    #[inline]
    pub fn header(&self) -> QlexHeader {
        QlexHeader::new(self.name.clone(), self.version)
    }

    /// Validates all semantic invariants of this [`Config`] (unique `u4` string IDs, unique
    /// top-level sentinels, `1..=16` char sentinel bounds, and tab/newline consistency).
    #[inline]
    pub fn validate(&self) -> Result<(), ConfigError> {
        crate::sentinel::SentinelTable::compile(self).map(|_| ())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use core::num::{NonZeroU16, NonZeroU8};

    use amplify::confined;
    use amplify::num::{u24, u4};
    use strict_encoding::{
        DecodeError, DeserializeError, StrictDecode, StrictDeserialize, StrictEncode,
        StrictReader, StrictSerialize, StrictWriter,
    };

    use super::{
        delim_from_str, CommentsConfig, Config, DelimPair, Limit, StringConfig, StringRules,
        TabConfig, WhitespaceConfig, MAX_RULE_NAME_LEN, MAX_SENTINEL_BYTES, MAX_STRING_RULES,
    };
    use crate::error::LimitError;
    use crate::header::{AsciiName, LangName, Version};
    use crate::MAX_TOKEN_LEN;

    pub(crate) fn build_parseltongue_config() -> Config {
        let mut strings = StringRules::new();
        let esc = Some(delim_from_str("\\").unwrap());

        strings
            .insert(
                AsciiName::try_from_str("single").unwrap(),
                StringConfig {
                    id: u4::with(0),
                    delim: delim_from_str("'").unwrap(),
                    limit: Limit::BITS_8,
                    multiline: false,
                    newline_unindent: false,
                    escape: esc.clone(),
                },
            )
            .unwrap();
        strings
            .insert(
                AsciiName::try_from_str("double").unwrap(),
                StringConfig {
                    id: u4::with(1),
                    delim: delim_from_str("\"").unwrap(),
                    limit: Limit::BITS_16,
                    multiline: true,
                    newline_unindent: false,
                    escape: esc.clone(),
                },
            )
            .unwrap();
        strings
            .insert(
                AsciiName::try_from_str("tripple").unwrap(),
                StringConfig {
                    id: u4::with(2),
                    delim: delim_from_str("\"\"\"").unwrap(),
                    limit: Limit::BITS_20,
                    multiline: true,
                    newline_unindent: true,
                    escape: esc.clone(),
                },
            )
            .unwrap();
        strings
            .insert(
                AsciiName::try_from_str("backtick").unwrap(),
                StringConfig {
                    id: u4::with(3),
                    delim: delim_from_str("`").unwrap(),
                    limit: Limit::BITS_8,
                    multiline: false,
                    newline_unindent: false,
                    escape: esc,
                },
            )
            .unwrap();

        Config {
            name: LangName::try_from_str("ParselTongue").unwrap(),
            version: Version::new(1, 0, 0),
            whitespace: WhitespaceConfig {
                cr: true,
                lf: true,
                lfcr: true,
                crlf: false,
                tab: TabConfig::new(4, true),
            },
            strings,
            comments: CommentsConfig {
                singleline: Some(delim_from_str("--").unwrap()),
                doc_singleline: Some(delim_from_str("---").unwrap()),
                multiline: Some(DelimPair::try_from_strs("{-", "-}").unwrap()),
                doc_multiline: Some(DelimPair::try_from_strs("{--", "--}").unwrap()),
            },
        }
    }

    #[test]
    fn limit_integers_bit_shortcuts_prefix_widths_and_rejections() {
        // Exact integer bounds
        for (raw, expected_prefix_bytes) in [
            (1u32, 1usize),
            (100, 1),
            (255, 1),
            (256, 2),
            (4096, 2),
            (65_535, 2),
            (65_536, 3),
            (1_048_575, 3),
            (1_048_576, 3),
        ] {
            let lim = Limit::try_from_u32(raw).unwrap();
            assert_eq!(lim.as_u32(), raw);
            assert_eq!(lim.as_usize(), raw as usize);
            assert_eq!(lim.as_u24(), u24::with(raw));
            assert_eq!(lim.len_prefix_bytes(), expected_prefix_bytes);
            assert_eq!(Limit::try_from(raw as u64).unwrap(), lim);
            assert_eq!(Limit::try_from(raw as usize).unwrap(), lim);
        }

        // Const-context Limit::parse_str evaluation
        const CONST_12BIT: Limit = match Limit::parse_str("12bit") {
            Ok(v) => v,
            Err(_) => panic!("const 12bit failed"),
        };
        const CONST_4096: Limit = match Limit::parse_str("4096") {
            Ok(v) => v,
            Err(_) => panic!("const 4096 failed"),
        };
        assert_eq!(CONST_12BIT.as_u32(), 4095);
        assert_eq!(CONST_4096.as_u32(), 4096);

        // String integers via FromStr
        assert_eq!("1".parse::<Limit>().unwrap().as_u32(), 1);
        assert_eq!("100".parse::<Limit>().unwrap().as_u32(), 100);
        assert_eq!("4096".parse::<Limit>().unwrap().as_u32(), 4096);
        assert_eq!("1048576".parse::<Limit>().unwrap(), Limit::MAX);

        // All 1..=20 "<N>bit" shortcuts
        let shortcuts = [
            ("1bit", 1u8, 1u32, 1usize),
            ("2bit", 2, 3, 1),
            ("8bit", 8, 255, 1),
            ("9bit", 9, 511, 2),
            ("12bit", 12, 4095, 2),
            ("16bit", 16, 65_535, 2),
            ("17bit", 17, 131_071, 3),
            ("20bit", 20, 1_048_575, 3),
        ];
        for (text, bits, val, prefix_w) in shortcuts {
            let parsed: Limit = text.parse().unwrap();
            assert_eq!(parsed, Limit::from_bits(bits).unwrap());
            assert_eq!(parsed.as_u32(), val);
            assert_eq!(parsed.len_prefix_bytes(), prefix_w);
        }
        for b in 1u8..=20 {
            assert_eq!(Limit::from_bits(b).unwrap().as_u32(), (1u32 << b) - 1);
        }
        assert_eq!(Limit::BITS_8.as_u32(), 255);
        assert_eq!(Limit::BITS_16.as_u32(), 65_535);
        assert_eq!(Limit::BITS_20.as_u32(), 1_048_575);
        assert_eq!(Limit::MAX.as_u32(), 1_048_576);
        assert_eq!(Limit::from(NonZeroU8::new(42).unwrap()).as_u32(), 42);
        assert_eq!(Limit::from(NonZeroU16::new(9000).unwrap()).as_u32(), 9000);
        assert_eq!(Limit::try_from("20bit").unwrap(), Limit::BITS_20);
        assert_eq!(Limit::try_from("4096").unwrap().as_u32(), 4096);

        // Derived Display and Getters on Limit and DelimPair
        {
            use core::fmt::{self, Write};
            struct Buf([u8; 32], usize);
            impl Write for Buf {
                fn write_str(&mut self, s: &str) -> fmt::Result {
                    self.0[self.1..self.1 + s.len()].copy_from_slice(s.as_bytes());
                    self.1 += s.len();
                    Ok(())
                }
            }
            let mut b = Buf([0u8; 32], 0);
            write!(b, "{}", Limit::BITS_16).unwrap();
            assert_eq!(core::str::from_utf8(&b.0[..b.1]).unwrap(), "65535");

            let pair = DelimPair::try_from_strs("{-", "-}").unwrap();
            assert_eq!(pair.start().as_str(), "{-");
            assert_eq!(pair.end().as_str(), "-}");
            b.1 = 0;
            write!(b, "{pair}").unwrap();
            assert_eq!(core::str::from_utf8(&b.0[..b.1]).unwrap(), "{-...-}");
        }

        #[cfg(feature = "alloc")]
        {
            use alloc::string::String;
            assert_eq!(String::from(Limit::BITS_8), "255");
            assert_eq!(Limit::try_from(String::from("16bit")).unwrap(), Limit::BITS_16);
        }

        // Rejections: 0 and > 1_048_576
        assert_eq!(Limit::try_from_u32(0), Err(LimitError::Zero));
        assert_eq!(Limit::try_from_u64(0), Err(LimitError::Zero));
        assert_eq!(Limit::try_from(0u8), Err(LimitError::Zero));
        assert_eq!(Limit::try_from(0u16), Err(LimitError::Zero));
        assert_eq!(Limit::try_from(u24::ZERO), Err(LimitError::Zero));
        assert_eq!("0".parse::<Limit>(), Err(LimitError::Zero));

        assert_eq!(
            Limit::try_from_u32(1_048_577),
            Err(LimitError::Oversize {
                value: 1_048_577,
                max: MAX_TOKEN_LEN as u32,
            })
        );
        assert_eq!(
            "1048577".parse::<Limit>(),
            Err(LimitError::Oversize {
                value: 1_048_577,
                max: MAX_TOKEN_LEN as u32,
            })
        );
        assert_eq!(
            "99999999999999999999999999999".parse::<Limit>(),
            Err(LimitError::Oversize {
                value: u64::MAX,
                max: MAX_TOKEN_LEN as u32,
            })
        );

        // Rejections: invalid bit widths ("0bit", "21bit", "24bit")
        assert_eq!(
            Limit::from_bits(0),
            Err(LimitError::InvalidBitWidth { bits: 0 })
        );
        assert_eq!(
            Limit::from_bits(21),
            Err(LimitError::InvalidBitWidth { bits: 21 })
        );
        assert_eq!(
            "0bit".parse::<Limit>(),
            Err(LimitError::InvalidBitWidth { bits: 0 })
        );
        assert_eq!(
            "21bit".parse::<Limit>(),
            Err(LimitError::InvalidBitWidth { bits: 21 })
        );
        assert_eq!(
            "24bit".parse::<Limit>(),
            Err(LimitError::InvalidBitWidth { bits: 24 })
        );
        assert_eq!(
            "99999999999999999999999999999bit".parse::<Limit>(),
            Err(LimitError::InvalidBitWidth { bits: u32::MAX })
        );

        // Rejections: invalid syntax
        for bad in [
            "",
            "bit",
            "-1",
            "+8",
            "+8bit",
            "-8bit",
            "8bits",
            "8BIT",
            "16 bit",
            " 16",
            "1_024",
            "abc",
            "999999999999999999999999xyz",
        ] {
            assert_eq!(
                bad.parse::<Limit>(),
                Err(LimitError::InvalidSyntax),
                "expected InvalidSyntax for {bad:?}"
            );
        }
    }

    #[test]
    fn limit_strict_encode_and_decode_boundaries() {
        for (limit, expected_le) in [
            (Limit::MIN, [0x01, 0x00, 0x00]),
            (Limit::BITS_8, [0xFF, 0x00, 0x00]),
            (Limit::BITS_16, [0xFF, 0xFF, 0x00]),
            (Limit::BITS_20, [0xFF, 0xFF, 0x0F]),
            (Limit::MAX, [0x00, 0x00, 0x10]),
        ] {
            let mut buf = [0u8; 3];
            let n = limit.strict_serialize_to_slice(&mut buf).unwrap();
            assert_eq!(n, 3);
            assert_eq!(buf, expected_le);
            assert_eq!(Limit::from_strict_serialized_slice(&buf).unwrap(), limit);
        }

        // Zero u24 on wire rejected with ZeroNatural
        assert_eq!(
            Limit::from_strict_serialized_slice(&[0x00, 0x00, 0x00]),
            Err(DeserializeError::Decode(DecodeError::ZeroNatural))
        );

        // 1_048_577 (0x10_0001) and u24::MAX (0xFF_FFFF) rejected with Oversize
        assert_eq!(
            Limit::from_strict_serialized_slice(&[0x01, 0x00, 0x10]),
            Err(DeserializeError::Decode(DecodeError::Confinement(
                confined::Error::Oversize {
                    len: 1_048_577,
                    max_len: MAX_TOKEN_LEN,
                }
            )))
        );
        assert_eq!(
            Limit::from_strict_serialized_slice(&[0xFF, 0xFF, 0xFF]),
            Err(DeserializeError::Decode(DecodeError::Confinement(
                confined::Error::Oversize {
                    len: 0xFF_FFFF,
                    max_len: MAX_TOKEN_LEN,
                }
            )))
        );
    }

    #[test]
    fn programmatic_no_alloc_config_and_string_rules_invariants() {
        let cfg = build_parseltongue_config();
        cfg.validate().unwrap();
        assert_eq!(cfg.header().name, "ParselTongue");
        assert_eq!(cfg.header().version, Version::new(1, 0, 0));
        assert!(cfg.whitespace.has_any_newline());
        assert_eq!(cfg.whitespace.canonical_newline(), Some("\n"));

        // Keys are maintained in strictly ascending ASCII order regardless of insertion order.
        let keys: [&str; 4] = [
            cfg.strings.get_index(0).unwrap().0.as_str(),
            cfg.strings.get_index(1).unwrap().0.as_str(),
            cfg.strings.get_index(2).unwrap().0.as_str(),
            cfg.strings.get_index(3).unwrap().0.as_str(),
        ];
        assert_eq!(keys, ["backtick", "double", "single", "tripple"]);
        assert_eq!(cfg.strings.get("tripple").unwrap().limit, Limit::BITS_20);
        assert!(cfg.strings.get("tripple").unwrap().newline_unindent);
        assert_eq!(cfg.strings.get("missing"), None);
        assert_eq!(
            cfg.strings.get_by_id(u4::with(2)).unwrap().0.as_str(),
            "tripple"
        );
        assert_eq!(cfg.strings.get_by_id(u4::with(9)), None);

        // Replacing an existing rule preserves count and returns previous StringConfig.
        let mut copy = cfg.strings.clone();
        let prev = copy
            .insert(
                AsciiName::try_from_str("single").unwrap(),
                StringConfig {
                    id: u4::with(0),
                    delim: delim_from_str("'").unwrap(),
                    limit: Limit::try_from_u32(512).unwrap(),
                    multiline: false,
                    newline_unindent: false,
                    escape: None,
                },
            )
            .unwrap();
        assert_eq!(prev.unwrap().limit, Limit::BITS_8);
        assert_eq!(copy.len(), 4);
        assert_eq!(copy.get("single").unwrap().limit.as_u32(), 512);

        // Filling up to 16 rules succeeds; 17th distinct rule fails with Oversize.
        let mut full = StringRules::new();
        for i in 0u8..16 {
            let name_bytes = [b'r', b'0' + (i / 10), b'0' + (i % 10)];
            full.insert(
                AsciiName::try_from_bytes(&name_bytes).unwrap(),
                StringConfig {
                    id: u4::with(i),
                    delim: delim_from_str("'").unwrap(),
                    limit: Limit::BITS_8,
                    multiline: false,
                    newline_unindent: false,
                    escape: None,
                },
            )
            .unwrap();
        }
        assert_eq!(full.len(), MAX_STRING_RULES);
        assert_eq!(
            full.insert(
                AsciiName::try_from_str("r99").unwrap(),
                StringConfig {
                    id: u4::with(0),
                    delim: delim_from_str("\"").unwrap(),
                    limit: Limit::BITS_8,
                    multiline: false,
                    newline_unindent: false,
                    escape: None,
                },
            ),
            Err(confined::Error::Oversize {
                len: 17,
                max_len: MAX_STRING_RULES,
            })
        );

        // Delim byte bounds: 0 fails Undersize, 64 succeeds, 65 fails Oversize.
        assert_eq!(
            delim_from_str(""),
            Err(confined::Error::Undersize { len: 0, min_len: 1 })
        );
        let d64 = core::str::from_utf8(&[b'#'; MAX_SENTINEL_BYTES]).unwrap();
        assert_eq!(delim_from_str(d64).unwrap().len(), MAX_SENTINEL_BYTES);
        let d65 = core::str::from_utf8(&[b'#'; MAX_SENTINEL_BYTES + 1]).unwrap();
        assert_eq!(
            delim_from_str(d65),
            Err(confined::Error::Oversize {
                len: MAX_SENTINEL_BYTES + 1,
                max_len: MAX_SENTINEL_BYTES,
            })
        );

        // try_from_entries sorts distinct entries and rejects duplicate rule names.
        let built = StringRules::try_from_entries(cfg.strings.iter().cloned()).unwrap();
        assert_eq!(built, cfg.strings);
        let dup_iter = [
            cfg.strings.get_index(0).unwrap().clone(),
            cfg.strings.get_index(0).unwrap().clone(),
        ];
        assert_eq!(
            StringRules::try_from_entries(dup_iter),
            Err(crate::error::ConfigError::DuplicateRuleName)
        );
    }

    #[test]
    fn config_and_string_rules_strict_roundtrip_and_map_order_enforcement() {
        let cfg = build_parseltongue_config();

        let mut buf = [0u8; 512];
        let written = cfg.strict_serialize_to_slice(&mut buf).unwrap();
        let decoded = Config::from_strict_serialized_slice(&buf[..written]).unwrap();
        assert_eq!(decoded, cfg);

        // Also test via StrictWriter::buffer + StrictReader::in_memory (no_alloc path).
        let writer = cfg.strict_encode(StrictWriter::buffer::<512>()).unwrap();
        let cursor = writer.unbox().release();
        let pos = usize::try_from(cursor.position()).unwrap();
        assert_eq!(&cursor.into_inner()[..pos], &buf[..written]);
        let mut reader = StrictReader::in_memory::<512>(&buf[..written]);
        assert_eq!(Config::strict_decode(&mut reader).unwrap(), cfg);

        // Verify exact wire-byte equivalence between no_alloc StringRules and Confined<BTreeMap>.
        #[cfg(feature = "alloc")]
        {
            use alloc::collections::BTreeMap;
            use amplify::confined::Confined;

            let bmap: BTreeMap<AsciiName<MAX_RULE_NAME_LEN>, StringConfig> =
                cfg.strings.iter().cloned().collect();
            let confined_bmap =
                Confined::<BTreeMap<_, _>, 0, MAX_STRING_RULES>::try_from(bmap).unwrap();

            let mut rules_wire = [0u8; 256];
            let rules_len = cfg
                .strings
                .strict_serialize_to_slice(&mut rules_wire)
                .unwrap();

            let writer = confined_bmap
                .strict_encode(StrictWriter::buffer::<256>())
                .unwrap();
            let cursor = writer.unbox().release();
            let bmap_len = usize::try_from(cursor.position()).unwrap();
            assert_eq!(&rules_wire[..rules_len], &cursor.into_inner()[..bmap_len]);
        }

        // Verify exact worst-case MaxLen<3895> bound on a maximally populated Config.
        let max_delim = delim_from_str(core::str::from_utf8(&[b'~'; MAX_SENTINEL_BYTES]).unwrap()).unwrap();
        let mut max_rules = StringRules::new();
        for i in 0u8..16 {
            let mut key_bytes = [b'k'; MAX_RULE_NAME_LEN];
            key_bytes[0] = b'a' + i;
            max_rules
                .insert(
                    AsciiName::try_from_bytes(&key_bytes).unwrap(),
                    StringConfig {
                        id: u4::with(i),
                        delim: max_delim.clone(),
                        limit: Limit::MAX,
                        multiline: true,
                        newline_unindent: true,
                        escape: Some(max_delim.clone()),
                    },
                )
                .unwrap();
        }
        let max_cfg = Config {
            name: LangName::try_from_bytes(&[b'L'; 255]).unwrap(),
            version: Version::new(u16::MAX, u16::MAX, u16::MAX),
            whitespace: WhitespaceConfig {
                cr: true,
                lf: true,
                lfcr: true,
                crlf: true,
                tab: TabConfig::new(8, true),
            },
            strings: max_rules,
            comments: CommentsConfig {
                singleline: Some(max_delim.clone()),
                doc_singleline: Some(max_delim.clone()),
                multiline: Some(DelimPair::new(max_delim.clone(), max_delim.clone())),
                doc_multiline: Some(DelimPair::new(max_delim.clone(), max_delim)),
            },
        };
        assert_eq!(max_cfg.strict_serialized_len().unwrap(), 3895);
        let mut max_buf = [0u8; 3895];
        let max_written = max_cfg.strict_serialize_to_slice(&mut max_buf).unwrap();
        assert_eq!(max_written, 3895);
        assert_eq!(
            Config::from_strict_serialized_slice(&max_buf).unwrap(),
            max_cfg
        );

        // Craft wire bytes for StringRules with unsorted keys ("b" then "a") -> BrokenMapOrder,
        // and duplicate keys ("a" then "a") -> RepeatedMapValue.
        let sample_rule = StringConfig {
            id: u4::with(0),
            delim: delim_from_str("'").unwrap(),
            limit: Limit::BITS_8,
            multiline: false,
            newline_unindent: false,
            escape: None,
        };
        let entry_a = (AsciiName::<MAX_RULE_NAME_LEN>::try_from_str("a").unwrap(), sample_rule.clone());
        let entry_b = (AsciiName::<MAX_RULE_NAME_LEN>::try_from_str("b").unwrap(), sample_rule);

        let mut bad_order = [0u8; 64];
        bad_order[0] = 2; // 2 map entries
        let mut off = 1;
        off += entry_b.0.strict_serialize_to_slice(&mut bad_order[off..]).unwrap();
        off += entry_b.1.strict_serialize_to_slice(&mut bad_order[off..]).unwrap();
        off += entry_a.0.strict_serialize_to_slice(&mut bad_order[off..]).unwrap();
        off += entry_a.1.strict_serialize_to_slice(&mut bad_order[off..]).unwrap();
        assert_eq!(
            StringRules::from_strict_serialized_slice(&bad_order[..off]),
            Err(DeserializeError::Decode(DecodeError::BrokenMapOrder))
        );

        let mut dup_key = [0u8; 64];
        dup_key[0] = 2; // 2 map entries with identical key "a"
        let mut off2 = 1;
        off2 += entry_a.0.strict_serialize_to_slice(&mut dup_key[off2..]).unwrap();
        off2 += entry_a.1.strict_serialize_to_slice(&mut dup_key[off2..]).unwrap();
        off2 += entry_a.0.strict_serialize_to_slice(&mut dup_key[off2..]).unwrap();
        off2 += entry_a.1.strict_serialize_to_slice(&mut dup_key[off2..]).unwrap();
        assert_eq!(
            StringRules::from_strict_serialized_slice(&dup_key[..off2]),
            Err(DeserializeError::Decode(DecodeError::RepeatedMapValue))
        );
    }

    #[cfg(feature = "serde")]
    mod serde_tests {
        use serde::de::value::{
            BoolDeserializer, BorrowedStrDeserializer, BytesDeserializer, Error as ValueError,
            I64Deserializer, MapDeserializer, U32Deserializer, U64Deserializer, U8Deserializer,
        };
        use serde::de::IntoDeserializer;
        use serde::{Deserialize, Serialize};

        use super::{build_parseltongue_config, Config, Limit, StringRules};
        #[cfg(feature = "cli")]
        use super::Version;

        #[derive(Copy, Clone)]
        enum FieldVal<'a> {
            U8(u8),
            Str(&'a str),
            Bool(bool),
        }

        impl<'de> serde::Deserializer<'de> for FieldVal<'de> {
            type Error = ValueError;

            fn deserialize_any<V: serde::de::Visitor<'de>>(
                self,
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                match self {
                    Self::U8(v) => U8Deserializer::new(v).deserialize_any(visitor),
                    Self::Str(s) => BorrowedStrDeserializer::new(s).deserialize_any(visitor),
                    Self::Bool(b) => BoolDeserializer::new(b).deserialize_any(visitor),
                }
            }

            fn deserialize_option<V: serde::de::Visitor<'de>>(
                self,
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                visitor.visit_some(self)
            }

            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
                bytes byte_buf unit unit_struct newtype_struct seq tuple
                tuple_struct map struct enum identifier ignored_any
            }
        }

        impl<'de> IntoDeserializer<'de, ValueError> for FieldVal<'de> {
            type Deserializer = Self;

            fn into_deserializer(self) -> Self::Deserializer {
                self
            }
        }

        #[derive(Copy, Clone)]
        struct RuleEntry<'a> {
            id: u8,
            delim: &'a str,
            limit: &'a str,
            multiline: bool,
            escape: Option<&'a str>,
        }

        impl<'de> IntoDeserializer<'de, ValueError> for RuleEntry<'de> {
            type Deserializer =
                MapDeserializer<'de, core::iter::Flatten<core::array::IntoIter<Option<(&'de str, FieldVal<'de>)>, 5>>, ValueError>;

            fn into_deserializer(self) -> Self::Deserializer {
                MapDeserializer::new(
                    [
                        Some(("id", FieldVal::U8(self.id))),
                        Some(("delim", FieldVal::Str(self.delim))),
                        Some(("limit", FieldVal::Str(self.limit))),
                        Some(("multiline", FieldVal::Bool(self.multiline))),
                        self.escape.map(|e| ("escape", FieldVal::Str(e))),
                    ]
                    .into_iter()
                    .flatten(),
                )
            }
        }

        struct U32Capture(Option<u32>);

        impl serde::Serializer for &mut U32Capture {
            type Ok = ();
            type Error = ValueError;
            type SerializeSeq = serde::ser::Impossible<(), ValueError>;
            type SerializeTuple = serde::ser::Impossible<(), ValueError>;
            type SerializeTupleStruct = serde::ser::Impossible<(), ValueError>;
            type SerializeTupleVariant = serde::ser::Impossible<(), ValueError>;
            type SerializeMap = serde::ser::Impossible<(), ValueError>;
            type SerializeStruct = serde::ser::Impossible<(), ValueError>;
            type SerializeStructVariant = serde::ser::Impossible<(), ValueError>;

            fn serialize_u32(self, v: u32) -> Result<(), ValueError> {
                self.0 = Some(v);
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
            fn serialize_str(self, _: &str) -> Result<(), ValueError> {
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
        fn no_alloc_serde_limit_roundtrip_and_rejection() {
            let _ = build_parseltongue_config();

            assert_eq!(
                Limit::deserialize(U32Deserializer::<ValueError>::new(4096))
                    .unwrap()
                    .as_u32(),
                4096
            );
            assert_eq!(
                Limit::deserialize(I64Deserializer::<ValueError>::new(1_048_576)).unwrap(),
                Limit::MAX
            );
            assert_eq!(
                Limit::deserialize(BorrowedStrDeserializer::<ValueError>::new("20bit")).unwrap(),
                Limit::BITS_20
            );
            assert_eq!(
                Limit::deserialize(BytesDeserializer::<ValueError>::new(b"16bit")).unwrap(),
                Limit::BITS_16
            );

            let mut cap = U32Capture(None);
            Limit::BITS_20.serialize(&mut cap).unwrap();
            assert_eq!(cap.0, Some(1_048_575));

            // Rejections across numeric and string deserializers
            assert!(Limit::deserialize(U64Deserializer::<ValueError>::new(0)).is_err());
            assert!(Limit::deserialize(U64Deserializer::<ValueError>::new(1_048_577)).is_err());
            assert!(Limit::deserialize(I64Deserializer::<ValueError>::new(-1)).is_err());
            for bad in ["0", "1048577", "0bit", "21bit", "24bit", "bad"] {
                assert!(
                    Limit::deserialize(BorrowedStrDeserializer::<ValueError>::new(bad)).is_err(),
                    "expected serde rejection for {bad:?}"
                );
            }

            // Ensure Config implements Serialize + Deserialize in pure no_std/no_alloc builds.
            fn assert_serde_bounds<'de, T: Serialize + Deserialize<'de>>() {}
            assert_serde_bounds::<Config>();

            // Exercise StringRules zero-alloc MapDeserializer directly in no_alloc:
            // unsorted keys sort canonically; duplicate keys fail.
            let sample_a = RuleEntry {
                id: 0,
                delim: "'",
                limit: "8bit",
                multiline: false,
                escape: None,
            };
            let sample_b = RuleEntry {
                id: 1,
                delim: "\"",
                limit: "16bit",
                multiline: true,
                escape: Some("\\"),
            };
            let map_de =
                MapDeserializer::<_, ValueError>::new([("zeta", sample_a), ("alpha", sample_b)].into_iter());
            let rules = StringRules::deserialize(map_de).unwrap();
            assert_eq!(rules.len(), 2);
            assert_eq!(rules.get_index(0).unwrap().0.as_str(), "alpha");
            assert_eq!(rules.get_index(1).unwrap().0.as_str(), "zeta");
            assert_eq!(
                rules.get("alpha").unwrap().escape.as_ref().map(|d| d.as_str()),
                Some("\\")
            );
            assert_eq!(rules.get("zeta").unwrap().escape, None);

            let dup_map_de =
                MapDeserializer::<_, ValueError>::new([("dup", sample_a), ("dup", sample_a)].into_iter());
            assert!(StringRules::deserialize(dup_map_de).is_err());

            // 17 distinct rules in MapDeserializer fail without heap allocation.
            let seventeen_keys: [&str; 17] = [
                "r00", "r01", "r02", "r03", "r04", "r05", "r06", "r07", "r08", "r09", "r10",
                "r11", "r12", "r13", "r14", "r15", "r16",
            ];
            let over_map_de = MapDeserializer::<_, ValueError>::new(
                seventeen_keys.into_iter().map(|k| (k, sample_a)),
            );
            assert!(StringRules::deserialize(over_map_de).is_err());
        }

        #[cfg(feature = "cli")]
        #[test]
        fn parseltongue_toml_verbatim_parse_and_serde_strict_roundtrip() {
            use strict_encoding::{StrictDeserialize, StrictSerialize};

            let raw_toml = include_str!("../parseltongue.toml");
            let parsed: Config = toml::from_str(raw_toml).unwrap();
            let programmatic = build_parseltongue_config();

            assert_eq!(parsed, programmatic);
            parsed.validate().unwrap();
            assert_eq!(parsed.name, "ParselTongue");
            assert_eq!(parsed.version, Version::new(1, 0, 0));
            assert_eq!(parsed.strings.get("single").unwrap().limit, Limit::BITS_8);
            assert_eq!(parsed.strings.get("double").unwrap().limit, Limit::BITS_16);
            assert_eq!(parsed.strings.get("tripple").unwrap().limit, Limit::BITS_20);
            assert_eq!(parsed.strings.get("backtick").unwrap().limit, Limit::BITS_8);

            // Round-trip Config -> TOML string -> Config
            let serialized_toml = toml::to_string(&parsed).unwrap();
            let reparsed: Config = toml::from_str(&serialized_toml).unwrap();
            assert_eq!(reparsed, parsed);

            // Strict binary encoding of TOML-parsed and programmatic Config must match byte-for-byte
            let mut b1 = [0u8; 512];
            let mut b2 = [0u8; 512];
            let n1 = parsed.strict_serialize_to_slice(&mut b1).unwrap();
            let n2 = programmatic.strict_serialize_to_slice(&mut b2).unwrap();
            assert_eq!(&b1[..n1], &b2[..n2]);
            assert_eq!(
                Config::from_strict_serialized_slice(&b1[..n1]).unwrap(),
                parsed
            );
        }

        #[cfg(feature = "cli")]
        #[test]
        fn toml_integer_limits_optional_sections_and_rejections() {
            // Minimal config with integer limits, escaped delimiters, crlf = true, no comments
            let custom_toml = r#"
                name = "expr-1.0"
                version = { major = 0, minor = 2, patch = 1 }

                [whitespace]
                crlf = true
                lf = true
                tab = { spaces = 2, join = false }

                [strings]
                raw = { id = 7, delim = "'''", limit = 4096, multiline = true }
                tiny = { id = 0, delim = "\u0022", limit = 100 }
                huge = { id = 15, delim = "«", limit = 1048576, escape = "\\" }
            "#;
            let cfg: Config = toml::from_str(custom_toml).unwrap();
            cfg.validate().unwrap();
            assert!(cfg.whitespace.crlf);
            assert!(!cfg.whitespace.cr);
            assert_eq!(cfg.whitespace.tab.spaces, 2);
            assert!(!cfg.whitespace.tab.join);
            assert_eq!(cfg.strings.get("raw").unwrap().limit.as_u32(), 4096);
            assert_eq!(cfg.strings.get("raw").unwrap().escape, None);
            assert_eq!(cfg.strings.get("tiny").unwrap().delim.as_str(), "\"");
            assert_eq!(cfg.strings.get("tiny").unwrap().limit.as_u32(), 100);
            assert_eq!(cfg.strings.get("huge").unwrap().limit, Limit::MAX);
            assert_eq!(cfg.comments.singleline, None);

            // Re-serialize Config with None option fields (verifies skip_serializing_if = Option::is_none)
            let rt_toml = toml::to_string(&cfg).unwrap();
            let rt_cfg: Config = toml::from_str(&rt_toml).unwrap();
            assert_eq!(rt_cfg, cfg);

            // Empty [strings] and [comments] omitted altogether
            let bare_toml = r#"
                name = "bare"
                version = { major = 1, minor = 0, patch = 0 }
                [whitespace]
                lf = true
            "#;
            let bare: Config = toml::from_str(bare_toml).unwrap();
            assert_eq!(bare.strings, StringRules::new());
            bare.validate().unwrap();

            // Rejections in TOML: "24bit", 0, 1048577, "0bit", "21bit", empty delim, bad rule key, unknown field
            for bad_toml in [
                // 24bit limit rejected
                r#"
                name = "pt"
                version = { major = 1, minor = 0, patch = 0 }
                [whitespace]
                lf = true
                [strings]
                s = { id = 0, delim = "'", limit = "24bit" }
                "#,
                // 0 limit rejected
                r#"
                name = "pt"
                version = { major = 1, minor = 0, patch = 0 }
                [whitespace]
                lf = true
                [strings]
                s = { id = 0, delim = "'", limit = 0 }
                "#,
                // 1048577 limit rejected
                r#"
                name = "pt"
                version = { major = 1, minor = 0, patch = 0 }
                [whitespace]
                lf = true
                [strings]
                s = { id = 0, delim = "'", limit = 1048577 }
                "#,
                // 21bit limit rejected
                r#"
                name = "pt"
                version = { major = 1, minor = 0, patch = 0 }
                [whitespace]
                lf = true
                [strings]
                s = { id = 0, delim = "'", limit = "21bit" }
                "#,
                // Empty delimiter rejected
                r#"
                name = "pt"
                version = { major = 1, minor = 0, patch = 0 }
                [whitespace]
                lf = true
                [strings]
                s = { id = 0, delim = "", limit = "8bit" }
                "#,
                // Rule name containing space rejected
                r#"
                name = "pt"
                version = { major = 1, minor = 0, patch = 0 }
                [whitespace]
                lf = true
                [strings]
                "bad name" = { id = 0, delim = "'", limit = "8bit" }
                "#,
                // Unknown field rejected via deny_unknown_fields
                r#"
                name = "pt"
                version = { major = 1, minor = 0, patch = 0 }
                unknown = true
                [whitespace]
                lf = true
                "#,
                // u4 id > 15 rejected
                r#"
                name = "pt"
                version = { major = 1, minor = 0, patch = 0 }
                [whitespace]
                lf = true
                [strings]
                s = { id = 16, delim = "'", limit = "8bit" }
                "#,
            ] {
                assert!(
                    toml::from_str::<Config>(bad_toml).is_err(),
                    "expected TOML rejection for:\n{bad_toml}"
                );
            }
        }
    }
}
