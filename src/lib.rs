//! Convert UTF-8 source to strict-encoded `.qlex` and `.plex` streams and back.
//!
//! Build a [`Config`] and pass it to [`Lexer::new`], [`PostProcessor::new`], or
//! [`Decoder::new`]. All three engines validate the rules once and reuse a
//! caller-provided [`TokenBuf`] for each stream. The core library requires
//! neither `std` nor a heap.
//!
//! Both stream formats start with [`QlexHeader`]. Use
//! [`Decoder::decode_format`] with [`StreamFormat::Plex`] for the output of
//! [`PostProcessor`]. With `std`, `Lexer::lex_file`,
//! `PostProcessor::process_file` and `Decoder::decode_file` read and write
//! files, which start with the four-byte signature of their format.
//!
//! # Modules
//!
//! - [`config`] defines language rules. [`sentinel`] compiles them for
//!   matching.
//! - [`lexer`] reads source using the character classes and UTF-8 reader in
//!   [`unicode`].
//! - [`post`] matches brackets and inserts layout records.
//! - [`header`] and [`token`] define the records that [`decoder`] reads.
//! - [`error`] describes configuration, lexing, post-processing and decoding
//!   failures.
//!
//! The crate root re-exports the main types. Enable `serde` for configuration
//! formats such as TOML and `std` for standard I/O adapters.

#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]

#[macro_use]
extern crate amplify;
#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "serde")]
#[macro_use]
extern crate serde;
#[macro_use]
extern crate strict_encoding;

pub mod config;
mod cursor;
pub mod decoder;
pub mod error;
pub mod header;
pub mod lexer;
pub mod post;
pub mod sentinel;
pub mod token;
pub mod unicode;

#[cfg(feature = "serde")]
mod serde_impl;
#[cfg(test)]
mod test_support;

pub use config::{
    Bound, BracketKind, BracketSet, BracketSetIter, CommentRules, CommentsConfig, Config, Delim,
    DelimPair, DepthLimit, Limit, MAX_COMMENT_RULES, MAX_FALLBACK_CHARS, MAX_RULE_NAME_LEN,
    MAX_SENTINEL_BYTES, MAX_SENTINEL_CHARS, MAX_STRING_RULES, MaxLen, PostProcessConfig,
    StringConfig, StringRules, TabConfig, WhitespaceConfig, delim_from_str,
};
pub use decoder::Decoder;
pub use error::{
    AsciiNameError, ConfigError, DecodeStreamError, LexDiagnostic, LexError, LexFailure,
    LimitError, PostDiagnostic, PostError, PostFailure, SourcePosition, SourceSpan, UnknownBracket,
};
pub use header::{AsciiGraphic, AsciiName, LangName, QlexHeader, StreamFormat, Version};
pub use lexer::Lexer;
pub use post::{
    DEFAULT_BRACKET_DEPTH, MAX_INDENT_DEPTH, MAX_LEADING_WS_RUNS, PlexToken, PostProcessor,
};
pub use sentinel::{
    CharPattern, MAX_TOP_SENTINELS, Sentinel, SentinelKind, SentinelTable, compile_string_index,
};
pub use token::{Comment, Token, Whitespace};
pub use unicode::{
    CharClass, UNICODE_VERSION, Utf8StreamReader, classify_char, is_ident_char, is_punct_char,
    utf8_char_width,
};

/// Maximum payload size of a string or comment in bytes (1 MiB).
pub const MAX_TOKEN_LEN: usize = 1 << 20;

/// Caller-provided buffer for staging one variable-length token at a time.
pub type TokenBuf = [u8; MAX_TOKEN_LEN];
