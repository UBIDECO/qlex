mod expected;
#[cfg(feature = "cli")]
mod toml_config;

use serde::de::IntoDeserializer;
use serde::de::value::{
    BoolDeserializer, BorrowedStrDeserializer, BytesDeserializer, Error as ValueError,
    I64Deserializer, MapDeserializer, SeqDeserializer, U8Deserializer, U32Deserializer,
    U64Deserializer, UnitDeserializer,
};
use serde::{Deserialize, Serialize};

use self::expected::Expected;
use super::delim;
use crate::config::{
    BracketKind, BracketSet, Config, Limit, MAX_SENTINEL_BYTES, PostProcessConfig, StringRules,
};
use crate::header::LangName;

#[test]
fn no_alloc_serde_limit_roundtrip_and_rejection() {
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

    Limit::BITS_20.serialize(Expected::U32(1_048_575)).unwrap();
    Limit::MAX.serialize(Expected::U32(1_048_576)).unwrap();
    assert_eq!(
        Limit::deserialize(BorrowedStrDeserializer::<ValueError>::new("4096")).unwrap(),
        Limit::try_from_u32(4096).unwrap()
    );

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
}

#[test]
fn wide_integer_limits_are_checked_before_narrowing() {
    use serde::de::value::{I128Deserializer, U128Deserializer};

    let signed = |n| Limit::deserialize(I128Deserializer::<ValueError>::new(n));
    let unsigned = |n| Limit::deserialize(U128Deserializer::<ValueError>::new(n));
    assert_eq!(signed(255).unwrap(), Limit::BITS_8);
    assert_eq!(unsigned(crate::MAX_TOKEN_LEN as u128).unwrap(), Limit::MAX);
    assert!(signed(i128::MIN).is_err());
    assert!(unsigned(u128::from(u64::MAX) + 2).is_err());
    assert!(unsigned(u128::MAX).is_err());
    assert!(Limit::deserialize(UnitDeserializer::<ValueError>::new()).is_err());
    assert!(StringRules::deserialize(UnitDeserializer::<ValueError>::new()).is_err());
}

#[test]
fn binary_limit_reads_a_bounded_nonzero_u32() {
    // A typed format can read the encoded u32 but cannot infer the input type.
    struct Binary(u32);

    impl<'de> serde::Deserializer<'de> for Binary {
        type Error = ValueError;

        fn is_human_readable(&self) -> bool { false }

        fn deserialize_u32<V: serde::de::Visitor<'de>>(
            self,
            visitor: V,
        ) -> Result<V::Value, ValueError> {
            visitor.visit_u32(self.0)
        }

        fn deserialize_any<V: serde::de::Visitor<'de>>(self, _: V) -> Result<V::Value, ValueError> {
            panic!("expected deserialize_u32")
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct newtype_struct seq tuple
            tuple_struct map struct enum identifier ignored_any
        }
    }

    assert_eq!(Limit::deserialize(Binary(1)).unwrap(), Limit::MIN);
    assert_eq!(Limit::deserialize(Binary(1_048_576)).unwrap(), Limit::MAX);
    assert!(Limit::deserialize(Binary(0)).is_err());
    assert!(Limit::deserialize(Binary(1_048_577)).is_err());
}

#[test]
fn required_and_optional_delimiters_share_utf8_and_length_checks() {
    let bytes = "«".as_bytes();
    let marker = delim::deserialize(BytesDeserializer::<ValueError>::new(bytes)).unwrap();
    delim::serialize(&marker, Expected::Str("«")).unwrap();
    assert_eq!(
        delim::optional::deserialize(BytesDeserializer::<ValueError>::new(bytes)).unwrap(),
        Some(marker.clone())
    );
    let text = BorrowedStrDeserializer::<ValueError>::new("«");
    assert_eq!(delim::optional::deserialize(text).unwrap(), Some(marker));
    assert!(delim::optional::deserialize(BoolDeserializer::<ValueError>::new(true)).is_err());
    assert_eq!(delim::optional::deserialize(UnitDeserializer::<ValueError>::new()).unwrap(), None);
    for invalid in [b"".as_slice(), &[0xff], &[b'*'; MAX_SENTINEL_BYTES + 1]] {
        let de = BytesDeserializer::<ValueError>::new(invalid);
        assert!(delim::deserialize(de).is_err());
        assert!(delim::optional::deserialize(de).is_err());
    }
}

