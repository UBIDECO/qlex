//! Fixed-capacity UTF-8 markers for strings and comments.

use amplify::confined::{self, Confined, HeaplessString, heapless};

/// Maximum length in Unicode scalar values (`char`s) of any configured
/// delimiter, comment marker, escape sequence, or multi-character line ending.
pub const MAX_SENTINEL_CHARS: usize = 16;

/// Maximum UTF-8 byte length of any configured sentinel (`MAX_SENTINEL_CHARS *
/// 4 = 64`).
pub const MAX_SENTINEL_BYTES: usize = 64;

/// Confined non-empty UTF-8 delimiter or comment/escape sentinel (`1..=64`
/// UTF-8 bytes).
pub type Delim = HeaplessString<MAX_SENTINEL_BYTES, 1, MAX_SENTINEL_BYTES, u8>;

/// Constructs a [`Delim`] (`1..=64` UTF-8 bytes) from a `&str` without heap
/// allocation.
///
/// [`Config::validate`](super::Config::validate) also checks the limit of
/// [`MAX_SENTINEL_CHARS`] Unicode scalar values.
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
    let hs = heapless::String::<MAX_SENTINEL_BYTES, u8>::from_utf8(raw)
        .unwrap_or_else(|_| unreachable!());
    Confined::try_from(hs)
}

/// Asymmetric opening/closing delimiter pair (`{ start, end }`) used for
/// multi-line comments.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Display, Getters)]
#[display("{start}...{end}")]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct DelimPair {
    /// Opening delimiter sentinel (`1..=16` chars, `1..=64` UTF-8 bytes).
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_impl::delim"))]
    pub start: Delim,
    /// Closing delimiter sentinel (`1..=16` chars, `1..=64` UTF-8 bytes).
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_impl::delim"))]
    pub end: Delim,
}

impl DelimPair {
    /// Constructs a new [`DelimPair`] from validated [`Delim`] bounds.
    #[inline]
    pub const fn new(start: Delim, end: Delim) -> Self { Self { start, end } }

    /// Constructs a [`DelimPair`] from UTF-8 `&str` slices without heap
    /// allocation.
    pub fn try_from_strs(start: &str, end: &str) -> Result<Self, confined::Error> {
        Ok(Self {
            start: delim_from_str(start)?,
            end: delim_from_str(end)?,
        })
    }
}
