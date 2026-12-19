# Library integration

[Developer guide](README.md) · [Configuration](configuration.md) · [Wire format](wire-format.md)

Pick a feature set, construct a `Config`, then reuse a `Lexer` or `Decoder` for
each complete input stream. The crate root [re-exports the public types](../src/lib.rs).
For example, `qlex::config::Config` and `qlex::Config` refer to the same type.
See the [module guide](development.md#find-a-type) for the source layout.

## Choose features

The default build enables `std`, `serde` and `cli`. Disable defaults to select
only the pieces your application uses.

| Feature | What it enables |
| --- | --- |
| No features | Core lexer, decoder, strict encoding, fixed-capacity configuration and `amplify::io` streams |
| `serde` | Configuration serialization and deserialization, including without `std` or `alloc` |
| `alloc` | Allocation support in dependencies, including Serde when enabled |
| `std` | `alloc` and adapters for `std::io::Read` and `std::io::Write` |
| `cli` | `std`, `serde`, TOML parsing and the `clap` binary |

Serde handles the language configuration. The lexer and decoder use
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

Run this example with [parseltongue.toml](../parseltongue.toml) in the working
directory. It keeps the small outputs in memory so you can inspect them.

```rust
use qlex::{Config, Decoder, Lexer, MAX_TOKEN_LEN, TokenBuf};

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
    let written = lexer.lex_std(source.as_bytes(), &mut wire, &mut buf)?;
    assert_eq!(written, wire.len() as u64);

    let decoder = Decoder::new(lexer.into_config())?;
    let mut restored = Vec::new();
    decoder.decode_std(wire.as_slice(), &mut restored, &mut buf)?;
    assert_eq!(restored, "x    = 'λ'--ok\n".as_bytes());
    Ok(())
}
```

For larger inputs, pass a `BufReader<File>` and a `BufWriter<File>` as in
[the CLI](../src/main.rs). Each method takes the streams by value. Pass mutable
references to keep using them after the call.

## Use fixed storage without a heap

Set `qlex = { path = "../qlex", default-features = false }`. The following
functions build a configuration and encode source using only qlex and `core`.
The caller supplies both the output slice and scratch space.

```rust
use qlex::{
    CommentsConfig, Config, ConfigError, LangName, LexError, Lexer,
    TokenBuf, Version, delim_from_str,
};

pub fn make_lexer() -> Result<Lexer, ConfigError> {
    Lexer::new(Config {
        name: LangName::try_from_str("Mini")?,
        version: Version::new(1, 0, 0),
        whitespace: Default::default(),
        strings: Default::default(),
        comments: CommentsConfig {
            singleline: Some(delim_from_str("#")?),
            ..Default::default()
        },
    })
}

pub fn encode(
    lexer: &Lexer,
    input: &[u8],
    output: &mut [u8],
    scratch: &mut TokenBuf,
) -> Result<u64, LexError> {
    lexer.lex(input, output, scratch)
}
```

If `encode` returns `Ok(n)`, pass `&output[..n as usize]` to
`Decoder::decode`. Unused trailing capacity would be
interpreted as more records. The [fixed-buffer integration test](../tests/parseltongue_roundtrip.rs)
shows both directions over `amplify::io::Cursor`.

## Ownership and stream boundaries

- `Lexer::new` and `Decoder::new` take ownership of `Config` and validate it.
  Use `config()` to borrow it, `into_config()` to recover it, or clone it before
  construction to keep a lexer and decoder alive together.
- `lex` and `decode` accept `amplify::io::traits::{Read, Write}` implementations.
  `lex_std` and `decode_std` wrap standard streams in `StdIo`. Successful calls flush
  the writer and return the number of **output bytes** as `u64`.
- `TokenBuf` is `[u8; 1 << 20]`. Reserve one per concurrent operation. Reuse it
  across sequential calls. On small stacks, pass storage owned by the application
  or allocate on the heap as above. A writer still needs separate storage.
- Each call consumes one complete stream through EOF. On a persistent connection,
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
| `LexError` | Check UTF-8, unterminated literals or comments, run lengths and repeated tags. |
| `DecodeStreamError` | Check the header, configured subtypes, length prefixes, UTF-8 and payload restrictions. |

Match on [the error variants](../src/error.rs) for programmatic handling.
`DecodeStreamError::Decode` wraps strict decoding failures. Both engines can
report I/O errors. A failed call may already have written a prefix, including
the header. Discard that output or stage it until the call succeeds.
