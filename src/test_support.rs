//! Shared fixtures for tests that run with or without an allocator.

use amplify::num::u4;

use crate::config::{
    CommentsConfig, Config, DelimPair, Limit, StringConfig, StringRules, TabConfig,
    WhitespaceConfig, delim_from_str,
};
use crate::header::{AsciiName, LangName, Version};
use crate::{MAX_TOKEN_LEN, TokenBuf};

#[cfg(feature = "cli")]
pub(crate) const PARSELTONGUE_TOML: &str = include_str!("../example/parseltongue.toml");

pub(crate) fn build_parseltongue_config() -> Config {
    let mut strings = StringRules::new();
    let esc = Some(delim_from_str("\\").unwrap());

    strings
        .insert(AsciiName::try_from_str("single").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(0),
            delim: delim_from_str("'").unwrap(),
            limit: Limit::BITS_8,
            multiline: false,
            newline_unindent: false,
            escape: esc.clone(),
        })
        .unwrap();
    strings
        .insert(AsciiName::try_from_str("double").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(1),
            delim: delim_from_str("\"").unwrap(),
            limit: Limit::BITS_16,
            multiline: true,
            newline_unindent: false,
            escape: esc.clone(),
        })
        .unwrap();
    strings
        .insert(AsciiName::try_from_str("tripple").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(2),
            delim: delim_from_str("\"\"\"").unwrap(),
            limit: Limit::BITS_20,
            multiline: true,
            newline_unindent: true,
            escape: esc.clone(),
        })
        .unwrap();
    strings
        .insert(AsciiName::try_from_str("backtick").unwrap(), StringConfig {
            max_len: None,
            id: u4::with(3),
            delim: delim_from_str("`").unwrap(),
            limit: Limit::BITS_8,
            multiline: false,
            newline_unindent: false,
            escape: esc,
        })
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
            singleline: delim_from_str("--").unwrap().into(),
            doc_singleline: delim_from_str("---").unwrap().into(),
            multiline: DelimPair::try_from_strs("{-", "-}").unwrap().into(),
            doc_multiline: DelimPair::try_from_strs("{--", "--}").unwrap().into(),
        },
    }
}

/// Keep the scratch buffer off the test thread stack when an allocator is
/// available.
pub(crate) fn with_token_buf<T>(f: impl FnOnce(&mut TokenBuf) -> T) -> T {
    #[cfg(feature = "alloc")]
    {
        let mut boxed: alloc::boxed::Box<TokenBuf> = alloc::vec![0u8; MAX_TOKEN_LEN]
            .into_boxed_slice()
            .try_into()
            .unwrap_or_else(|_| unreachable!());
        f(&mut boxed)
    }
    #[cfg(not(feature = "alloc"))]
    {
        let mut buf = [0u8; MAX_TOKEN_LEN];
        f(&mut buf)
    }
}
