//! Single-pass conversion of `.qlex` records to `.plex`.
//!
//! [`PostProcessor`] matches configured delimiters and optionally inserts
//! layout records before physical whitespace. Non-bracket tokens keep their
//! lexical encodings. One caller-owned [`TokenBuf`] holds the current payload.

#![allow(clippy::result_large_err)] // Header errors preserve inline names without alloc.

mod machine;
mod reader;
mod token;
#[cfg(test)]
mod tests;

use amplify::confined::U32MAX;
#[cfg(feature = "std")]
use amplify::io::StdIo;
use amplify::io::traits::{Read, Write};
use strict_encoding::{StrictEncode, StrictWriter};

use self::machine::{Output, PushdownMachine, with_stack};
use self::reader::Reader;
pub use self::token::PlexToken;
use crate::decoder::flush_retry_interrupted;
use crate::{Config, ConfigError, PostFailure, SentinelTable, TokenBuf};

/// Maximum number of simultaneously open brackets in [`PostProcessor::new`].
pub const DEFAULT_BRACKET_DEPTH: u16 = 256;
/// Maximum number of indentation levels above the base column.
pub const MAX_INDENT_DEPTH: usize = 256;
/// Maximum number of alternating space and tab runs buffered for layout.
pub const MAX_LEADING_WS_RUNS: usize = 256;

/// A reusable, heap-free filter for validated lexical streams.
///
/// The smaller of `MAX_BRACKET_DEPTH` and the configuration's
/// [`max_bracket_depth`](crate::PostProcessConfig::max_bracket_depth) limits
/// simultaneous openers. Indentation uses a separate stack.
#[derive(Clone, PartialEq, Eq, Debug, Getters)]
pub struct PostProcessor<const MAX_BRACKET_DEPTH: u16 = DEFAULT_BRACKET_DEPTH> {
    /// Validated language configuration.
    config: Config,
    #[getter(skip)]
    sentinels: SentinelTable,
}

impl PostProcessor {
    /// Compile the rules with the default bracket stack capacity.
    pub fn new(config: Config) -> Result<Self, ConfigError> { Self::with_max_depth(config) }
}

impl<const MAX_BRACKET_DEPTH: u16> PostProcessor<MAX_BRACKET_DEPTH> {
    /// Compile the rules with a caller-selected bracket stack capacity.
    pub fn with_max_depth(config: Config) -> Result<Self, ConfigError> {
        let sentinels = SentinelTable::compile(&config)?;
        Ok(Self { config, sentinels })
    }

    /// Recover the configuration for use in another stage.
    pub fn into_config(self) -> Config { self.config }

    /// Validate one `.qlex` input and write a `.plex` stream. Returns the
    /// number of bytes written after flushing. Discard partial output on
    /// failure.
    ///
    /// The stack holds 13 bytes per opener, rounded up to a power of two
    /// (at most 65,535 slots). Budget about 832 KiB at full capacity in
    /// addition to the caller's token buffer.
    pub fn process<R: Read, W: Write>(
        &self,
        input: R,
        output: W,
        buf: &mut TokenBuf,
    ) -> Result<u64, PostFailure> {
        let reader = Reader::new(input, &self.config, &self.sentinels, buf)?;
        let mut writer = StrictWriter::stream::<U32MAX>(output);
        self.config.header().strict_encode(&mut writer)?;
        let rules = self.config.post_process;
        let limit = if rules.brackets.is_empty() {
            0
        } else {
            MAX_BRACKET_DEPTH.min(rules.max_bracket_depth.as_u16())
        };

        with_stack(limit, |stack| {
            let mut machine = PushdownMachine::new(reader, &self.config, stack);
            while let Some(output) = machine.next() {
                match output? {
                    Output::Insert(token) => {
                        token.strict_encode(&mut writer)?;
                    }
                    Output::Copy(token, len) => {
                        token.strict_encode(&mut writer)?;
                        let payload = &machine.input.buf[..len];
                        if let Some(text) = self.sentinels.text(&self.config, token, payload) {
                            text.strict_encode(&mut writer)?;
                        }
                    }
                }
            }
            Ok(())
        })?;

        let mut writer = writer.unbox();
        flush_retry_interrupted(&mut writer)?;
        Ok(u64::from(writer.count_u32()))
    }

    /// Standard I/O adapter for [`Self::process`].
    #[cfg(feature = "std")]
    pub fn process_std<R: std::io::Read, W: std::io::Write>(
        &self,
        input: R,
        output: W,
        buf: &mut TokenBuf,
    ) -> Result<u64, PostFailure> {
        self.process(StdIo::new(input), StdIo::new(output), buf)
    }

    /// Converts a `.qlex` file into a `.plex` file. The input must start
    /// with the `QLEX` signature and the output starts with `PLEX`. Only
    /// files have signatures. Buffers both files and returns the number of
    /// bytes written.
    #[cfg(feature = "std")]
    pub fn process_file(
        &self,
        input: &std::fs::File,
        output: &std::fs::File,
        buf: &mut TokenBuf,
    ) -> Result<u64, PostFailure> {
        use std::io::{BufReader, BufWriter};

        use crate::{DecodeStreamError, StreamFormat};

        StreamFormat::Qlex.expect_magic(input)?;
        let format = StreamFormat::Plex;
        format
            .write_magic(output)
            .map_err(DecodeStreamError::from)?;
        let written = self.process_std(BufReader::new(input), BufWriter::new(output), buf)?;
        Ok(written + format.magic().len() as u64)
    }
}
