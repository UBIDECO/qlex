//! Pure-`core` (`no_std` / `no_alloc`) streaming UTF-8 boundary decoder and Unicode `Punct` vs
//! `Ident` character classifier.

use amplify::confined::U32MAX;
use amplify::io::traits::Read;
use amplify::io::{ConfinedIoError, ErrorKind, LargeReader};

use crate::error::LexError;

/// Unicode Character Database version used by [`is_punct_char`] (`P*` and `S*` categories).
pub const UNICODE_VERSION: (u8, u8, u8) = (18, 0, 0);

/// Size in bytes of the stack read buffer inside [`Utf8StreamReader`].
const STREAM_CHUNK_BYTES: usize = 4096;

/// Lexical character category for characters that do not start a configured whitespace, comment,
/// or string sentinel.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug)]
pub enum CharClass {
    /// Identifier character (`'_'`, ASCII alphanumeric/digits, Unicode letters, marks, numbers,
    /// and any scalar value outside `P*` / `S*`).
    Ident,
    /// Punctuation or symbol character (ASCII punctuation excluding `'_'`, or Unicode General
    /// Category `P*` Punctuation / `S*` Symbol).
    Punct,
}

/// Sorted, non-overlapping, non-adjacent inclusive `(start, end)` code point intervals covering
/// every non-ASCII (`>= 0x0080`) Unicode General Category `P*` (`Pc`, `Pd`, `Ps`, `Pe`, `Pi`,
/// `Pf`, `Po`) and `S*` (`Sm`, `Sc`, `Sk`, `So`) scalar value in Unicode 18.0.0.
const UNICODE_PUNCT_SYMBOL_RANGES: &[(u32, u32)] = &[
    (0x00A1, 0x00A9), (0x00AB, 0x00AC), (0x00AE, 0x00B1), (0x00B4, 0x00B4),
    (0x00B6, 0x00B8), (0x00BB, 0x00BB), (0x00BF, 0x00BF), (0x00D7, 0x00D7),
    (0x00F7, 0x00F7), (0x02C2, 0x02C5), (0x02D2, 0x02DF), (0x02E5, 0x02EB),
    (0x02ED, 0x02ED), (0x02EF, 0x02FF), (0x0375, 0x0375), (0x037E, 0x037E),
    (0x0384, 0x0385), (0x0387, 0x0387), (0x03F6, 0x03F6), (0x0482, 0x0482),
    (0x055A, 0x055F), (0x0589, 0x058A), (0x058D, 0x058F), (0x05BE, 0x05BE),
    (0x05C0, 0x05C0), (0x05C3, 0x05C3), (0x05C6, 0x05C6), (0x05F3, 0x05F4),
    (0x0606, 0x060F), (0x061B, 0x061B), (0x061D, 0x061F), (0x066A, 0x066D),
    (0x06D4, 0x06D4), (0x06DE, 0x06DE), (0x06E9, 0x06E9), (0x06FD, 0x06FE),
    (0x0700, 0x070D), (0x07F6, 0x07F9), (0x07FE, 0x07FF), (0x0830, 0x083E),
    (0x085E, 0x085E), (0x0888, 0x0888), (0x0964, 0x0965), (0x0970, 0x0970),
    (0x09F2, 0x09F3), (0x09FA, 0x09FB), (0x09FD, 0x09FD), (0x0A76, 0x0A76),
    (0x0AF0, 0x0AF1), (0x0B70, 0x0B70), (0x0BF3, 0x0BFA), (0x0C77, 0x0C77),
    (0x0C7F, 0x0C7F), (0x0C84, 0x0C84), (0x0D4F, 0x0D4F), (0x0D79, 0x0D79),
    (0x0DF4, 0x0DF4), (0x0E3F, 0x0E3F), (0x0E4F, 0x0E4F), (0x0E5A, 0x0E5B),
    (0x0F01, 0x0F17), (0x0F1A, 0x0F1F), (0x0F34, 0x0F34), (0x0F36, 0x0F36),
    (0x0F38, 0x0F38), (0x0F3A, 0x0F3D), (0x0F85, 0x0F85), (0x0FBE, 0x0FC5),
    (0x0FC7, 0x0FCC), (0x0FCE, 0x0FDA), (0x104A, 0x104F), (0x109E, 0x109F),
    (0x10FB, 0x10FB), (0x1360, 0x1368), (0x1390, 0x1399), (0x1400, 0x1400),
    (0x166D, 0x166E), (0x169B, 0x169C), (0x16EB, 0x16ED), (0x1735, 0x1736),
    (0x17D4, 0x17D6), (0x17D8, 0x17DB), (0x1800, 0x180A), (0x1940, 0x1940),
    (0x1944, 0x1945), (0x19DE, 0x19FF), (0x1A1E, 0x1A1F), (0x1AA0, 0x1AA6),
    (0x1AA8, 0x1AAD), (0x1B4E, 0x1B4F), (0x1B5A, 0x1B6A), (0x1B74, 0x1B7F),
    (0x1BFC, 0x1BFF), (0x1C3B, 0x1C3F), (0x1C7E, 0x1C7F), (0x1CC0, 0x1CC7),
    (0x1CD3, 0x1CD3), (0x1FBD, 0x1FBD), (0x1FBF, 0x1FC1), (0x1FCD, 0x1FCF),
    (0x1FDD, 0x1FDF), (0x1FED, 0x1FEF), (0x1FFD, 0x1FFE), (0x2010, 0x2027),
    (0x2030, 0x205E), (0x207A, 0x207E), (0x208A, 0x208E), (0x20A0, 0x20C4),
    (0x2100, 0x2101), (0x2103, 0x2106), (0x2108, 0x2109), (0x2114, 0x2114),
    (0x2116, 0x2118), (0x211E, 0x2123), (0x2125, 0x2125), (0x2127, 0x2127),
    (0x2129, 0x2129), (0x212E, 0x212E), (0x213A, 0x213B), (0x2140, 0x2144),
    (0x214A, 0x214D), (0x214F, 0x214F), (0x218A, 0x218B), (0x2190, 0x2429),
    (0x2440, 0x244A), (0x249C, 0x24E9), (0x2500, 0x2775), (0x2794, 0x2B73),
    (0x2B76, 0x2BFF), (0x2CE5, 0x2CEA), (0x2CF9, 0x2CFC), (0x2CFE, 0x2CFF),
    (0x2D70, 0x2D70), (0x2E00, 0x2E2E), (0x2E30, 0x2E5D), (0x2E60, 0x2E63),
    (0x2E80, 0x2E99), (0x2E9B, 0x2EF3), (0x2F00, 0x2FD5), (0x2FF0, 0x2FFF),
    (0x3001, 0x3004), (0x3008, 0x3020), (0x3030, 0x3030), (0x3036, 0x3037),
    (0x303D, 0x303F), (0x309B, 0x309C), (0x30A0, 0x30A0), (0x30FB, 0x30FB),
    (0x3190, 0x3191), (0x3196, 0x319F), (0x31C0, 0x31E5), (0x31EF, 0x31EF),
    (0x3200, 0x321E), (0x322A, 0x3247), (0x3250, 0x3250), (0x3260, 0x327F),
    (0x328A, 0x32B0), (0x32C0, 0x33FF), (0x4DC0, 0x4DFF), (0xA490, 0xA4C6),
    (0xA4FE, 0xA4FF), (0xA60D, 0xA60F), (0xA673, 0xA673), (0xA67E, 0xA67E),
    (0xA6F2, 0xA6F7), (0xA700, 0xA716), (0xA720, 0xA721), (0xA789, 0xA78A),
    (0xA828, 0xA82B), (0xA836, 0xA839), (0xA874, 0xA877), (0xA8CE, 0xA8CF),
    (0xA8F8, 0xA8FA), (0xA8FC, 0xA8FC), (0xA92E, 0xA92F), (0xA95F, 0xA95F),
    (0xA9C1, 0xA9CD), (0xA9DE, 0xA9DF), (0xAA5C, 0xAA5F), (0xAA77, 0xAA79),
    (0xAADE, 0xAADF), (0xAAF0, 0xAAF1), (0xAB5B, 0xAB5B), (0xAB6A, 0xAB6B),
    (0xABEB, 0xABEB), (0xFB29, 0xFB29), (0xFBB2, 0xFBD2), (0xFD3E, 0xFD4F),
    (0xFD90, 0xFD91), (0xFDC8, 0xFDCF), (0xFDFC, 0xFDFF), (0xFE10, 0xFE19),
    (0xFE30, 0xFE52), (0xFE54, 0xFE66), (0xFE68, 0xFE6B), (0xFF01, 0xFF0F),
    (0xFF1A, 0xFF20), (0xFF3B, 0xFF40), (0xFF5B, 0xFF65), (0xFFE0, 0xFFE6),
    (0xFFE8, 0xFFEE), (0xFFFC, 0xFFFD), (0x10100, 0x10102), (0x10137, 0x1013F),
    (0x10179, 0x10189), (0x1018C, 0x1018E), (0x10190, 0x1019C), (0x101A0, 0x101A0),
    (0x101D0, 0x101FC), (0x1039F, 0x1039F), (0x103D0, 0x103D0), (0x1056F, 0x1056F),
    (0x10857, 0x10857), (0x10877, 0x10878), (0x1091F, 0x1091F), (0x1093F, 0x1093F),
    (0x10A50, 0x10A58), (0x10A7F, 0x10A7F), (0x10AC8, 0x10AC8), (0x10AF0, 0x10AF6),
    (0x10B39, 0x10B3F), (0x10B99, 0x10B9C), (0x10D6E, 0x10D6E), (0x10D8E, 0x10D8F),
    (0x10EAD, 0x10EAD), (0x10EC9, 0x10ECA), (0x10ED0, 0x10ED8), (0x10F55, 0x10F59),
    (0x10F86, 0x10F89), (0x11047, 0x1104D), (0x110BB, 0x110BC), (0x110BE, 0x110C1),
    (0x11140, 0x11143), (0x11174, 0x11175), (0x111C5, 0x111C8), (0x111CD, 0x111CD),
    (0x111DB, 0x111DB), (0x111DD, 0x111DF), (0x11238, 0x1123D), (0x112A9, 0x112A9),
    (0x113D4, 0x113D5), (0x113D7, 0x113D8), (0x1144B, 0x1144F), (0x1145A, 0x1145B),
    (0x1145D, 0x1145D), (0x114C6, 0x114C6), (0x115C1, 0x115D7), (0x11641, 0x11643),
    (0x11660, 0x1166C), (0x116B9, 0x116B9), (0x1173C, 0x1173F), (0x1183B, 0x1183B),
    (0x11944, 0x11946), (0x119E2, 0x119E2), (0x11A3F, 0x11A46), (0x11A9A, 0x11A9C),
    (0x11A9E, 0x11AA2), (0x11B00, 0x11B09), (0x11BE1, 0x11BE1), (0x11C41, 0x11C45),
    (0x11C70, 0x11C71), (0x11EF7, 0x11EF8), (0x11F43, 0x11F4F), (0x11FD5, 0x11FF1),
    (0x11FFF, 0x11FFF), (0x12470, 0x12474), (0x12FF1, 0x12FF2), (0x16A6E, 0x16A6F),
    (0x16AF5, 0x16AF5), (0x16B37, 0x16B3F), (0x16B44, 0x16B45), (0x16D6D, 0x16D6F),
    (0x16E97, 0x16E9A), (0x16FE2, 0x16FE2), (0x1BC9C, 0x1BC9C), (0x1BC9F, 0x1BC9F),
    (0x1CC00, 0x1CCEF), (0x1CCFA, 0x1CCFC), (0x1CD00, 0x1CEB3), (0x1CEBA, 0x1CED0),
    (0x1CED2, 0x1CED4), (0x1CEDD, 0x1CEFD), (0x1CF50, 0x1CFC3), (0x1D000, 0x1D0F5),
    (0x1D100, 0x1D126), (0x1D129, 0x1D164), (0x1D16A, 0x1D16C), (0x1D183, 0x1D184),
    (0x1D18C, 0x1D1A9), (0x1D1AE, 0x1D241), (0x1D245, 0x1D245), (0x1D253, 0x1D25A),
    (0x1D25D, 0x1D25E), (0x1D260, 0x1D27F), (0x1D300, 0x1D356), (0x1D6C1, 0x1D6C1),
    (0x1D6DB, 0x1D6DB), (0x1D6FB, 0x1D6FB), (0x1D715, 0x1D715), (0x1D735, 0x1D735),
    (0x1D74F, 0x1D74F), (0x1D76F, 0x1D76F), (0x1D789, 0x1D789), (0x1D7A9, 0x1D7A9),
    (0x1D7C3, 0x1D7C3), (0x1D800, 0x1D9FF), (0x1DA37, 0x1DA3A), (0x1DA6D, 0x1DA74),
    (0x1DA76, 0x1DA83), (0x1DA85, 0x1DA8B), (0x1DB00, 0x1DB1C), (0x1E14F, 0x1E14F),
    (0x1E2FF, 0x1E2FF), (0x1E5FF, 0x1E5FF), (0x1E95E, 0x1E95F), (0x1ECAC, 0x1ECAC),
    (0x1ECB0, 0x1ECB0), (0x1ED2E, 0x1ED2E), (0x1EEF0, 0x1EEF1), (0x1F000, 0x1F02B),
    (0x1F030, 0x1F093), (0x1F0A0, 0x1F0AE), (0x1F0B1, 0x1F0BF), (0x1F0C1, 0x1F0CF),
    (0x1F0D1, 0x1F0F5), (0x1F10D, 0x1F1AE), (0x1F1E6, 0x1F202), (0x1F210, 0x1F23B),
    (0x1F240, 0x1F248), (0x1F250, 0x1F251), (0x1F260, 0x1F265), (0x1F300, 0x1F6D9),
    (0x1F6DC, 0x1F6EC), (0x1F6F0, 0x1F6FC), (0x1F700, 0x1F7DB), (0x1F7E0, 0x1F7EB),
    (0x1F7F0, 0x1F80B), (0x1F810, 0x1F847), (0x1F850, 0x1F859), (0x1F860, 0x1F887),
    (0x1F890, 0x1F8AD), (0x1F8B0, 0x1F8BB), (0x1F8C0, 0x1F8C1), (0x1F8D0, 0x1F8D8),
    (0x1F900, 0x1FA57), (0x1FA60, 0x1FA6D), (0x1FA70, 0x1FA7C), (0x1FA80, 0x1FAC6),
    (0x1FAC8, 0x1FAC8), (0x1FACC, 0x1FADD), (0x1FADF, 0x1FAEB), (0x1FAEF, 0x1FAFA),
    (0x1FB00, 0x1FB92), (0x1FB94, 0x1FBEF), (0x1FBFA, 0x1FBFA),
];

