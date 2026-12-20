use amplify::confined;
use amplify::num::{u4, u24};

use super::{
    BracketKind, BracketSet, DelimPair, DepthLimit, Limit, MAX_SENTINEL_BYTES, MAX_STRING_RULES,
    PostProcessConfig, StringConfig, StringRules, TabConfig, WhitespaceConfig, delim_from_str,
};
use crate::MAX_TOKEN_LEN;
use crate::error::{ConfigError, LimitError, UnknownBracket};
use crate::header::{AsciiName, Version};
use crate::test_support::build_parseltongue_config;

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
        assert_eq!(lim.len_prefix_bytes(), expected_prefix_bytes);
        assert_eq!(Limit::try_from(raw as u64).unwrap(), lim);
        assert_eq!(Limit::try_from(raw as usize).unwrap(), lim);
    }

    // String integers via FromStr
    assert_eq!("1".parse::<Limit>().unwrap().as_u32(), 1);
    assert_eq!("100".parse::<Limit>().unwrap().as_u32(), 100);
    assert_eq!("4096".parse::<Limit>().unwrap().as_u32(), 4096);
    assert_eq!("1048576".parse::<Limit>().unwrap(), Limit::MAX);

    // All 1..=20 "<N>bit" shortcuts
    let shortcuts = [
        ("1bit", 1u32, 1u32, 1usize),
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
    for b in 1u32..=20 {
        assert_eq!(Limit::from_bits(b).unwrap().as_u32(), (1u32 << b) - 1);
    }
    assert_eq!(Limit::BITS_8.as_u32(), 255);
    assert_eq!(Limit::BITS_16.as_u32(), 65_535);
    assert_eq!(Limit::BITS_20.as_u32(), 1_048_575);
    assert_eq!(Limit::MAX.as_u32(), 1_048_576);
    assert_eq!(Limit::try_from(42u8).unwrap().as_u32(), 42);
    assert_eq!(Limit::try_from(9000u16).unwrap().as_u32(), 9000);
    assert_eq!(Limit::MAX_BITS, 20);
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
    let width = |bits| Err(LimitError::InvalidBitWidth { bits, max: 20 });
    assert_eq!(Limit::from_bits(0), width(0));
    assert_eq!(Limit::from_bits(21), width(21));
    assert_eq!("0bit".parse::<Limit>(), width(0));
    assert_eq!("21bit".parse::<Limit>(), width(21));
    assert_eq!("24bit".parse::<Limit>(), width(24));
    assert_eq!("99999999999999999999999999999bit".parse::<Limit>(), width(u32::MAX));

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
fn bracket_depth_uses_the_same_notation_with_a_sixteen_bit_bound() {
    assert_eq!(DepthLimit::MAX.as_u16(), u16::MAX);
    assert_eq!(DepthLimit::MAX_BITS, 16);
    assert_eq!("16bit".parse(), Ok(DepthLimit::MAX));
    assert_eq!("65535".parse(), Ok(DepthLimit::MAX));
    assert_eq!("8bit".parse::<DepthLimit>().unwrap().as_u16(), 255);
    assert_eq!("256".parse::<DepthLimit>().unwrap().as_u16(), 256);
    assert_eq!("0".parse::<DepthLimit>(), Err(LimitError::Zero));
    assert_eq!(
        "65536".parse::<DepthLimit>(),
        Err(LimitError::Oversize {
            value: 65_536,
            max: 65_535,
        })
    );
    assert_eq!(
        "17bit".parse::<DepthLimit>(),
        Err(LimitError::InvalidBitWidth { bits: 17, max: 16 })
    );
    assert_eq!("16 bit".parse::<DepthLimit>(), Err(LimitError::InvalidSyntax));
}

#[test]
fn programmatic_no_alloc_config_and_string_rules_invariants() {
    let cfg = build_parseltongue_config();
    cfg.validate().unwrap();
    assert_eq!(cfg.header().name, "ParselTongue");
    assert_eq!(cfg.header().version, Version::new(1, 0, 0));
    assert!(cfg.whitespace.has_any_newline());
    assert_eq!(cfg.whitespace.canonical_newline(), Some("\n"));

    // Keys are maintained in strictly ascending ASCII order regardless of
    // insertion order.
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
    assert_eq!(cfg.strings.get_by_id(u4::with(2)).unwrap().0.as_str(), "tripple");
    assert_eq!(cfg.strings.get_by_id(u4::with(9)), None);

    // Replacing an existing rule preserves count and returns previous
    // StringConfig.
    let mut copy = cfg.strings.clone();
    let prev = copy
        .insert(AsciiName::try_from_str("single").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(0),
            delim: delim_from_str("'").unwrap(),
            limit: Limit::try_from_u32(512).unwrap(),
            multiline: false,
            newline_unindent: false,
            escape: None,
        })
        .unwrap();
    assert_eq!(prev.unwrap().limit, Limit::BITS_8);
    assert_eq!(copy.len(), 4);
    assert_eq!(copy.get("single").unwrap().limit.as_u32(), 512);

    // Filling up to 16 rules succeeds; 17th distinct rule fails with
    // Oversize.
    let mut full = StringRules::new();
    for i in 0u8..16 {
        let name_bytes = [b'r', b'0' + (i / 10), b'0' + (i % 10)];
        full.insert(AsciiName::try_from_bytes(&name_bytes).unwrap(), StringConfig {
            max_len: None,
            id: u4::with(i),
            delim: delim_from_str("'").unwrap(),
            limit: Limit::BITS_8,
            multiline: false,
            newline_unindent: false,
            escape: None,
        })
        .unwrap();
    }
    assert_eq!(full.len(), MAX_STRING_RULES);
    assert_eq!(
        full.insert(AsciiName::try_from_str("r99").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(0),
            delim: delim_from_str("\"").unwrap(),
            limit: Limit::BITS_8,
            multiline: false,
            newline_unindent: false,
            escape: None,
        },),
        Err(confined::Error::Oversize {
            len: 17,
            max_len: MAX_STRING_RULES,
        })
    );

    // Delim byte bounds: 0 fails Undersize, 64 succeeds, 65 fails Oversize.
    assert_eq!(delim_from_str(""), Err(confined::Error::Undersize { len: 0, min_len: 1 }));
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

    // try_from_entries sorts distinct entries and rejects duplicate rule
    // names.
    let built = StringRules::try_from_entries(cfg.strings.iter().cloned()).unwrap();
    assert_eq!(built, cfg.strings);
    let dup_iter =
        [cfg.strings.get_index(0).unwrap().clone(), cfg.strings.get_index(0).unwrap().clone()];
    assert_eq!(StringRules::try_from_entries(dup_iter), Err(ConfigError::DuplicateRuleName));
}