#[test]
fn no_alloc_serde_lang_name_roundtrip_and_rejection() {
    for valid in ["ParselTongue", "c++", "parsel-tongue_1.0"] {
        let de = BorrowedStrDeserializer::<ValueError>::new(valid);
        let name = LangName::deserialize(de).unwrap();
        assert_eq!(name.as_str(), valid);

        name.serialize(Expected::Str(valid)).unwrap();
    }

    let bytes_de = BytesDeserializer::<ValueError>::new(b"ParselTongue");
    assert_eq!(LangName::deserialize(bytes_de).unwrap().as_str(), "ParselTongue");

    for invalid in ["", "my lang", "a\tb", "a\nb", "\x7F", "λang"] {
        let de = BorrowedStrDeserializer::<ValueError>::new(invalid);
        assert!(LangName::deserialize(de).is_err(), "expected {invalid:?} to fail");
    }
}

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

    fn into_deserializer(self) -> Self::Deserializer { self }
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
    type Deserializer = MapDeserializer<
        'de,
        core::iter::Flatten<core::array::IntoIter<Option<(&'de str, FieldVal<'de>)>, 5>>,
        ValueError,
    >;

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

#[test]
fn string_rules_sort_keys_and_reject_duplicates_and_overflow() {
    fn assert_serde_bounds<'de, T: Serialize + Deserialize<'de>>() {}
    assert_serde_bounds::<Config>();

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
    let map_de = MapDeserializer::<_, ValueError>::new(
        [("zeta", sample_a), ("alpha", sample_b)].into_iter(),
    );
    let rules = StringRules::deserialize(map_de).unwrap();
    assert_eq!(rules.len(), 2);
    assert_eq!(rules.get_index(0).unwrap().0.as_str(), "alpha");
    assert_eq!(rules.get_index(1).unwrap().0.as_str(), "zeta");
    assert_eq!(
        rules
            .get("alpha")
            .unwrap()
            .escape
            .as_ref()
            .map(|d| d.as_str()),
        Some("\\")
    );
    assert_eq!(rules.get("zeta").unwrap().escape, None);
    assert_eq!(rules[0].0, "alpha");
    let mut names = rules.into_iter().map(|(name, _)| name);
    assert_eq!(names.next().unwrap(), "alpha");
    assert_eq!(names.next().unwrap(), "zeta");
    assert_eq!(names.next(), None);

    let empty = MapDeserializer::<_, ValueError>::new(core::iter::empty::<(&str, RuleEntry<'_>)>());
    assert!(StringRules::deserialize(empty).unwrap().is_empty());
    let long = [b'!'; crate::config::MAX_RULE_NAME_LEN + 1];
    let over = core::str::from_utf8(&long).unwrap();
    let exact = &over[..crate::config::MAX_RULE_NAME_LEN];
    let one_rule = |key| {
        StringRules::deserialize(MapDeserializer::<_, ValueError>::new(
            [(key, sample_a)].into_iter(),
        ))
    };
    assert!(one_rule(exact).unwrap().get(exact).is_some());
    for key in [over, "", "two words", "λ"] {
        assert!(one_rule(key).is_err(), "unexpectedly accepted {key:?}");
    }

    let dup_map_de =
        MapDeserializer::<_, ValueError>::new([("dup", sample_a), ("dup", sample_a)].into_iter());
    assert!(StringRules::deserialize(dup_map_de).is_err());

    // 17 distinct rules in MapDeserializer fail without heap
    // allocation.
    let seventeen_keys: [&str; 17] = [
        "r00", "r01", "r02", "r03", "r04", "r05", "r06", "r07", "r08", "r09", "r10", "r11", "r12",
        "r13", "r14", "r15", "r16",
    ];
    let over_map_de =
        MapDeserializer::<_, ValueError>::new(seventeen_keys.into_iter().map(|k| (k, sample_a)));
    assert!(StringRules::deserialize(over_map_de).is_err());
}

#[test]
fn line_alternatives_deserialize_without_alloc() {
    use crate::{CommentRules, Delim};

    let markers = ["///", "//!"];
    let seq = SeqDeserializer::<_, ValueError>::new(markers.into_iter());
    let rules = CommentRules::<Delim>::deserialize(seq).unwrap();
    assert!(rules.iter().map(|p| p.as_str()).eq(markers));
    let seq = SeqDeserializer::<_, ValueError>::new(["a", "b", "c", "d", "e"].into_iter());
    assert!(CommentRules::<Delim>::deserialize(seq).is_err());
}

#[test]
fn post_process_and_bracket_set_deserialize_without_alloc() {
    // Human-readable opening delimiters and names
    let seq = SeqDeserializer::<_, ValueError>::new(
        ["(", "[|", "⟦", "angles", "ceil", "floor", "braces-bold"].into_iter(),
    );
    let set = BracketSet::deserialize(seq).unwrap();
    assert_eq!(set.len(), 7);
    assert!(set.contains(BracketKind::Paren));
    assert!(set.contains(BracketKind::BracketBar));
    assert!(set.contains(BracketKind::WhiteBracket));
    assert!(set.contains(BracketKind::MathAngle));
    assert!(set.contains(BracketKind::Ceil));
    assert!(set.contains(BracketKind::Floor));
    assert!(set.contains(BracketKind::WhiteBrace));

    BracketKind::WhiteBracket
        .serialize(Expected::Str("⟦"))
        .unwrap();

    // Duplicate bracket entries (including a delimiter with its name) rejected
    for dup in [["(", "parentheses"], ["⟦", "brackets-bold"], ["braces", "braces"], ["[|", "[|"]]
    {
        let dup_seq = SeqDeserializer::<_, ValueError>::new(dup.into_iter());
        assert!(BracketSet::deserialize(dup_seq).is_err(), "expected dup rejection for {dup:?}");
    }

    // Disallowed symmetric / same-char / closing / unknown presets rejected
    // as are names with a backslash or with the side of a LaTeX command
    for bad in ["|", "‖", "[[", "{{", "<<", ")", "()", "unknown", "\\angles", "langle", "rangle"]
    {
        assert!(
            BracketKind::deserialize(BorrowedStrDeserializer::<ValueError>::new(bad)).is_err(),
            "expected preset rejection for {bad:?}"
        );
    }

    // Non-human-readable binary bitmask / u8 discriminant roundtrip & rejection
    struct BinaryU32(u32);
    impl<'de> serde::Deserializer<'de> for BinaryU32 {
        type Error = ValueError;
        fn is_human_readable(&self) -> bool { false }
        fn deserialize_u32<V: serde::de::Visitor<'de>>(self, v: V) -> Result<V::Value, ValueError> {
            v.visit_u32(self.0)
        }
        fn deserialize_any<V: serde::de::Visitor<'de>>(self, _: V) -> Result<V::Value, ValueError> {
            panic!("expected deserialize_u32")
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct newtype_struct seq tuple
            tuple_struct map struct enum identifier ignored_any
        }
    }
    assert_eq!(
        BracketSet::deserialize(BinaryU32(BracketSet::STANDARD.bits())).unwrap(),
        BracketSet::STANDARD
    );
    assert!(BracketSet::deserialize(BinaryU32(1u32 << 28)).is_err());

    // PostProcessConfig map deserialization with defaults, duplicate fields,
    // and unknown fields
    let pp_map = MapDeserializer::<_, ValueError>::new(
        [
            ("indent", FieldVal::Bool(true)),
            ("punct-continuation", FieldVal::Bool(true)),
            ("max-bracket-depth", FieldVal::U8(32)),
        ]
        .into_iter(),
    );
    let pp = PostProcessConfig::deserialize(pp_map).unwrap();
    assert_eq!(pp.brackets, BracketSet::EMPTY);
    assert_eq!(pp.max_bracket_depth.as_u16(), 32);
    assert!(pp.indent);
    assert!(pp.punct_continuation);

    let dup_field = MapDeserializer::<_, ValueError>::new(
        [("indent", FieldVal::Bool(true)), ("indent", FieldVal::Bool(false))].into_iter(),
    );
    assert!(PostProcessConfig::deserialize(dup_field).is_err());

    let unknown_field =
        MapDeserializer::<_, ValueError>::new([("max_bracket_depth", FieldVal::U8(8))].into_iter());
    assert!(PostProcessConfig::deserialize(unknown_field).is_err());
}
