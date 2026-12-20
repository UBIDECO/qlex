//! `no_std` / `no_alloc` configuration validator, `[Option<u4>; 16]` string-rule index builder,
//! and longest-first `N`-character sentinel table compiler.

use core::str::FromStr;

use amplify::confined::{Confined, HeaplessVec, heapless};
use amplify::num::u4;

use crate::config::{
    Config, Limit, StringConfig, MAX_COMMENT_RULES, MAX_RULE_NAME_LEN, MAX_SENTINEL_CHARS,
    MAX_STRING_RULES,
};
use crate::error::ConfigError;
use crate::header::AsciiName;
use crate::token::{Comment, Text, Token};

/// Maximum number of top-level sentinels (`' '`, `'\t'`, up to 4 newlines, up to 16 string
/// delimiters, and up to 16 comment opening markers = `38`).
pub const MAX_TOP_SENTINELS: usize = 2 + 4 + MAX_STRING_RULES + 4 * MAX_COMMENT_RULES;

/// Pre-decoded fixed-capacity Unicode scalar pattern (`1..=16` `char`s, `1..=64` UTF-8 bytes)
/// used for zero-allocation lookahead matching.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct CharPattern {
    chars: [char; MAX_SENTINEL_CHARS],
    char_len: u8,
    byte_len: u8,
}

/// Validates and compiles a non-empty UTF-8 sentinel string (`1..=MAX_SENTINEL_CHARS` Unicode
/// scalar values) into a [`CharPattern`].
impl FromStr for CharPattern {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.is_empty() {
            return Err(ConfigError::EmptySentinel);
        }
        let mut chars = ['\0'; MAX_SENTINEL_CHARS];
        let mut count = 0usize;
        for ch in s.chars() {
            if count < MAX_SENTINEL_CHARS {
                chars[count] = ch;
            }
            count += 1;
        }
        if count > MAX_SENTINEL_CHARS {
            return Err(ConfigError::SentinelTooLong {
                chars: count,
                max_chars: MAX_SENTINEL_CHARS,
            });
        }
        Ok(Self {
            chars,
            char_len: count as u8,
            byte_len: s.len() as u8,
        })
    }

}

impl CharPattern {
    #[inline]
    const fn from_ascii_1(ch: char) -> Self {
        let mut chars = ['\0'; MAX_SENTINEL_CHARS];
        chars[0] = ch;
        Self {
            chars,
            char_len: 1,
            byte_len: 1,
        }
    }

    #[inline]
    const fn from_ascii_2(c0: char, c1: char) -> Self {
        let mut chars = ['\0'; MAX_SENTINEL_CHARS];
        chars[0] = c0;
        chars[1] = c1;
        Self {
            chars,
            char_len: 2,
            byte_len: 2,
        }
    }

    /// Returns the pattern length in Unicode scalar values (`1..=16`).
    #[inline]
    pub const fn char_len(&self) -> usize {
        self.char_len as usize
    }

    /// Returns the pattern length in UTF-8 bytes (`1..=64`).
    #[inline]
    pub const fn byte_len(&self) -> usize {
        self.byte_len as usize
    }

    /// Returns the active Unicode scalar slice (`1..=16` `char`s).
    #[inline]
    pub fn chars(&self) -> &[char] {
        &self.chars[..self.char_len as usize]
    }

    /// Returns `true` if `window` starts with this exact character sequence.
    #[inline]
    pub fn matches_prefix(&self, window: &[char]) -> bool {
        let len = self.char_len as usize;
        window.len() >= len && window[..len] == self.chars[..len]
    }
}