const _: () = {
    let mut i = 0;
    while i < UNICODE_PUNCT_SYMBOL_RANGES.len() {
        let (start, end) = UNICODE_PUNCT_SYMBOL_RANGES[i];
        assert!(start >= 0x0080, "non-ASCII table must start at >= 0x0080");
        assert!(start <= end, "inverted range in UNICODE_PUNCT_SYMBOL_RANGES");
        assert!(end <= 0x10FFFF, "code point exceeds Unicode scalar max");
        if i > 0 {
            let (_, prev_end) = UNICODE_PUNCT_SYMBOL_RANGES[i - 1];
            assert!(
                prev_end + 1 < start,
                "overlapping or unmerged adjacent ranges in UNICODE_PUNCT_SYMBOL_RANGES"
            );
        }
        i += 1;
    }
};

/// Returns `true` if `ch` is classified as [`Token::Punct`](crate::Token::Punct) when not starting
/// a configured sentinel: ASCII punctuation/symbols excluding `'_'`, or any Unicode General
/// Category `P*` (Punctuation) or `S*` (Symbol) scalar value.
#[inline]
pub const fn is_punct_char(ch: char) -> bool {
    if ch.is_ascii() {
        return ch != '_' && ch.is_ascii_punctuation();
    }
    let cp = ch as u32;
    let mut lo = 0usize;
    let mut hi = UNICODE_PUNCT_SYMBOL_RANGES.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let (start, end) = UNICODE_PUNCT_SYMBOL_RANGES[mid];
        if cp < start {
            hi = mid;
        } else if cp > end {
            lo = mid + 1;
        } else {
            return true;
        }
    }
    false
}

