//! Deterministic, confined, strict-encoded streaming lexer and source decoder.

#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]

#[macro_use]
extern crate amplify;
#[cfg(feature = "alloc")]
extern crate alloc;
#[macro_use]
extern crate strict_encoding;
#[cfg(feature = "serde")]
#[macro_use]
extern crate serde;

/// Maximum byte length of any single string or comment token: 1 MiB (`2^20 =
/// 1,048,576` bytes).
pub const MAX_TOKEN_LEN: usize = 1 << 20;

/// Consumer-provided reusable fixed-size 1 MiB buffer for staging
/// variable-length token payloads.
pub type TokenBuf = [u8; MAX_TOKEN_LEN];

pub mod config;
pub mod decoder;
pub mod error;
pub mod header;
pub mod lexer;
pub mod sentinel;
pub mod token;
pub mod unicode;

pub use config::{
    CommentsConfig, Config, Delim, DelimPair, Limit, MAX_RULE_NAME_LEN, MAX_SENTINEL_BYTES,
    MAX_SENTINEL_CHARS, MAX_STRING_RULES, StringConfig, StringRules, TabConfig, WhitespaceConfig,
    delim_from_str,
};
pub use decoder::Decoder;
pub use error::{AsciiNameError, ConfigError, DecodeStreamError, LexError, LimitError};
pub use header::{AsciiGraphic, AsciiName, LangName, QlexHeader, Version};
pub use lexer::Lexer;
pub use sentinel::{
    CharPattern, MAX_TOP_SENTINELS, Sentinel, SentinelKind, SentinelTable, compile_string_index,
};
pub use token::{Comment, Token, Whitespace};
pub use unicode::{
    CharClass, UNICODE_VERSION, Utf8StreamReader, classify_char, is_ident_char, is_punct_char,
    utf8_char_width,
};