/// Semantic classification of a top-level lexical sentinel.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug)]
pub enum SentinelKind {
    /// ASCII space `' '` (`0x20`).
    Space,
    /// Horizontal tab `'\t'` (`0x09`).
    Tab,
    /// Enabled line-ending sequence (`"\n"`, `"\r"`, `"\n\r"`, or `"\r\n"`).
    Newline,
    /// Opening delimiter of a configured string rule.
    String {
        /// 4-bit string subtype identifier (`0..=15`) written on the wire.
        ty: u4,
        /// 0-based index (`0..=15`) into `Config::strings` sorted slice.
        rule_index: u4,
    },
    /// Opening marker of a single-line, multi-line, or documentation comment.
    Comment(Comment),
}

/// A compiled top-level sentinel pairing a [`CharPattern`] with its [`SentinelKind`].
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, Getters)]
pub struct Sentinel {
    /// Compiled character pattern of this sentinel.
    pattern: CharPattern,
    /// Semantic classification of this sentinel.
    #[getter(as_copy)]
    kind: SentinelKind,
}

impl Sentinel {
    /// Returns the sentinel length in Unicode scalar values (`1..=16`).
    #[inline]
    pub const fn char_len(&self) -> usize {
        self.pattern.char_len()
    }

    /// Returns the sentinel length in UTF-8 bytes (`1..=64`).
    #[inline]
    pub const fn byte_len(&self) -> usize {
        self.pattern.byte_len()
    }

    /// Returns the Unicode scalar slice of this sentinel.
    #[inline]
    pub fn chars(&self) -> &[char] {
        self.pattern.chars()
    }

    /// Returns `true` if `window` starts with this sentinel.
    #[inline]
    pub fn matches_prefix(&self, window: &[char]) -> bool {
        self.pattern.matches_prefix(window)
    }
}

/// Validated, self-contained `no_alloc` lookup table of sorted sentinels, `N`-character lookahead
/// window size, and `[Option<u4>; 16]` rule-ID mappings derived from [`Config`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SentinelTable {
    sentinels: HeaplessVec<Sentinel, MAX_TOP_SENTINELS, 2, MAX_TOP_SENTINELS, u8>,
    newlines: HeaplessVec<CharPattern, 4, 0, 4, u8>,
    strings_by_id: [Option<u4>; MAX_STRING_RULES],
    string_delims: [Option<CharPattern>; MAX_STRING_RULES],
    string_escapes: [Option<CharPattern>; MAX_STRING_RULES],
    comment_ends: [Option<CharPattern>; 4 * MAX_COMMENT_RULES],
    fallback: [Option<(usize, bool)>; MAX_STRING_RULES],
    lookahead_chars: usize,
}

