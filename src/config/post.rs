//! Matched bracket presets and second-stage post-processing configuration.

use core::fmt;
use core::iter::FusedIterator;
use core::str::FromStr;

use super::Bound;
use crate::error::UnknownBracket;
use crate::unicode::is_punct_char;

// A barred pair adds the same scalar inside each delimiter, as in (| and |).
// Generate direct character matches for the scanner from the same presets as
// the wire IDs and configuration names.
macro_rules! bracket_presets {
    (@chars $a:literal) => { ($a, None) };
    (@chars $a:literal, $b:literal) => { ($a, Some($b)) };
    ($(
        #[doc = $desc:literal]
        $kind:ident = $id:literal, ($open:literal, $close:literal $(, $bar:literal)?), $name:literal;
    )+) => {
        /// Built-in asymmetric bracket pair with a stable wire ID.
        ///
        /// Displayed as the opening delimiter, or as the closing delimiter
        /// with the alternate flag (`{:#}`).
        #[repr(u8)]
        #[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
        #[derive(StrictEncode, StrictDecode)]
        #[strict_encoding(tags = repr)]
        pub enum BracketKind {
            $(
                #[doc = concat!($desc, " `", $open $(, $bar)?, "` ... `", $($bar,)? $close,
                    "` (`", $name, "`).")]
                $kind = $id,
            )+
        }

        impl BracketKind {
            /// Number of built-in presets.
            pub const COUNT: usize = [$(Self::$kind),+].len();

            /// All presets in wire ID order.
            pub const ALL: [Self; Self::COUNT] = [$(Self::$kind),+];

            /// Canonical opening delimiter.
            pub const fn open_str(self) -> &'static str {
                match self { $(Self::$kind => concat!($open $(, $bar)?),)+ }
            }

            /// Canonical closing delimiter.
            pub const fn close_str(self) -> &'static str {
                match self { $(Self::$kind => concat!($($bar,)? $close),)+ }
            }

            /// The one or two scalars of the opening delimiter.
            pub const fn open_chars(self) -> (char, Option<char>) {
                match self { $(Self::$kind => bracket_presets!(@chars $open $(, $bar)?),)+ }
            }

            /// The one or two scalars of the closing delimiter.
            pub const fn close_chars(self) -> (char, Option<char>) {
                match self { $(Self::$kind => bracket_presets!(@chars $($bar,)? $close),)+ }
            }

            /// Lowercase name of the pair, such as `brackets-bold`.
            pub const fn name(self) -> &'static str {
                match self { $(Self::$kind => $name,)+ }
            }
        }

        /// Parses the opening delimiter or the name of a preset.
        impl FromStr for BracketKind {
            type Err = UnknownBracket;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $(concat!($open $(, $bar)?) | $name => Ok(Self::$kind),)+
                    _ => Err(UnknownBracket),
                }
            }
        }

        impl BracketSet {
            /// Whether `ch` can start an enabled two-character delimiter.
            pub const fn can_start_two_char(self, ch: char) -> bool {
                match ch {
                    $(
                        $( $open | $bar if self.contains(BracketKind::$kind) => true, )?
                    )+
                    _ => false,
                }
            }

            const fn match_open(self, pair: (char, Option<char>)) -> Option<BracketKind> {
                let kind = match pair {
                    $(bracket_presets!(@chars $open $(, $bar)?) => BracketKind::$kind,)+
                    _ => return None,
                };
                if self.contains(kind) { Some(kind) } else { None }
            }

            const fn match_close(self, pair: (char, Option<char>)) -> Option<BracketKind> {
                let kind = match pair {
                    $(bracket_presets!(@chars $($bar,)? $close) => BracketKind::$kind,)+
                    _ => return None,
                };
                if self.contains(kind) { Some(kind) } else { None }
            }
        }
    };
}

