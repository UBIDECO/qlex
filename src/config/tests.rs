use core::num::{NonZeroU8, NonZeroU16};

use amplify::confined;
use amplify::num::{u4, u24};

use super::{
    DelimPair, Limit, MAX_SENTINEL_BYTES, MAX_STRING_RULES, StringConfig, StringRules,
    delim_from_str,
};
use crate::MAX_TOKEN_LEN;
use crate::error::{ConfigError, LimitError};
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
    assert_eq!(Limit::from_bits(0), Err(LimitError::InvalidBitWidth { bits: 0 }));
    assert_eq!(Limit::from_bits(21), Err(LimitError::InvalidBitWidth { bits: 21 }));
    assert_eq!("0bit".parse::<Limit>(), Err(LimitError::InvalidBitWidth { bits: 0 }));
    assert_eq!("21bit".parse::<Limit>(), Err(LimitError::InvalidBitWidth { bits: 21 }));
    assert_eq!("24bit".parse::<Limit>(), Err(LimitError::InvalidBitWidth { bits: 24 }));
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
fn programmatic_limits_must_fit_the_token_buffer() {
    let mut cfg = build_parseltongue_config();
    let (name, mut rule) = cfg.strings.get_index(0).unwrap().clone();
    rule.limit = Limit::BITS_24;
    cfg.strings.insert(name, rule).unwrap();
    let error = ConfigError::InvalidLimit(LimitError::Oversize {
        value: u64::from(u24::MAX.to_u32()),
        max: MAX_TOKEN_LEN as u32,
    });
    assert_eq!(cfg.validate(), Err(error.clone()));
    assert_eq!(crate::Lexer::new(cfg.clone()), Err(error.clone()));
    assert_eq!(crate::Decoder::new(cfg), Err(error));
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