impl SentinelTable {
    /// Validates `config` and compiles its [`SentinelTable`] without heap allocation.
    pub fn compile(config: &Config) -> Result<Self, ConfigError> {
        let any_unindent = config.strings.iter().any(|(_, r)| r.newline_unindent);
        let needs_newlines = any_unindent || config.post_process.indent;
        if needs_newlines && !config.whitespace.has_any_newline() {
            return Err(ConfigError::NoNewlineEnabled);
        }
        if config.whitespace.tab.spaces == 0 && (config.whitespace.tab.join || needs_newlines) {
            return Err(ConfigError::ZeroTabSpaces);
        }

        let mut raw_sentinels = heapless::Vec::<Sentinel, MAX_TOP_SENTINELS, u8>::new();
        let mut raw_newlines = heapless::Vec::<CharPattern, 4, u8>::new();
        let mut max_chars: usize = 1;

        let mut push_top =
            |pattern: CharPattern, kind: SentinelKind, max_c: &mut usize| -> Result<(), ConfigError> {
                if raw_sentinels.iter().any(|existing| existing.pattern == pattern) {
                    return Err(ConfigError::DuplicateSentinel);
                }
                if pattern.char_len() > *max_c {
                    *max_c = pattern.char_len();
                }
                raw_sentinels
                    .push(Sentinel { pattern, kind })
                    .map_err(|_| ConfigError::Confinement(amplify::confined::Error::CapacityExceeded {
                        len: MAX_TOP_SENTINELS,
                    }))
            };

        // Horizontal whitespace sentinels (' ' and '\t') are always active.
        push_top(CharPattern::from_ascii_1(' '), SentinelKind::Space, &mut max_chars)?;
        push_top(CharPattern::from_ascii_1('\t'), SentinelKind::Tab, &mut max_chars)?;

        // Enabled line-ending sentinels.
        if config.whitespace.lfcr {
            let pat = CharPattern::from_ascii_2('\n', '\r');
            push_top(pat, SentinelKind::Newline, &mut max_chars)?;
            let _ = raw_newlines.push(pat);
        }
        if config.whitespace.crlf {
            let pat = CharPattern::from_ascii_2('\r', '\n');
            push_top(pat, SentinelKind::Newline, &mut max_chars)?;
            let _ = raw_newlines.push(pat);
        }
        if config.whitespace.lf {
            let pat = CharPattern::from_ascii_1('\n');
            push_top(pat, SentinelKind::Newline, &mut max_chars)?;
            let _ = raw_newlines.push(pat);
        }
        if config.whitespace.cr {
            let pat = CharPattern::from_ascii_1('\r');
            push_top(pat, SentinelKind::Newline, &mut max_chars)?;
            let _ = raw_newlines.push(pat);
        }

        // String rules: build [Option<u4>; 16] ID -> sorted-slice-index table, validate unique IDs,
        // unique opening delimiters, and escape != delim within each rule.
        let mut strings_by_id: [Option<u4>; MAX_STRING_RULES] = [None; MAX_STRING_RULES];
        let mut string_delims: [Option<CharPattern>; MAX_STRING_RULES] = [None; MAX_STRING_RULES];
        let mut string_escapes: [Option<CharPattern>; MAX_STRING_RULES] = [None; MAX_STRING_RULES];

        let mut fallback = [None; MAX_STRING_RULES];
        for (idx, (_name, rule)) in config.strings.as_slice().iter().enumerate() {
            if let Some(bound) = rule.max_len {
                bound.validate()?;
            }
            let slot = rule.id.to_u8() as usize;
            if strings_by_id[slot].is_some() {
                return Err(ConfigError::DuplicateStringId { id: rule.id });
            }
            let rule_index = u4::with(idx as u8);
            strings_by_id[slot] = Some(rule_index);

            let delim_pat: CharPattern = rule.delim.parse()?;
            if let Some(esc) = &rule.escape {
                let esc_pat: CharPattern = esc.parse()?;
                if esc_pat == delim_pat {
                    return Err(ConfigError::DuplicateSentinel);
                }
                if esc_pat.char_len() > max_chars {
                    max_chars = esc_pat.char_len();
                }
                string_escapes[slot] = Some(esc_pat);
            }
            if let Some(bound) = rule.max_len.filter(|bound| !bound.error) {
                fallback[slot] = Some((bound.chars, rule.multiline));
                // Each logical character may include an entire escape prefix.
                // At the closing position a longer escape can still win.
                let esc = string_escapes[slot].as_ref().map_or(0, CharPattern::char_len);
                let delim = delim_pat.char_len();
                let probe = delim + bound.chars * (esc + 1) + delim.max(esc).max(2);
                max_chars = max_chars.max(probe);
            }
            string_delims[slot] = Some(delim_pat);
            push_top(
                delim_pat,
                SentinelKind::String {
                    ty: rule.id,
                    rule_index,
                },
                &mut max_chars,
            )?;
        }

        // Preserve the original list index when sorting overlapping openers.
        let mut comment_ends = [None; 4 * MAX_COMMENT_RULES];
        for (comment, start, end) in config.comments.iter() {
            let start: CharPattern = start.parse()?;
            push_top(start, SentinelKind::Comment(comment), &mut max_chars)?;
            if let Some(end) = end {
                let end: CharPattern = end.parse()?;
                max_chars = max_chars.max(end.char_len());
                comment_ends[comment.subtype_nibble() as usize] = Some(end);
            }
        }

        // Sort top-level sentinels and newline patterns longest-first so prefix overlaps
        // (`"""` vs `"`, `---` vs `--`, `{--` vs `{-`, `\n\r` vs `\n`) resolve deterministically.
        raw_sentinels.as_mut_slice().sort_unstable_by(|a, b| {
            b.char_len()
                .cmp(&a.char_len())
                .then_with(|| a.chars().cmp(b.chars()))
        });
        raw_newlines.as_mut_slice().sort_unstable_by(|a, b| {
            b.char_len()
                .cmp(&a.char_len())
                .then_with(|| a.chars().cmp(b.chars()))
        });

        Ok(Self {
            sentinels: Confined::try_from(raw_sentinels)?,
            newlines: Confined::try_from(raw_newlines)?,
            strings_by_id,
            string_delims,
            string_escapes,
            comment_ends,
            fallback,
            lookahead_chars: max_chars,
        })
    }