// A name is a plural noun for the pair, followed by what tells a variant
// apart. `bold` selects the white or doubled variant.
bracket_presets! {
    /// Standard parentheses
    Paren = 0, ('(', ')'), "parentheses";
    /// Square brackets
    Bracket = 1, ('[', ']'), "brackets";
    /// Curly braces
    Brace = 2, ('{', '}'), "braces";
    /// Less-than and greater-than signs
    Angle = 3, ('<', '>'), "angular";
    /// Barred parentheses
    ParenBar = 4, ('(', ')', '|'), "parentheses-bar";
    /// Barred square brackets
    BracketBar = 5, ('[', ']', '|'), "brackets-bar";
    /// Barred curly braces
    BraceBar = 6, ('{', '}', '|'), "braces-bar";
    /// Barred angle brackets
    AngleBar = 7, ('<', '>', '|'), "angular-bar";
    /// Mathematical ceiling
    Ceil = 8, ('⌈', '⌉'), "ceil";
    /// Mathematical floor
    Floor = 9, ('⌊', '⌋'), "floor";
    /// Upper corners
    UpperCorner = 10, ('⌜', '⌝'), "corners-upper";
    /// Lower corners
    LowerCorner = 11, ('⌞', '⌟'), "corners-lower";
    /// Mathematical white square brackets
    WhiteBracket = 12, ('⟦', '⟧'), "brackets-bold";
    /// Mathematical angle brackets
    MathAngle = 13, ('⟨', '⟩'), "angles";
    /// Mathematical double angle brackets
    DoubleAngle = 14, ('⟪', '⟫'), "angles-bold";
    /// Mathematical white tortoise shell brackets
    WhiteTortoise = 15, ('⟬', '⟭'), "tortoise-bold";
    /// Mathematical flattened parentheses
    Group = 16, ('⟮', '⟯'), "group";
    /// Mathematical S-shaped bag delimiters
    Bag = 17, ('⟅', '⟆'), "bag";
    /// Light tortoise shell brackets
    LightTortoise = 18, ('❲', '❳'), "tortoise";
    /// White curly brackets
    WhiteBrace = 19, ('⦃', '⦄'), "braces-bold";
    /// White parentheses
    WhiteParen = 20, ('⦅', '⦆'), "parentheses-bold";
    /// Z notation relational image brackets
    ZImage = 21, ('⦇', '⦈'), "image";
    /// Z notation binding brackets
    ZBinding = 22, ('⦉', '⦊'), "binding";
    /// Square brackets with underbar
    UnderbarBracket = 23, ('⦋', '⦌'), "brackets-underbar";
    /// Angle brackets with dot
    DotAngle = 24, ('⦑', '⦒'), "angles-dot";
    /// Black tortoise shell brackets
    BlackTortoise = 25, ('⦗', '⦘'), "tortoise-black";
    /// Curved angle brackets
    CurvyAngle = 26, ('⧼', '⧽'), "angles-curvy";
    /// Double angle quotation marks
    Guillemet = 27, ('«', '»'), "guillemets";
}

impl BracketKind {
    /// Converts a raw `u8` wire discriminant (`0..=27`) into [`BracketKind`].
    #[inline]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        if (raw as usize) < Self::COUNT {
            Some(Self::ALL[raw as usize])
        } else {
            None
        }
    }

    /// Returns the `u8` wire discriminant (`0..=27`) of this bracket kind.
    #[inline]
    pub const fn as_u8(self) -> u8 { self as u8 }
}

// The delimiters come from `concat!`, which a derive attribute can't expand.
impl fmt::Display for BracketKind {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if f.alternate() {
            self.close_str()
        } else {
            self.open_str()
        })
    }
}