/// Returns `true` if `ch` is classified as [`Token::Ident`](crate::Token::Ident) when not starting
/// a configured sentinel (`!is_punct_char(ch)`).
#[inline]
pub const fn is_ident_char(ch: char) -> bool {
    !is_punct_char(ch)
}

/// Classifies a non-sentinel character into [`CharClass::Punct`] or [`CharClass::Ident`].
#[inline]
pub const fn classify_char(ch: char) -> CharClass {
    if is_punct_char(ch) {
        CharClass::Punct
    } else {
        CharClass::Ident
    }
}

/// Returns the expected UTF-8 byte sequence length (`1..=4`) for a valid UTF-8 leading byte, or
/// `None` if `first_byte` can never start a valid UTF-8 scalar value (`0x80..=0xC1` or
/// `0xF5..=0xFF`).
#[inline]
pub const fn utf8_char_width(first_byte: u8) -> Option<usize> {
    match first_byte {
        0x00..=0x7F => Some(1),
        0xC2..=0xDF => Some(2),
        0xE0..=0xEF => Some(3),
        0xF0..=0xF4 => Some(4),
        _ => None,
    }
}

/// Confined `no_std` / `no_alloc` streaming UTF-8 decoder wrapping [`LargeReader<R>`] (`0..=U32MAX`
/// bytes) that safely reassembles multi-byte code points split across arbitrary `Read::read`
/// chunk boundaries.
pub struct Utf8StreamReader<R> {
    reader: Option<LargeReader<R>>,
    buf: [u8; STREAM_CHUNK_BYTES],
    pos: usize,
    end: usize,
    bytes_read: u32,
    eof: bool,
}