    /// Returns the required lookahead window `N` in Unicode scalars, including fallback probes.
    #[inline]
    pub const fn lookahead_chars(&self) -> usize {
        self.lookahead_chars
    }

    /// Returns the `u4` rule-ID -> `Config::strings` sorted-slice index map (`[Option<u4>; 16]`).
    #[inline]
    pub const fn strings_by_id(&self) -> &[Option<u4>; MAX_STRING_RULES] {
        &self.strings_by_id
    }

    /// Resolves a 4-bit string subtype `ty` to its `(name, StringConfig)` entry in `config` in
    /// `O(1)` time without borrowed lifetime storage.
    #[inline]
    pub fn rule_for_id<'a>(
        &self,
        config: &'a Config,
        ty: u4,
    ) -> Option<&'a (AsciiName<MAX_RULE_NAME_LEN>, StringConfig)> {
        let idx = self.strings_by_id[ty.to_u8() as usize]?;
        config.strings.get_index(idx.to_u8() as usize)
    }

    /// Pairs `bytes` with the limit of the text which follows `token` in a stream. Punctuation
    /// and whitespace have no text.
    pub(crate) fn text<'a>(
        &self,
        config: &Config,
        token: Token,
        bytes: &'a [u8],
    ) -> Option<Text<'a>> {
        let limit = match token {
            Token::Punct(_) | Token::Whitespace(_) => return None,
            Token::Ident => Limit::BITS_8,
            Token::Comment(_) => Limit::MAX,
            Token::String { ty } => self.rule_for_id(config, ty)?.1.limit,
        };
        Some(Text { limit, bytes })
    }

    /// Returns the compiled top-level sentinels sorted longest-first.
    #[inline]
    pub fn sentinels(&self) -> &[Sentinel] {
        self.sentinels.as_slice()
    }

    /// Returns the compiled enabled newline patterns sorted longest-first.
    #[inline]
    pub fn newlines(&self) -> &[CharPattern] {
        self.newlines.as_slice()
    }

    /// Matches `window` against the longest configured top-level sentinel, if any.
    #[inline]
    pub fn match_sentinel(&self, window: &[char]) -> Option<&Sentinel> {
        self.sentinels
            .as_slice()
            .iter()
            .find(|sentinel| {
                if !sentinel.matches_prefix(window) {
                    return false;
                }
                if let SentinelKind::String { ty, .. } = sentinel.kind() &&
                    let Some((max, multiline)) = self.fallback[ty.to_u8() as usize]
                {
                    return self.closes_within(ty, &window[sentinel.char_len()..], max, multiline);
                }
                true
            })
    }

    /// Decide before consuming the opener. Failed probes leave the input available
    /// for shorter sentinels or the surrounding punctuation/identifier run.
    fn closes_within(&self, ty: u4, mut rest: &[char], mut left: usize, multiline: bool) -> bool {
        let delim = self.string_delim(ty).unwrap();
        while !rest.is_empty() {
            if let Some(esc) = self.match_escape(ty, rest) {
                rest = &rest[esc.char_len()..];
                if rest.is_empty() || (!multiline && self.match_newline(rest).is_some()) {
                    return false;
                }
            } else if delim.matches_prefix(rest) {
                return true;
            } else if let Some(nl) = self.match_newline(rest) {
                if !multiline || nl.char_len() > left {
                    return false;
                }
                left -= nl.char_len();
                rest = &rest[nl.char_len()..];
                continue;
            }
            if left == 0 {
                return false;
            }
            left -= 1;
            rest = &rest[1..];
        }
        false
    }

    /// When both an escape and a closing delimiter match, the longer one wins.
    pub(crate) fn match_escape(&self, ty: u4, window: &[char]) -> Option<&CharPattern> {
        let esc = self.string_escape(ty)?;
        let delim = self.string_delim(ty)?;
        (esc.matches_prefix(window) &&
            (esc.char_len() >= delim.char_len() || !delim.matches_prefix(window)))
            .then_some(esc)
    }

    /// Matches `window` against the longest enabled line-ending sequence, if any.
    #[inline]
    pub fn match_newline(&self, window: &[char]) -> Option<&CharPattern> {
        self.newlines
            .as_slice()
            .iter()
            .find(|nl| nl.matches_prefix(window))
    }

    /// Returns the precompiled delimiter pattern for string subtype `ty`.
    #[inline]
    pub const fn string_delim(&self, ty: u4) -> Option<&CharPattern> {
        self.string_delims[ty.to_u8() as usize].as_ref()
    }

    /// Returns the precompiled escape pattern for string subtype `ty`, if configured.
    #[inline]
    pub const fn string_escape(&self, ty: u4) -> Option<&CharPattern> {
        self.string_escapes[ty.to_u8() as usize].as_ref()
    }

    /// Returns the precompiled closing delimiter pattern for a multi-line comment subtype.
    #[inline]
    pub const fn comment_end(&self, kind: Comment) -> Option<&CharPattern> {
        self.comment_ends[kind.subtype_nibble() as usize].as_ref()
    }
}

