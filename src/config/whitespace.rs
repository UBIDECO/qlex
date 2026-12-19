//! Tab expansion, accepted line endings and newline reconstruction.

/// Horizontal tab handling configuration (`[whitespace.tab]`).
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct TabConfig {
    /// Number of space columns represented by a single `\t` character.
    pub spaces: u8,
    /// When `true`, `\t` expands into `spaces` `' '` characters and merges with
    /// adjacent spaces into `Whitespace::Spaces`; when `false`, `\t` runs emit
    /// `Whitespace::Tabs`.
    #[cfg_attr(feature = "serde", serde(default))]
    pub join: bool,
}

impl TabConfig {
    /// Constructs a new [`TabConfig`].
    #[inline]
    pub const fn new(spaces: u8, join: bool) -> Self { Self { spaces, join } }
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
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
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
    /// Returns `true` if at least one line-ending sequence (`lf`, `crlf`,
    /// `lfcr`, or `cr`) is enabled.
    #[inline]
    pub const fn has_any_newline(&self) -> bool { self.lf || self.crlf || self.lfcr || self.cr }

    /// Returns the canonical line-ending sequence used when reconstructing
    /// `Whitespace::Newline` tokens during decoding (`"\n"` > `"\r\n"` >
    /// `"\n\r"` > `"\r"`), or `None` if all line endings are disabled.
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