// Compile-time invariants over all 28 built-in `BracketKind` presets:
// 1. Discriminants are contiguous `0..28` and fit inside `BracketSet(u32)`.
// 2. Every scalar in every opening and closing delimiter satisfies
//    `is_punct_char`.
// 3. No symmetric brackets (`open != close`) and no repeated same-char 2-char
//    delimiters (`c0 != c1`).
// 4. All openers and closers across all presets are pairwise distinct.
const _: () = {
    const fn same_pair(a: (char, Option<char>), b: (char, Option<char>)) -> bool {
        if a.0 != b.0 {
            return false;
        }
        match (a.1, b.1) {
            (None, None) => true,
            (Some(x), Some(y)) => x == y,
            _ => false,
        }
    }

    assert!(BracketKind::COUNT <= 32, "BracketKind count exceeds u32 bitmask");
    let mut i = 0;
    while i < BracketKind::COUNT {
        let kind = BracketKind::ALL[i];
        assert!(kind as usize == i, "BracketKind::ALL index mismatch");

        let open = kind.open_chars();
        let close = kind.close_chars();
        assert!(is_punct_char(open.0), "open char 0 must be punct");
        if let Some(c1) = open.1 {
            assert!(is_punct_char(c1), "open char 1 must be punct");
            assert!(open.0 != c1, "repeated same-char opening delimiter is disallowed");
        }
        assert!(is_punct_char(close.0), "close char 0 must be punct");
        if let Some(c1) = close.1 {
            assert!(is_punct_char(c1), "close char 1 must be punct");
            assert!(close.0 != c1, "repeated same-char closing delimiter is disallowed");
        }
        assert!(!same_pair(open, close), "symmetric bracket delimiter is disallowed");

        let mut j = i + 1;
        while j < BracketKind::COUNT {
            let other = BracketKind::ALL[j];
            assert!(
                !same_pair(open, other.open_chars()),
                "duplicate opening delimiter across BracketKind presets"
            );
            assert!(
                !same_pair(close, other.close_chars()),
                "duplicate closing delimiter across BracketKind presets"
            );
            assert!(
                !same_pair(open, other.close_chars()),
                "opening delimiter collides with another preset's closing delimiter"
            );
            assert!(
                !same_pair(close, other.open_chars()),
                "closing delimiter collides with another preset's opening delimiter"
            );
            j += 1;
        }
        i += 1;
    }
};

/// Bitmask set of enabled [`BracketKind`] presets (`O(1)` lookup, zero
/// allocation).
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct BracketSet(u32);

impl BracketSet {
    /// Empty bracket set (no matched brackets active).
    pub const EMPTY: Self = Self(0);

    /// Standard single-character ASCII brackets: `()`, `[]`, `{}`.
    pub const STANDARD: Self = Self::EMPTY
        .with(BracketKind::Paren)
        .with(BracketKind::Bracket)
        .with(BracketKind::Brace);

    /// All 28 built-in asymmetric bracket presets.
    pub const ALL: Self = Self((1u32 << BracketKind::COUNT) - 1);

    /// Constructs an empty [`BracketSet`].
    #[inline]
    pub const fn new() -> Self { Self::EMPTY }

    /// Constructs a [`BracketSet`] from raw bitmask bits if no reserved high
    /// bits are set.
    #[inline]
    pub const fn from_bits(bits: u32) -> Option<Self> {
        if (bits & !Self::ALL.0) == 0 {
            Some(Self(bits))
        } else {
            None
        }
    }

    /// Returns the raw `u32` bitmask.
    #[inline]
    pub const fn bits(self) -> u32 { self.0 }

    /// Returns `true` if no bracket presets are enabled.
    #[inline]
    pub const fn is_empty(self) -> bool { self.0 == 0 }

    /// Returns the number of enabled bracket presets (`0..=28`).
    #[inline]
    pub const fn len(self) -> usize { self.0.count_ones() as usize }

    /// Returns `true` if `kind` is enabled in this set.
    #[inline]
    pub const fn contains(self, kind: BracketKind) -> bool {
        (self.0 & (1u32 << (kind as u8))) != 0
    }

    /// Returns a copy of `self` with `kind` enabled.
    #[inline]
    pub const fn with(self, kind: BracketKind) -> Self { Self(self.0 | (1u32 << (kind as u8))) }

    /// Returns a copy of `self` with `kind` disabled.
    #[inline]
    pub const fn without(self, kind: BracketKind) -> Self { Self(self.0 & !(1u32 << (kind as u8))) }

    /// Enables `kind`, returning `true` if `kind` was newly added or `false` if
    /// already present.
    #[inline]
    pub fn insert(&mut self, kind: BracketKind) -> bool {
        let mask = 1u32 << (kind as u8);
        let was_present = (self.0 & mask) != 0;
        self.0 |= mask;
        !was_present
    }