/// Validates `config` and returns its `[Option<u4>; 16]` string rule-ID index table.
#[inline]
pub fn compile_string_index(
    config: &Config,
) -> Result<[Option<u4>; MAX_STRING_RULES], ConfigError> {
    SentinelTable::compile(config).map(|table| table.strings_by_id)
}

#[cfg(test)]
mod tests {
    use amplify::num::{u2, u4};

    use super::{compile_string_index, CharPattern, SentinelKind, SentinelTable};
    use crate::config::{
        delim_from_str, CommentsConfig, Config, DelimPair, Limit, StringConfig, StringRules,
        TabConfig, WhitespaceConfig, MAX_SENTINEL_CHARS,
    };
    use crate::error::ConfigError;
    use crate::header::{AsciiName, LangName, Version};
    use crate::test_support::build_parseltongue_config;
    use crate::token::Comment;

    #[test]
    fn parseltongue_sentinel_compilation_sorting_and_prefix_matching() {
        let cfg = build_parseltongue_config();
        let table = SentinelTable::compile(&cfg).unwrap();

        // Longest sentinels in ParselTongue are `"""`, `---`, `{--`, and `--}` -> 3 chars.
        assert_eq!(table.lookahead_chars(), 3);

        // Verify [Option<u4>; 16] index maps IDs 0..=3 to sorted keys ["backtick", "double", "single", "tripple"].
        assert_eq!(
            table.rule_for_id(&cfg, u4::with(0)).unwrap().0.as_str(),
            "single"
        );
        assert_eq!(
            table.rule_for_id(&cfg, u4::with(1)).unwrap().0.as_str(),
            "double"
        );
        assert_eq!(
            table.rule_for_id(&cfg, u4::with(2)).unwrap().0.as_str(),
            "tripple"
        );
        assert_eq!(
            table.rule_for_id(&cfg, u4::with(3)).unwrap().0.as_str(),
            "backtick"
        );
        for unused in 4u8..=15 {
            assert_eq!(table.strings_by_id()[unused as usize], None);
            assert!(table.rule_for_id(&cfg, u4::with(unused)).is_none());
        }
        assert_eq!(&compile_string_index(&cfg).unwrap(), table.strings_by_id());

        // Verify strict non-increasing char_len order across the entire sentinel table.
        for pair in table.sentinels().windows(2) {
            assert!(
                pair[0].char_len() >= pair[1].char_len(),
                "sentinels not sorted longest-first: {:?} before {:?}",
                pair[0],
                pair[1]
            );
        }

        // Prefix overlap resolution: `"""` vs `"`
        let m_triple = table.match_sentinel(&['"', '"', '"']).unwrap();
        assert_eq!(m_triple.char_len(), 3);
        assert_eq!(m_triple.pattern().chars(), &['"', '"', '"']);
        assert!(matches!(
            m_triple.kind(),
            SentinelKind::String { ty, .. } if ty == u4::with(2)
        ));

        let m_double = table.match_sentinel(&['"', '"', 'x']).unwrap();
        assert_eq!(m_double.char_len(), 1);
        assert!(matches!(
            m_double.kind(),
            SentinelKind::String { ty, .. } if ty == u4::with(1)
        ));

        // Prefix overlap resolution: `---` vs `--` vs `-`
        let m_doc_line = table.match_sentinel(&['-', '-', '-']).unwrap();
        assert_eq!(m_doc_line.char_len(), 3);
        assert_eq!(
            m_doc_line.kind(),
            SentinelKind::Comment(Comment::DocSingleLine(u2::ZERO))
        );

        let m_line = table.match_sentinel(&['-', '-', 'x']).unwrap();
        assert_eq!(m_line.char_len(), 2);
        assert_eq!(m_line.kind(), SentinelKind::Comment(Comment::SingleLine(u2::ZERO)));
        assert!(table.match_sentinel(&['-', 'x', 'y']).is_none());

        // Prefix overlap resolution: `{--` vs `{-`
        let m_doc_block = table.match_sentinel(&['{', '-', '-']).unwrap();
        assert_eq!(m_doc_block.char_len(), 3);
        assert_eq!(
            m_doc_block.kind(),
            SentinelKind::Comment(Comment::DocMultiLine(u2::ZERO))
        );

        let m_block = table.match_sentinel(&['{', '-', 'x']).unwrap();
        assert_eq!(m_block.char_len(), 2);
        assert_eq!(m_block.kind(), SentinelKind::Comment(Comment::MultiLine(u2::ZERO)));

        // Prefix overlap resolution: `\n\r` vs `\n` vs `\r`
        let m_lfcr = table.match_sentinel(&['\n', '\r', 'a']).unwrap();
        assert_eq!(m_lfcr.kind(), SentinelKind::Newline);
        assert_eq!(m_lfcr.char_len(), 2);
        assert_eq!(table.match_newline(&['\n', '\r', 'a']).unwrap().char_len(), 2);

        let m_lf = table.match_sentinel(&['\n', 'a']).unwrap();
        assert_eq!(m_lf.kind(), SentinelKind::Newline);
        assert_eq!(m_lf.char_len(), 1);
        assert_eq!(table.match_newline(&['\n', 'a']).unwrap().char_len(), 1);

        // Precompiled string delims/escapes and comment ends
        assert_eq!(
            table.string_delim(u4::with(2)).unwrap().chars(),
            &['"', '"', '"']
        );
        assert_eq!(table.string_escape(u4::with(2)).unwrap().chars(), &['\\']);
        assert_eq!(
            table.comment_end(Comment::MultiLine(u2::ZERO)).unwrap().chars(),
            &['-', '}']
        );
        assert_eq!(
            table.comment_end(Comment::DocMultiLine(u2::ZERO)).unwrap().chars(),
            &['-', '-', '}']
        );
        assert!(table.comment_end(Comment::SingleLine(u2::ZERO)).is_none());
    }