impl<R: Read> Utf8StreamReader<R> {
    /// Wraps `input` in a `U32MAX`-confined [`LargeReader`] and initializes the UTF-8 boundary
    /// decoder.
    #[inline]
    pub const fn new(input: R) -> Self {
        Self {
            reader: Some(LargeReader::new(input)),
            buf: [0u8; STREAM_CHUNK_BYTES],
            pos: 0,
            end: 0,
            bytes_read: 0,
            eof: false,
        }
    }

    /// Returns the total number of raw input bytes read from the confined stream so far.
    #[inline]
    pub const fn bytes_read(&self) -> u32 {
        self.bytes_read
    }

    /// Called only after `next_char` rejects the current sequence. Retain any
    /// valid bytes following the bad prefix, including an ASCII delimiter.
    pub(crate) fn skip_invalid(&mut self) -> usize {
        let bytes = &self.buf[self.pos..self.end];
        let err = core::str::from_utf8(bytes).expect_err("invalid UTF-8 at cursor");
        debug_assert_eq!(err.valid_up_to(), 0);
        let len = err.error_len().unwrap_or(bytes.len());
        self.pos += len;
        len
    }

    /// Reads the next chunk of raw bytes into `dst`, enforcing the `U32MAX` stream bound while
    /// permitting clean EOF at exact `U32MAX` bytes and retrying [`ErrorKind::Interrupted`].
    fn read_chunk_into(
        reader_slot: &mut Option<LargeReader<R>>,
        bytes_read: &mut u32,
        eof: &mut bool,
        dst: &mut [u8],
    ) -> Result<usize, LexError> {
        let Some(confined) = reader_slot.as_mut() else {
            return Ok(0);
        };
        if confined.is_exhausted() {
            let mut inner = reader_slot.take().unwrap_or_else(|| unreachable!()).release();
            let mut probe = [0u8; 1];
            loop {
                match inner.read(&mut probe) {
                    Ok(0) => {
                        *eof = true;
                        return Ok(0);
                    }
                    Ok(extra) => {
                        return Err(LexError::Io(
                            ConfinedIoError::Oversize {
                                count: U32MAX.saturating_add(extra),
                                max: U32MAX,
                            }
                            .into(),
                        ));
                    }
                    Err(ref err) if err.kind() == ErrorKind::Interrupted => continue,
                    Err(err) => return Err(LexError::Io(err)),
                }
            }
        }
        loop {
            match confined.read(dst) {
                Ok(0) => {
                    *eof = true;
                    return Ok(0);
                }
                Ok(n) => {
                    *bytes_read = confined.count_u32();
                    return Ok(n);
                }
                Err(ref err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(LexError::Io(err)),
            }
        }
    }

    /// Pulls and validates the next Unicode scalar value (`char`) from the confined input stream,
    /// returning `Ok(None)` at clean EOF or `Err(LexError::InvalidUtf8)` on malformed or truncated
    /// UTF-8 sequences.
    pub fn next_char(&mut self) -> Result<Option<char>, LexError> {
        // Fast path: decode directly from buffered bytes when a complete code point is available.
        if self.pos < self.end {
            let b0 = self.buf[self.pos];
            if b0 < 0x80 {
                self.pos += 1;
                return Ok(Some(b0 as char));
            }
            let width = utf8_char_width(b0).ok_or(LexError::InvalidUtf8)?;
            if self.end - self.pos >= width {
                let s = core::str::from_utf8(&self.buf[self.pos..self.pos + width])
                    .map_err(|_| LexError::InvalidUtf8)?;
                let ch = s.chars().next().unwrap_or_else(|| unreachable!());
                self.pos += width;
                return Ok(Some(ch));
            }
        }

        // Slow path: compact any 1..=3 trailing incomplete code point bytes to index 0 and refill.
        let rem = self.end - self.pos;
        if rem > 0 && self.pos > 0 {
            self.buf.copy_within(self.pos..self.end, 0);
        }
        self.pos = 0;
        self.end = rem;

        if self.end == 0 {
            if self.eof {
                return Ok(None);
            }
            let n = Self::read_chunk_into(
                &mut self.reader,
                &mut self.bytes_read,
                &mut self.eof,
                &mut self.buf[..],
            )?;
            if n == 0 {
                return Ok(None);
            }
            self.end = n;
            let b0 = self.buf[0];
            if b0 < 0x80 {
                self.pos = 1;
                return Ok(Some(b0 as char));
            }
        }

        let width = utf8_char_width(self.buf[0]).ok_or(LexError::InvalidUtf8)?;
        while self.end < width {
            if let Err(err) = core::str::from_utf8(&self.buf[..self.end])
                && err.error_len().is_some()
            {
                return Err(LexError::InvalidUtf8);
            }
            if self.eof {
                return Err(LexError::InvalidUtf8);
            }
            let n = Self::read_chunk_into(
                &mut self.reader,
                &mut self.bytes_read,
                &mut self.eof,
                &mut self.buf[self.end..],
            )?;
            if n == 0 {
                return Err(LexError::InvalidUtf8);
            }
            self.end += n;
        }

        let s = core::str::from_utf8(&self.buf[..width]).map_err(|_| LexError::InvalidUtf8)?;
        let ch = s.chars().next().unwrap_or_else(|| unreachable!());
        self.pos = width;
        Ok(Some(ch))
    }
}

#[cfg(test)]
mod tests {
    use amplify::io::traits::Read;
    use amplify::io::{ErrorKind, IoError, IoResult};

