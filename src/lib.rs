//! Deterministic, confined, strict-encoded streaming lexer and source decoder.

#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]

#[macro_use]
extern crate amplify;
#[cfg(feature = "alloc")]
extern crate alloc;

/// Maximum byte length of any single string or comment token: 1 MiB (`2^20 = 1,048,576` bytes).
pub const MAX_TOKEN_LEN: usize = 1 << 20;

/// Consumer-provided reusable fixed-size 1 MiB buffer for staging variable-length token payloads.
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
    delim_from_str, CommentsConfig, Config, Delim, DelimPair, Limit, StringConfig, StringRules,
    TabConfig, WhitespaceConfig, MAX_RULE_NAME_LEN, MAX_SENTINEL_BYTES, MAX_SENTINEL_CHARS,
    MAX_STRING_RULES,
};
pub use decoder::Decoder;
pub use error::{AsciiNameError, ConfigError, DecodeStreamError, LexError, LimitError};
pub use header::{AsciiGraphic, AsciiName, LangName, QlexHeader, Version};
pub use lexer::Lexer;
pub use sentinel::{
    compile_string_index, CharPattern, Sentinel, SentinelKind, SentinelTable, MAX_TOP_SENTINELS,
};
pub use token::{Comment, Token, Whitespace};
pub use unicode::{
    classify_char, is_ident_char, is_punct_char, utf8_char_width, CharClass, Utf8StreamReader,
    UNICODE_VERSION,
};