    #[test]
    fn unicode_16_char_64_byte_sentinel_and_shared_comment_end_allowed() {
        // 16 4-byte emoji characters = 16 chars and 64 UTF-8 bytes (exact max bound).
        let sixteen_crabs = "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀";
        assert_eq!(sixteen_crabs.chars().count(), MAX_SENTINEL_CHARS);
        assert_eq!(sixteen_crabs.len(), 64);

        let mut strings = StringRules::new();
        strings
            .insert(
                AsciiName::try_from_str("crab").unwrap(),
                StringConfig {
                    max_len: None,
                    id: u4::with(5),
                    delim: delim_from_str(sixteen_crabs).unwrap(),
                    limit: Limit::try_from_u32(1024).unwrap(),
                    multiline: true,
                    newline_unindent: false,
                    escape: None,
                },
            )
            .unwrap();

        // C/Rust-style `/* ... */` and `/** ... */` sharing closing `*/` must succeed.
        let cfg = Config {
            name: LangName::try_from_str("c-like").unwrap(),
            version: Version::new(1, 0, 0),
            whitespace: WhitespaceConfig::default(),
            strings,
            comments: CommentsConfig {
                singleline: delim_from_str("//").unwrap().into(),
                doc_singleline: delim_from_str("///").unwrap().into(),
                multiline: DelimPair::try_from_strs("/*", "*/").unwrap().into(),
                doc_multiline: DelimPair::try_from_strs("/**", "*/").unwrap().into(),
            },
            post_process: Default::default(),
        };
        let table = SentinelTable::compile(&cfg).unwrap();
        assert_eq!(table.lookahead_chars(), 16);
        assert_eq!(
            table.comment_end(Comment::MultiLine(u2::ZERO)),
            table.comment_end(Comment::DocMultiLine(u2::ZERO))
        );
    }

