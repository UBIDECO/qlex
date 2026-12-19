use serde::{Deserialize, Serialize};

use crate::config::{Config, Limit, StringRules};
use crate::header::{LangName, Version};
use crate::test_support::{PARSELTONGUE_TOML, build_parseltongue_config};

#[test]
fn parseltongue_toml_verbatim_parse_and_serde_roundtrip() {
    let parsed: Config = toml::from_str(PARSELTONGUE_TOML).unwrap();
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
}

#[test]
fn toml_integer_limits_optional_sections_and_rejections() {
    // Minimal config with integer limits, escaped delimiters, crlf =
    // true, no comments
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
    assert!(cfg.comments.singleline.is_empty());

    // Re-serialize Config with None option fields (verifies
    // skip_serializing_if = Option::is_none)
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

    // Rejections in TOML: "24bit", 0, 1048577, "0bit", "21bit", empty
    // delim, bad rule key, unknown field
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

#[test]
fn toml_header_fields_roundtrip_and_reject_invalid() {
    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct HeaderDoc {
        name: LangName,
        version: Version,
    }

    let doc: HeaderDoc = toml::from_str(
        r#"
        name = "ParselTongue"
        version = { major = 1, minor = 0, patch = 0 }
        "#,
    )
    .unwrap();
    assert_eq!(doc.name, "ParselTongue");
    assert_eq!(doc.version, Version::new(1, 0, 0));

    let encoded = toml::to_string(&doc).unwrap();
    let decoded: HeaderDoc = toml::from_str(&encoded).unwrap();
    assert_eq!(decoded, doc);

    // Escaped string in TOML triggers visit_str / visit_string
    // (non-borrowed) path.
    let escaped: HeaderDoc = toml::from_str(
        r#"
        name = "c\u002B\u002B"
        version = { major = 2, minor = 3, patch = 4 }
        "#,
    )
    .unwrap();
    assert_eq!(escaped.name, "c++");
    assert_eq!(escaped.version, Version::new(2, 3, 4));

    for bad_toml in [
        r#"name = ""
           version = { major = 1, minor = 0, patch = 0 }"#,
        r#"name = "my lang"
           version = { major = 1, minor = 0, patch = 0 }"#,
        r#"name = "λang"
           version = { major = 1, minor = 0, patch = 0 }"#,
        r#"name = "ok"
           version = { major = 1, minor = 0, patch = 0, extra = 1 }"#,
    ] {
        assert!(toml::from_str::<HeaderDoc>(bad_toml).is_err());
    }
}

#[test]
fn rust_example_preserves_limits_and_marker_order() {
    let cfg: Config = toml::from_str(include_str!("../../../example/rust.toml")).unwrap();
    cfg.validate().unwrap();
    assert_eq!(
        cfg.strings.get("single").unwrap().max_len,
        Some(crate::MaxLen {
            chars: 1,
            error: false,
        })
    );
    assert_eq!(cfg.comments.doc_singleline[0].as_str(), "///");
    assert_eq!(cfg.comments.doc_singleline[1].as_str(), "//!");
    assert_eq!(cfg.comments.doc_multiline[1].start.as_str(), "/*!");
    assert_eq!(cfg.comments.doc_multiline[1].end.as_str(), "*/");
    let encoded = toml::to_string(&cfg).unwrap();
    assert!(encoded.contains("singleline = \"//\""));
    assert_eq!(toml::from_str::<Config>(&encoded).unwrap(), cfg);
}

#[test]
fn reject_malformed_alternatives_and_character_limits() {
    for invalid in [
        "singleline = []",
        "doc-singleline = ['//', '']",
        "singleline = ['a', 'b', 'c', 'd', 'e']",
        "multiline = []",
        "multiline = [['/*', '*/']]",
        "doc-multiline = [{ start = '/*' }]",
        "multiline = [{ start = '/*', end = '*/', extra = 1 }]",
        "doc-singleline = [{ start = '/*', end = '*/' }]",
        "doc-multiline = ['/*', '*/']",
    ] {
        assert!(toml::from_str::<crate::CommentsConfig>(invalid).is_err(), "{invalid}");
    }
    let mut cfg = build_parseltongue_config();
    cfg.comments = toml::from_str("singleline = ['//', '///']\ndoc-singleline = '///'").unwrap();
    assert_eq!(cfg.validate(), Err(crate::ConfigError::DuplicateSentinel));
    let limit: crate::MaxLen = toml::from_str("chars = 1").unwrap();
    assert!(limit.error);
    for invalid in ["error = false", "chars = -1", "chars = 1\nunknown = 2"] {
        assert!(toml::from_str::<crate::MaxLen>(invalid).is_err());
    }
}