    use super::{
        classify_char, is_ident_char, is_punct_char, utf8_char_width, CharClass, Utf8StreamReader,
    };
    use crate::error::LexError;

    /// Deterministic chunked `no_alloc` reader that yields at most `max_chunk` bytes per `read()`
    /// call and optionally injects one `ErrorKind::Interrupted` before every read.
    struct ChunkedReader<'a> {
        data: &'a [u8],
        max_chunk: usize,
        inject_interrupted: bool,
        interrupted_pending: bool,
    }

    impl<'a> ChunkedReader<'a> {
        fn new(data: &'a [u8], max_chunk: usize, inject_interrupted: bool) -> Self {
            Self {
                data,
                max_chunk,
                inject_interrupted,
                interrupted_pending: inject_interrupted,
            }
        }
    }

    impl Read for ChunkedReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
            if self.inject_interrupted && self.interrupted_pending {
                self.interrupted_pending = false;
                return Err(IoError::from_kind(ErrorKind::Interrupted));
            }
            self.interrupted_pending = self.inject_interrupted;
            if self.data.is_empty() || buf.is_empty() {
                return Ok(0);
            }
            let take = buf.len().min(self.max_chunk).min(self.data.len());
            buf[..take].copy_from_slice(&self.data[..take]);
            self.data = &self.data[take..];
            Ok(take)
        }
    }

    #[test]
    fn ascii_punct_vs_ident_exhaustive() {
        for b in 0u8..=0x7F {
            let ch = b as char;
            let expected_punct = b != b'_' && ch.is_ascii_punctuation();
            assert_eq!(is_punct_char(ch), expected_punct, "failed on ASCII {b:#04x}");
            assert_eq!(is_ident_char(ch), !expected_punct);
            assert_eq!(
                classify_char(ch),
                if expected_punct {
                    CharClass::Punct
                } else {
                    CharClass::Ident
                }
            );
        }
    }

    #[test]
    fn unicode_punct_and_symbol_categories_vs_ident() {
        // Unicode P* (Pc excluding '_', Pd, Ps, Pe, Pi, Pf, Po) and S* (Sm, Sc, Sk, So)
        let punct_samples = [
            '¡', '§', '«', '»', '¿', '×', '÷', // Latin-1 P* / S*
            '‿', '⁀', '﹏', '＿', // Non-ASCII Pc connectors
            '‐', '—', '―', // Pd dashes
            '“', '”', '‘', '’', '…', '‰', '‽', // General Punctuation
            '€', '£', '¥', '₹', '₿', // Sc currency symbols
            '∀', '∃', '∑', '√', '∞', '≠', '≤', '≥', '→', '⇒', // Sm math/arrows
            '┌', '─', '┐', '│', // Box drawing (So)
            '。', '「', '」', '【', '】', // CJK punctuation
            '！', '＋', '＝', '～', // Fullwidth punctuation/symbols
            '©', '®', '™', '⚙', '🦀', '🚀', '🧪', // Symbols & emoji (So)
        ];
        for ch in punct_samples {
            assert!(
                is_punct_char(ch),
                "expected {ch:?} (U+{:04X}) to classify as Punct",
                ch as u32
            );
        }

        // '_' plus Unicode L*, M*, N* must classify as Ident
        let ident_samples = [
            '_', 'a', 'Z', '0', '9', 'λ', 'Ω', 'Ж', 'д', 'א', 'ع', 'अ', '漢', 'か',
            '\u{0301}', // Mn combining acute accent
            '²', 'Ⅻ', '٣', // No / Nl / Nd numbers
        ];
        for ch in ident_samples {
            assert!(
                is_ident_char(ch),
                "expected {ch:?} (U+{:04X}) to classify as Ident",
                ch as u32
            );
        }
    }

    #[test]
    fn utf8_stream_reader_splits_multibyte_codepoints_across_all_chunk_sizes() {
        // Mix of 1-byte ('a', '_'), 2-byte ('λ', '§'), 3-byte ('€', '漢', '→'), and 4-byte ('🦀', '🚀')
        let sample = "a_λ§€漢→🦀🚀!end";
        let mut expected = ['\0'; 32];
        let mut expected_len = 0usize;
        for ch in sample.chars() {
            expected[expected_len] = ch;
            expected_len += 1;
        }

        for chunk_size in [1usize, 2, 3, 4, 5, 7, 13, 64] {
            for interrupted in [false, true] {
                let reader = ChunkedReader::new(sample.as_bytes(), chunk_size, interrupted);
                let mut stream = Utf8StreamReader::new(reader);
                let mut got = ['\0'; 32];
                let mut got_len = 0usize;
                while let Some(ch) = stream.next_char().unwrap() {
                    got[got_len] = ch;
                    got_len += 1;
                }
                assert_eq!(&got[..got_len], &expected[..expected_len]);
                assert_eq!(stream.bytes_read() as usize, sample.len());
                // Subsequent calls after EOF continue returning Ok(None).
                assert_eq!(stream.next_char().unwrap(), None);
            }
        }
    }

    #[test]
    fn utf8_stream_reader_rejects_malformed_and_truncated_sequences() {
        assert_eq!(utf8_char_width(0x80), None);
        assert_eq!(utf8_char_width(0xC0), None);
        assert_eq!(utf8_char_width(0xC1), None);
        assert_eq!(utf8_char_width(0xF5), None);
        assert_eq!(utf8_char_width(0xFF), None);

        let bad_inputs: &[&[u8]] = &[
            &[0x80],                   // lone continuation byte
            &[0xC0, 0xAF],             // overlong 2-byte '/'
            &[0xE0, 0x80, 0xAF],       // overlong 3-byte
            &[0xF0, 0x80, 0x80, 0xAF], // overlong 4-byte
            &[0xED, 0xA0, 0x80],       // UTF-16 high surrogate U+D800
            &[0xED, 0xBF, 0xBF],       // UTF-16 low surrogate U+DFFF
            &[0xF4, 0x90, 0x80, 0x80], // U+110000 (> U+10FFFF)
            &[0xF5, 0x80, 0x80, 0x80], // invalid 0xF5 lead
            &[0xC2],                   // truncated 2-byte at EOF
            &[0xE2, 0x82],             // truncated 3-byte at EOF
            &[0xF0, 0x9F, 0xA6],       // truncated 4-byte at EOF
            &[b'o', b'k', 0xE2, 0x28, 0xA1], // invalid 2nd byte after valid ASCII
        ];

        for bad in bad_inputs {
            for chunk_size in [1usize, 2, 16] {
                let reader = ChunkedReader::new(bad, chunk_size, false);
                let mut stream = Utf8StreamReader::new(reader);
                let mut saw_invalid = false;
                loop {
                    match stream.next_char() {
                        Ok(Some(_)) => continue,
                        Ok(None) => break,
                        Err(LexError::InvalidUtf8) => {
                            saw_invalid = true;
                            break;
                        }
                        Err(other) => panic!("expected InvalidUtf8 for {bad:02X?}, got {other:?}"),
                    }
                }
                assert!(saw_invalid, "expected {bad:02X?} (chunk={chunk_size}) to fail");
            }
        }
    }

    #[test]
    fn utf8_stream_reader_handles_multibyte_splits_across_4096_internal_buffer_boundary() {
        for (pad_len, multibyte) in [
            (super::STREAM_CHUNK_BYTES - 1, 'λ'), // 2-byte split [4095] + [0]
            (super::STREAM_CHUNK_BYTES - 2, '€'), // 3-byte split [4094, 4095] + [0]
            (super::STREAM_CHUNK_BYTES - 1, '€'), // 3-byte split [4095] + [0, 1]
            (super::STREAM_CHUNK_BYTES - 3, '🦀'), // 4-byte split [4093..4096] + [0]
            (super::STREAM_CHUNK_BYTES - 2, '🦀'), // 4-byte split [4094, 4095] + [0, 1]
            (super::STREAM_CHUNK_BYTES - 1, '🦀'), // 4-byte split [4095] + [0..3]
        ] {
            let mut raw = [b'a'; super::STREAM_CHUNK_BYTES + 16];
            let mut mb_buf = [0u8; 4];
            let mb_bytes = multibyte.encode_utf8(&mut mb_buf).as_bytes();
            raw[pad_len..pad_len + mb_bytes.len()].copy_from_slice(mb_bytes);
            let total_len = pad_len + mb_bytes.len() + 3;
            raw[pad_len + mb_bytes.len()..total_len].copy_from_slice(b"xyz");

            let mut stream = Utf8StreamReader::new(&raw[..total_len]);
            for _ in 0..pad_len {
                assert_eq!(stream.next_char().unwrap(), Some('a'));
            }
            assert_eq!(stream.next_char().unwrap(), Some(multibyte));
            assert_eq!(stream.next_char().unwrap(), Some('x'));
            assert_eq!(stream.next_char().unwrap(), Some('y'));
            assert_eq!(stream.next_char().unwrap(), Some('z'));
            assert_eq!(stream.next_char().unwrap(), None);
            assert_eq!(stream.bytes_read() as usize, total_len);
        }
    }
}