    /// Disables `kind`, returning `true` if `kind` was present.
    #[inline]
    pub fn remove(&mut self, kind: BracketKind) -> bool {
        let mask = 1u32 << (kind as u8);
        let was_present = (self.0 & mask) != 0;
        self.0 &= !mask;
        was_present
    }

    /// Iterates over enabled [`BracketKind`] presets in ascending discriminant
    /// order.
    #[inline]
    pub const fn iter(self) -> BracketSetIter { BracketSetIter(self.0) }

    /// Matches an enabled single-character opener.
    #[inline]
    pub const fn match_open_1(self, ch: char) -> Option<BracketKind> { self.match_open((ch, None)) }

    /// Matches an enabled single-character closer.
    #[inline]
    pub const fn match_close_1(self, ch: char) -> Option<BracketKind> {
        self.match_close((ch, None))
    }

    /// Matches an enabled two-character opener.
    #[inline]
    pub const fn match_open_2(self, c0: char, c1: char) -> Option<BracketKind> {
        self.match_open((c0, Some(c1)))
    }

    /// Matches an enabled two-character closer.
    #[inline]
    pub const fn match_close_2(self, c0: char, c1: char) -> Option<BracketKind> {
        self.match_close((c0, Some(c1)))
    }
}

impl FromIterator<BracketKind> for BracketSet {
    fn from_iter<T: IntoIterator<Item = BracketKind>>(iter: T) -> Self {
        let mut set = Self::EMPTY;
        for kind in iter {
            set.insert(kind);
        }
        set
    }
}

impl IntoIterator for BracketSet {
    type Item = BracketKind;
    type IntoIter = BracketSetIter;

    #[inline]
    fn into_iter(self) -> Self::IntoIter { self.iter() }
}

/// Zero-allocation iterator over enabled [`BracketKind`] variants in a
/// [`BracketSet`].
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub struct BracketSetIter(u32);

impl Iterator for BracketSetIter {
    type Item = BracketKind;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.0 == 0 {
            return None;
        }
        let bit = self.0.trailing_zeros() as u8;
        self.0 &= self.0 - 1;
        BracketKind::from_u8(bit)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = self.0.count_ones() as usize;
        (rem, Some(rem))
    }
}

impl ExactSizeIterator for BracketSetIter {}
impl FusedIterator for BracketSetIter {}

/// Bound on simultaneously open brackets (`1..=65_535`), written as a number
/// or as a bit width from `"1bit"` to `"16bit"`.
pub type DepthLimit = Bound<{ u16::MAX as u32 }>;

impl DepthLimit {
    /// Returns the limit as a `u16`.
    #[inline]
    pub const fn as_u16(self) -> u16 { self.as_u32() as u16 }
}

amplify::stringly::impl_try_from_stringly_standard!(DepthLimit);
amplify::stringly::impl_into_stringly_standard!(DepthLimit);

/// Second-stage bracket matching and indentation post-processing configuration
/// (`[post-process]`).
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields, rename_all = "kebab-case"))]
pub struct PostProcessConfig {
    /// Active matched bracket presets.
    pub brackets: BracketSet,
    /// Maximum number of simultaneously open brackets (defaults to `"16bit"`,
    /// which is 65,535).
    pub max_bracket_depth: DepthLimit,
    /// Emit zero-width `LogicalNewline`, `Indent`, and `Dedent` layout tokens
    /// before preserved `Whitespace` tokens.
    pub indent: bool,
    /// Suppress `LogicalNewline`, `Indent`, and `Dedent` across any line break
    /// where either side ends/starts with a punctuation or bracket token.
    pub punct_continuation: bool,
}

impl PostProcessConfig {
    /// Constructs the default inactive [`PostProcessConfig`] with the largest
    /// bracket depth.
    #[inline]
    pub const fn new() -> Self {
        Self {
            brackets: BracketSet::EMPTY,
            max_bracket_depth: DepthLimit::MAX,
            indent: false,
            punct_continuation: false,
        }
    }
}

impl Default for PostProcessConfig {
    #[inline]
    fn default() -> Self { Self::new() }
}
