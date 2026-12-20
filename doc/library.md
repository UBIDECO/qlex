# Library integration

[Developer guide](README.md) · [Configuration](configuration.md) · [Wire format](wire-format.md)

Pick a feature set, construct a `Config`, then reuse a `Lexer`, `PostProcessor`
or `Decoder` for each complete input stream. The crate root
[re-exports the public types](../src/lib.rs).
For example, `qlex::config::Config` and `qlex::Config` refer to the same type.
See the [module guide](development.md#find-a-type) for the source layout.

## Choose features

The default build enables `std`, `serde` and `cli`. Disable defaults to select
only the pieces your application uses.

| Feature | What it enables |
| --- | --- |
| No features | Lexer, post-processor, decoder, strict encoding, fixed-capacity configuration and `amplify::io` streams |
| `serde` | Configuration serialization and deserialization, including without `std` or `alloc` |
| `alloc` | Allocation support in dependencies, including Serde when enabled |
| `std` | `alloc` and adapters for `std::io::Read` and `std::io::Write` |
| `cli` | `std`, `serde`, TOML parsing, `clap` and Unicode display widths for diagnostics |

Serde handles the language configuration. All stages use
[`strict_encoding` for the token stream](wire-format.md) in every feature profile.

## Use standard Rust I/O

For a crate next to the qlex checkout, add these dependencies. Adjust the path
to your checkout. The application calls `toml::from_str` directly, so it
declares its own `toml` dependency.

```toml
[dependencies]
qlex = { path = "../qlex", default-features = false, features = ["std", "serde"] }
toml = "1.0"
```

Run this example with [parseltongue.toml](../example/parseltongue.toml) in the working
directory. It keeps the small outputs in memory so you can inspect them.

```rust
use std::num::NonZeroU32;
use qlex::{Config, Decoder, Lexer, MAX_TOKEN_LEN, PostProcessor, StreamFormat, TokenBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rules = std::fs::read_to_string("parseltongue.toml")?;
    let config: Config = toml::from_str(&rules)?;
    let lexer = Lexer::new(config)?;
    let mut buf: Box<TokenBuf> = vec![0; MAX_TOKEN_LEN]
        .into_boxed_slice()
        .try_into()
        .expect("allocated exactly one token buffer");

    let source = "x\t= 'λ'--ok\n\r";
    let mut wire = Vec::new();
    let max_errors = NonZeroU32::new(20).unwrap();
    let written = lexer.lex_std(source.as_bytes(), &mut wire, &mut buf, max_errors, |d| {
        let start = d.span.start;
        eprintln!("{}:{}: {}", start.line, start.column, d.error.display_with(lexer.config()));
    })?;
    assert_eq!(written, wire.len() as u64);

    let processor = PostProcessor::new(lexer.into_config())?;
    let mut plex = Vec::new();
    processor.process_std(wire.as_slice(), &mut plex, &mut buf)?;

    let decoder = Decoder::new(processor.into_config())?;
    let mut restored = Vec::new();
    decoder.decode_std(wire.as_slice(), &mut restored, &mut buf)?;
    assert_eq!(restored, "x    = 'λ'--ok\n".as_bytes());
    let mut from_plex = Vec::new();
    decoder.decode_format_std(StreamFormat::Plex, plex.as_slice(), &mut from_plex, &mut buf)?;
    assert_eq!(from_plex, restored);
    Ok(())
}
```

For larger inputs, pass a `BufReader<File>` and a `BufWriter<File>` as in
[the CLI](../src/main.rs). Each method takes the streams by value. Pass mutable
references to keep using them after the call.

To read and write the files of the CLI, call `Lexer::lex_file`,
`PostProcessor::process_file` and `Decoder::decode_file`. They take a
`&std::fs::File` wherever the [four-byte file signature](wire-format.md#file-signature)
belongs, write and check it, and buffer the file themselves. `decode_file`
picks the format from the signature. These functions need the `std`
feature. A stream never has a signature. It begins directly with the
language name length.

## Post-process a stream

Pass the complete output of `Lexer::lex` to
`PostProcessor::process(input, output, scratch)`. The processor applies
[`config.post_process`](configuration.md#post-processing) to the tokens
and preserves the `QlexHeader` returned by `Config::header()`. With the
default rules both streams are byte-for-byte identical.

`PostProcessor::new(config)` allows up to 256 open brackets.
Use `PostProcessor::<1024>::with_max_depth(config)` for a different capacity.
The effective bound is the smaller of this `u16` capacity and
`config.post_process.max_bracket_depth`. Budget stack space for opening
bracket locations in addition to the token buffer. At the maximum depth
of 65,535 the bracket stack uses about 832 KiB. Indentation has a separate limit
of 256 levels. The processor can buffer up to 256 alternating runs of
leading spaces and tabs plus one newline record.

`Decoder::decode` and `decode_std` expect lexical records (`StreamFormat::Qlex`).
For post-processed input, call
`decode_format(StreamFormat::Plex, input, output, scratch)` or the
corresponding `decode_format_std` method.
The decoder expands paired brackets, checks layout balance and reproduces
the preserved whitespace. It accepts the full configured bracket depth
using a 65,535-byte stack for `StreamFormat::Plex` input.

## Use fixed storage without a heap

Set `qlex = { path = "../qlex", default-features = false }`. The following
functions build a configuration and encode source using only qlex and `core`.
The caller supplies both the output slice and scratch space.

```rust
use core::num::NonZeroU32;
use qlex::{
    BracketSet, CommentsConfig, Config, ConfigError, LangName, LexDiagnostic,
    LexFailure, Lexer, PostProcessConfig, TokenBuf, Version, delim_from_str,
};

pub fn make_lexer() -> Result<Lexer, ConfigError> {
    Lexer::new(Config {
        name: LangName::try_from_str("Mini")?,
        version: Version::new(1, 0, 0),
        whitespace: Default::default(),
        strings: Default::default(),
        comments: CommentsConfig {
            singleline: delim_from_str("#")?.into(),
            ..Default::default()
        },
        post_process: PostProcessConfig {
            brackets: BracketSet::STANDARD,
            indent: true,
            ..Default::default()
        },
    })
}

pub fn encode(
    lexer: &Lexer,
    input: &[u8],
    output: &mut [u8],
    scratch: &mut TokenBuf,
    report: impl FnMut(LexDiagnostic),
) -> Result<u64, LexFailure> {
    lexer.lex(input, output, scratch, NonZeroU32::MIN, report)
}
```

If `encode` returns `Ok(n)`, pass `&output[..n as usize]` to
`Decoder::decode` or `PostProcessor::process`. Unused trailing capacity
would be interpreted as more records. In this example, post-processing
pairs `()`, `[]` and `{}` and marks indentation. Set `post_process` to
`Default::default()` for an inactive configuration. See the
[fixed-buffer integration test](../tests/parseltongue_roundtrip.rs) for
streaming with `amplify::io::Cursor`.

Each `CommentsConfig` field is a `CommentRules` list. Use `Default::default()`
for no markers, `.into()` on one marker, and `push` to add up to four markers
in wire order. A `Comment` variant holds the zero-based index of its marker,
as in `Comment::SingleLine(u2::ZERO)`.
When constructing a `StringConfig`, use `max_len: None` for byte limits alone
or `Some(MaxLen { chars: 1, error: false })` for short-literal matching.

When constructing `Whitespace` directly, pass a `core::num::NonZeroU8`.
For example, `Whitespace::Spaces(NonZeroU8::MIN)` represents a single
space. The `count()` method returns a `u8`.

## Ownership and stream boundaries

- Each constructor takes ownership of `Config` and validates it.
  Use `config()` to borrow it, `into_config()` to recover it, or clone it before
  construction to keep a lexer and decoder alive together.
- `lex`, `process` and `decode` accept `amplify::io::traits::{Read, Write}`
  implementations. The `_std` variants wrap standard streams in `StdIo`.
  Successful calls flush the writer and return the number of **output bytes**
  as `u64`.
- `TokenBuf` is `[u8; 1 << 20]`. Reserve one per concurrent operation. Reuse it
  across sequential calls. On small stacks, pass storage owned by the application
  or allocate on the heap as above. A writer still needs separate storage.
- Successful calls consume one complete stream through EOF. On a persistent connection,
  supply a reader bounded to exactly one message. Calling `lex` once per network
  chunk would insert a header for every chunk and lose lookahead across chunks.
- Each input and output is independently capped at `u32::MAX` bytes. A valid
  input can still overflow the output, for example when token tags and lengths
  add overhead. A short output slice can fail sooner.

## Handle errors

| Error | Where to look |
| --- | --- |
| `AsciiNameError`, `LimitError` | Validate the name charset and byte limits when constructing rules. |
| `ConfigError` | Check duplicate string IDs, marker collisions, tab widths and newline settings. |
| `LexDiagnostic` | Inspect the `LexError` and the offending `SourceSpan`. |
| `LexFailure` | Inspect the diagnostic count, error limit status or fatal stream error. |
| `PostFailure` | Check the first `PostDiagnostic`, input decoding error or I/O failure. |
| `DecodeStreamError` | Check the selected format, language, version, subtypes, payloads and bracket or indentation balance. |

Both `lex` and `lex_std` take two arguments after the scratch buffer, a
`NonZeroU32` error limit and an `FnMut(LexDiagnostic)` callback. Each source
error is delivered as soon as it is detected. A limit of `NonZeroU32::MIN`
stops at the first diagnostic. This replaces the previous three-argument API.

Both `LexError` and `DecodeStreamError` support `display_with(config)`.
Pass the configuration used for that stream to show the string rule name,
such as `single`. Plain `Display` uses generic string descriptions. The
structured errors retain the original tags and IDs for programmatic use.

Each lexical diagnostic contains an owned `error` and a half-open `span`. The
`start` and `end` positions record a zero-based byte `offset` and one-based
`line` and `column`. Columns count Unicode scalars, with one column per tab
or malformed UTF-8 sequence. CRLF counts once and lone CR and LF each count
once, independently of the language rules. Positions refer to the original
input and exclude read-ahead.

After a diagnostic, the lexer stops writing and continues checking the
remaining source. `LexFailure::Reported { count, limit_reached }` gives the
number of callbacks and whether the limit stopped scanning. A read, write
or flush failure returns `LexFailure::Fatal` immediately. The reader may
already have buffered bytes beyond the last diagnostic.

`PostFailure::Diagnostic` contains a `PostDiagnostic` with a `PostError`
and half-open `span` in the normalized source. A mismatched closing
bracket also has an `opener` span. Processing stops at the first error.

Match on [the error variants](../src/error/mod.rs) for programmatic handling.
`DecodeStreamError::Decode` wraps strict decoding failures. All stages can
report I/O errors. A failed call may already have written a prefix, including
the header. Discard that output or stage it until the call succeeds.