    #[test]
    fn rejects_duplicate_ids_duplicate_sentinels_oversize_sentinels_and_bad_whitespace() {
        // 1. Duplicate string u4 ID
        let mut dup_id_cfg = build_parseltongue_config();
        dup_id_cfg
            .strings
            .insert(
                AsciiName::try_from_str("extra").unwrap(),
                StringConfig {
                    max_len: None,
                    id: u4::with(1), // collides with `double`
                    delim: delim_from_str("~").unwrap(),
                    limit: Limit::BITS_8,
                    multiline: false,
                    newline_unindent: false,
                    escape: None,
                },
            )
            .unwrap();
        assert_eq!(
            SentinelTable::compile(&dup_id_cfg),
            Err(ConfigError::DuplicateStringId { id: u4::with(1) })
        );

        // 2. Duplicate string delimiter
        let mut dup_delim_cfg = build_parseltongue_config();
        dup_delim_cfg
            .strings
            .insert(
                AsciiName::try_from_str("extra").unwrap(),
                StringConfig {
                    max_len: None,
                    id: u4::with(9),
                    delim: delim_from_str("'").unwrap(), // collides with `single`
                    limit: Limit::BITS_8,
                    multiline: false,
                    newline_unindent: false,
                    escape: None,
                },
            )
            .unwrap();
        assert_eq!(
            SentinelTable::compile(&dup_delim_cfg),
            Err(ConfigError::DuplicateSentinel)
        );

        // 3. String delimiter colliding with comment start marker
        let mut str_comm_collide = build_parseltongue_config();
        str_comm_collide
            .strings
            .insert(
                AsciiName::try_from_str("extra").unwrap(),
                StringConfig {
                    max_len: None,
                    id: u4::with(9),
                    delim: delim_from_str("--").unwrap(), // collides with singleline comment
                    limit: Limit::BITS_8,
                    multiline: false,
                    newline_unindent: false,
                    escape: None,
                },
            )
            .unwrap();
        assert_eq!(
            SentinelTable::compile(&str_comm_collide),
            Err(ConfigError::DuplicateSentinel)
        );

        // 4. String escape equal to its own delimiter
        let mut esc_eq_delim = build_parseltongue_config();
        esc_eq_delim
            .strings
            .insert(
                AsciiName::try_from_str("sql").unwrap(),
                StringConfig {
                    max_len: None,
                    id: u4::with(9),
                    delim: delim_from_str("$").unwrap(),
                    limit: Limit::BITS_8,
                    multiline: false,
                    newline_unindent: false,
                    escape: Some(delim_from_str("$").unwrap()),
                },
            )
            .unwrap();
        assert_eq!(
            SentinelTable::compile(&esc_eq_delim),
            Err(ConfigError::DuplicateSentinel)
        );

        // 5. Comment start marker colliding with whitespace (" ")
        let mut ws_collide = build_parseltongue_config();
        ws_collide.comments.singleline = delim_from_str(" ").unwrap().into();
        assert_eq!(
            SentinelTable::compile(&ws_collide),
            Err(ConfigError::DuplicateSentinel)
        );

        // 6. Sentinel exceeding 16 chars (17 ASCII bytes fits in Delim's 64-byte UTF-8 capacity)
        assert_eq!("".parse::<CharPattern>(), Err(ConfigError::EmptySentinel));
        let seventeen = "-----------------";
        assert_eq!(seventeen.len(), 17);
        let mut too_long = build_parseltongue_config();
        too_long.comments.doc_singleline = delim_from_str(seventeen).unwrap().into();
        assert_eq!(
            SentinelTable::compile(&too_long),
            Err(ConfigError::SentinelTooLong {
                chars: 17,
                max_chars: MAX_SENTINEL_CHARS,
            })
        );

        // Also check oversize multiline closing marker
        let mut end_too_long = build_parseltongue_config();
        end_too_long.comments.multiline =
            DelimPair::try_from_strs("{-", seventeen).unwrap().into();
        assert_eq!(
            SentinelTable::compile(&end_too_long),
            Err(ConfigError::SentinelTooLong {
                chars: 17,
                max_chars: MAX_SENTINEL_CHARS,
            })
        );

        // 7. Zero tab.spaces rejected when tab.join == true or newline_unindent == true
        let mut zero_join = build_parseltongue_config();
        zero_join.post_process.indent = false;
        zero_join.strings = StringRules::new();
        zero_join.whitespace.tab = TabConfig::new(0, true);
        assert_eq!(
            SentinelTable::compile(&zero_join),
            Err(ConfigError::ZeroTabSpaces)
        );

        let mut zero_unindent = build_parseltongue_config();
        zero_unindent.post_process.indent = false;
        zero_unindent.whitespace.tab = TabConfig::new(0, false); // tripple has newline_unindent = true
        assert_eq!(
            SentinelTable::compile(&zero_unindent),
            Err(ConfigError::ZeroTabSpaces)
        );

        // Zero tab.spaces succeeds when tab.join == false and no string uses newline_unindent
        zero_join.whitespace.tab = TabConfig::new(0, false);
        assert!(SentinelTable::compile(&zero_join).is_ok());

        // 8. NoNewlineEnabled when newline_unindent == true and all newlines are disabled
        let mut no_nl_unindent = build_parseltongue_config();
        no_nl_unindent.post_process.indent = false;
        no_nl_unindent.whitespace = WhitespaceConfig {
            cr: false,
            lf: false,
            lfcr: false,
            crlf: false,
            tab: TabConfig::new(4, false),
        };
        assert_eq!(
            SentinelTable::compile(&no_nl_unindent),
            Err(ConfigError::NoNewlineEnabled)
        );

        // Without newline_unindent, a single-line expression config with all newlines disabled compiles
        no_nl_unindent.strings = StringRules::new();
        let expr_table = SentinelTable::compile(&no_nl_unindent).unwrap();
        assert!(expr_table.newlines().is_empty());
        assert_eq!(expr_table.lookahead_chars(), 3); // `{--` / `---`
    }
}