#[test]
fn bracket_presets_lookup_matching_and_post_process_validation() {
    use core::fmt::{self, Write};

    struct Buf([u8; 32], usize);
    impl Write for Buf {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.0[self.1..self.1 + s.len()].copy_from_slice(s.as_bytes());
            self.1 += s.len();
            Ok(())
        }
    }

    assert_eq!(BracketKind::COUNT, 28);
    assert_eq!(BracketKind::from_u8(28), None);
    assert_eq!(BracketKind::from_u8(255), None);

    let mut set = BracketSet::new();
    assert!(set.is_empty());
    assert_eq!(set.len(), 0);
    assert_eq!(BracketSet::STANDARD.len(), 3);
    assert!(BracketSet::STANDARD.contains(BracketKind::Paren));
    assert!(BracketSet::STANDARD.contains(BracketKind::Bracket));
    assert!(BracketSet::STANDARD.contains(BracketKind::Brace));
    assert!(!BracketSet::STANDARD.contains(BracketKind::Angle));

    for (idx, kind) in BracketKind::ALL.into_iter().enumerate() {
        assert_eq!(kind.as_u8() as usize, idx);
        assert_eq!(BracketKind::from_u8(idx as u8), Some(kind));
        assert_eq!(kind.open_str().parse(), Ok(kind));
        assert_eq!(kind.name().parse(), Ok(kind));
        assert!(
            kind.name()
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'-')
        );
        // A name stands for the pair. It has neither a backslash nor a side.
        for prefix in ["\\", "l", "L", "r"] {
            let mut prefixed = Buf([0u8; 32], 0);
            write!(prefixed, "{prefix}{}", kind.name()).unwrap();
            let prefixed = core::str::from_utf8(&prefixed.0[..prefixed.1]).unwrap();
            assert_eq!(prefixed.parse::<BracketKind>(), Err(UnknownBracket), "{prefixed}");
        }

        let mut disp = Buf([0u8; 32], 0);
        write!(disp, "{kind} {kind:#}").unwrap();
        let (open, close) = core::str::from_utf8(&disp.0[..disp.1])
            .unwrap()
            .split_once(' ')
            .unwrap();
        assert_eq!((open, close), (kind.open_str(), kind.close_str()));

        assert!(set.insert(kind));
        assert!(!set.insert(kind));
        assert!(set.contains(kind));
    }
    assert_eq!(set, BracketSet::ALL);
    assert_eq!(set.len(), 28);
    assert_eq!(BracketSet::from_bits(BracketSet::ALL.bits()), Some(BracketSet::ALL));
    assert_eq!(BracketSet::from_bits(1u32 << 28), None);
    assert_eq!(BracketSet::from_bits(u32::MAX), None);

    let collected: BracketSet = set.iter().collect();
    assert_eq!(collected, BracketSet::ALL);
    assert_eq!(set.iter().len(), 28);
    assert!(set.remove(BracketKind::Angle));
    assert!(!set.remove(BracketKind::Angle));
    assert_eq!(set.with(BracketKind::Angle), BracketSet::ALL);
    assert_eq!(BracketSet::ALL.without(BracketKind::Angle), set);

    // A name is a plural noun, and `bold` selects the white or doubled
    // variant
    for (name, expected) in [
        ("parentheses", BracketKind::Paren),
        ("parentheses-bold", BracketKind::WhiteParen),
        ("brackets", BracketKind::Bracket),
        ("brackets-bar", BracketKind::BracketBar),
        ("brackets-bold", BracketKind::WhiteBracket),
        ("braces", BracketKind::Brace),
        ("braces-bold", BracketKind::WhiteBrace),
        ("angular", BracketKind::Angle),
        ("angular-bar", BracketKind::AngleBar),
        ("angles", BracketKind::MathAngle),
        ("angles-bold", BracketKind::DoubleAngle),
        ("tortoise", BracketKind::LightTortoise),
        ("tortoise-bold", BracketKind::WhiteTortoise),
        ("corners-upper", BracketKind::UpperCorner),
        ("corners-lower", BracketKind::LowerCorner),
        ("guillemets", BracketKind::Guillemet),
    ] {
        assert_eq!(name.parse(), Ok(expected));
        assert_eq!(expected.name(), name);
    }

    // Disallowed symmetric, repeated same-char, closing, paired, and unknown
    // strings
    for disallowed in [
        "", "|", "‖", "||", "[[", "]]", "{{", "}}", "<<", ">>", "((", "))", ")", "]", "}", ">",
        "|)", "|]", "|}", "|>", "()", "[]", "{}", "[||]", "\\(", "\\[", "paren", "brack", "lt",
        "angle", "Brack", "unknown",
    ] {
        assert_eq!(
            disallowed.parse::<BracketKind>(),
            Err(UnknownBracket),
            "expected preset rejection for {disallowed:?}"
        );
    }

    // 1-char and 2-char lookup helpers on BracketSet
    let active = BracketSet::EMPTY
        .with(BracketKind::Bracket)
        .with(BracketKind::BracketBar)
        .with(BracketKind::WhiteBracket);
    assert!(active.can_start_two_char('['));
    assert!(active.can_start_two_char('|'));
    assert!(!active.can_start_two_char('('));
    assert_eq!(active.match_open_2('[', '|'), Some(BracketKind::BracketBar));
    assert_eq!(active.match_close_2('|', ']'), Some(BracketKind::BracketBar));
    assert_eq!(active.match_open_2('(', '|'), None);
    assert_eq!(active.match_open_1('['), Some(BracketKind::Bracket));
    assert_eq!(active.match_close_1(']'), Some(BracketKind::Bracket));
    assert_eq!(active.match_open_1('⟦'), Some(BracketKind::WhiteBracket));
    assert_eq!(active.match_close_1('⟧'), Some(BracketKind::WhiteBracket));
    assert_eq!(active.match_open_1('('), None);

    // PostProcessConfig defaults and SentinelTable validation for
    // `post_process.indent`
    let pp_default = PostProcessConfig::default();
    assert_eq!(pp_default.brackets, BracketSet::EMPTY);
    assert_eq!(pp_default.max_bracket_depth, DepthLimit::MAX);
    assert!(!pp_default.indent);
    assert!(!pp_default.punct_continuation);

    let mut bad_no_nl = build_parseltongue_config();
    bad_no_nl.post_process.indent = false;
    bad_no_nl.strings = StringRules::new();
    bad_no_nl.whitespace = WhitespaceConfig {
        cr: false,
        lf: false,
        lfcr: false,
        crlf: false,
        tab: TabConfig::new(4, false),
    };
    assert!(bad_no_nl.validate().is_ok());
    bad_no_nl.post_process.indent = true;
    assert_eq!(bad_no_nl.validate(), Err(ConfigError::NoNewlineEnabled));

    let mut bad_zero_tab = build_parseltongue_config();
    bad_zero_tab.post_process.indent = false;
    bad_zero_tab.strings = StringRules::new();
    bad_zero_tab.whitespace = WhitespaceConfig {
        cr: false,
        lf: true,
        lfcr: false,
        crlf: false,
        tab: TabConfig::new(0, false),
    };
    assert!(bad_zero_tab.validate().is_ok());
    bad_zero_tab.post_process.indent = true;
    assert_eq!(bad_zero_tab.validate(), Err(ConfigError::ZeroTabSpaces));
}
