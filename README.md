# QLex: no-std no-alloc lexer

**qlex** is a language-agnostic lexical analyzer, bracket and indentation
post-processor, and source decoder for UTF-8 text. Given a declarative language
configuration, it converts source text into a compact, deterministic binary
stream of [strict-encoded] tokens (`.qlex`), optionally runs a second pass that
pairs brackets and inserts layout markers (`.plex`), and reconstructs normalized
UTF-8 source from either stream.

The core library forbids `unsafe` code, requires neither `std` nor an allocator,
uses fixed-capacity [`amplify`] types, and operates within a single
caller-provided 1 MiB scratch buffer (`TokenBuf`).

The development of `qlex` is performed by [UBIDECO Labs](https://ubideco.org),
a part of [InDCS](https://indcs.org).

## Highlights

- **Declarative language rules:** Define line endings (`lf`, `cr`, `lfcr`,
  `crlf`), tab preservation or space expansion, up to 16 delimited string rules (with byte limits,
  character limits, escapes, multiline mode, and common
  indentation stripping), and up to four markers each for single-line,
  multi-line, and documentation comments—either in TOML or directly in Rust via
  `Config`.
- **Unicode-aware scanning:** Longest-match sentinel lookahead splits tokens
  even mid-identifier (e.g. `foo--comment`), classifies remaining scalars into
  identifiers and Unicode 18.0.0 punctuation/symbols (`P*` and `S*`), and
  supports bounded lookahead fallback (`max_len` with `error = false`) to
  distinguish short character literals such as `'a'` from lifetime-like tokens
  such as `'static`.
- **Bracket & layout post-processing (`.plex`):** Pairs delimiters selected from
  28 ASCII and Unicode bracket presets with configurable nesting limits, tracks
  space and tab indentation up to 256 levels, and emits zero-width
  `LogicalNewline`, `Indent`, and `Dedent` records (with optional punctuation
  line continuation). All whitespace and comments are preserved, so decoding
  `.qlex` and `.plex` produces identical normalized text.
- **Confined `no_std` / `no_alloc` execution:** Streams input in 4 KiB chunks
  and writes deterministic little-endian records without heap allocation.
- **Source diagnostics & atomic CLI I/O:** Reports multiple lexical errors in a
  single pass with Unicode-width-aligned excerpts, verifies four-byte `QLEX` and
  `PLEX` file signatures, and stages CLI outputs through temporary files so
  failed conversions never corrupt existing destinations.

## Quick start

Build with Rust `1.100.0` or newer (Rust 2024 edition):

```sh
cargo build --locked
```

Tokenize, post-process, and decode a file using the bundled
[ParselTongue configuration](example/parseltongue.toml):

```sh
work=$(mktemp -d)
printf "x\t= 'λ'--ok\n\r" > "$work/input.pt"

# Produce a raw lexical stream (.qlex) and a post-processed stream (.plex)
cargo run --locked -- lex -c example/parseltongue.toml "$work/input.pt"
cargo run --locked -- lex -p -c example/parseltongue.toml "$work/input.pt"

# Reconstruct normalized UTF-8 source from either file
cargo run --locked -- decode -c example/parseltongue.toml "$work/input.pt.qlex" "$work/from_qlex.pt"
cargo run --locked -- decode -c example/parseltongue.toml "$work/input.pt.plex" "$work/from_plex.pt"
```

Note that normalization options in the language configuration—such as expanding
tabs (`tab.join = true`), unifying line endings, and stripping common multiline
string indentation (`newline-unindent = true`)—determine the exact text produced
by `decode`.

### CLI synopsis

```text
qlex lex    --config <CONFIG.toml> [--post-process] [--max-errors <N>] [--color <WHEN>] <INPUT> [OUTPUT]
qlex decode --config <CONFIG.toml> [--color <WHEN>] <INPUT.qlex|INPUT.plex> [OUTPUT]
```

- `lex` writes `<INPUT>.qlex` by default, or `<INPUT>.plex` with `-p` /
  `--post-process`. It collects up to `--max-errors` lexical errors (default
  `20`) before aborting; post-processing runs only after a clean scan.
- `decode` strips `.qlex` or `.plex` when `OUTPUT` is omitted and refuses to
  overwrite an existing file unless `OUTPUT` is given explicitly.

## Language configuration

A language configuration names the specification, sets its version (checked in
every stream header), and declares lexical and post-processing rules:

```toml
name = "ParselTongue"
version = { major = 1, minor = 0, patch = 0 }

[whitespace]
tab = { spaces = 4, join = true }
cr = true
lf = true
lfcr = true

[strings]
single = { id = 0, delim = "'", limit = "8bit", multiline = false, escape = "\\" }
double = { id = 1, delim = '"', limit = "16bit", multiline = true, escape = "\\" }
tripple = { id = 2, delim = '"""', limit = "20bit", multiline = true, newline-unindent = true, escape = "\\" }

[comments]
singleline = "--"
multiline = { start = "{-", end = "-}" }
doc-singleline = "---"
doc-multiline = { start = "{--", end = "--}" }

[post-process]
brackets = ["(", "[", "{", "[|", "<|", "⟦", "angles", "ceil", "floor"]
max-bracket-depth = "16bit"
indent = true
punct-continuation = true
```

See [`example/parseltongue.toml`](example/parseltongue.toml) and
[`example/rust.toml`](example/rust.toml) for complete configurations.

## Library usage

Construct a `Config` (directly in Rust or via Serde), pass it to `Lexer::new`,
`PostProcessor::new`, or `Decoder::new`, and supply a reusable `TokenBuf`:

```rust
use std::num::NonZeroU32;
use qlex::{Config, Decoder, Lexer, MAX_TOKEN_LEN, PostProcessor, StreamFormat, TokenBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rules = std::fs::read_to_string("example/parseltongue.toml")?;
    let config: Config = toml::from_str(&rules)?;
    let mut buf: Box<TokenBuf> = vec![0; MAX_TOKEN_LEN].into_boxed_slice().try_into().unwrap();

    let lexer = Lexer::new(config)?;
    let mut qlex_bytes = Vec::new();
    lexer.lex_std(b"x = 'ok'\n".as_slice(), &mut qlex_bytes, &mut buf, NonZeroU32::MIN, |_| {})?;

    let post = PostProcessor::new(lexer.into_config())?;
    let mut plex_bytes = Vec::new();
    post.process_std(qlex_bytes.as_slice(), &mut plex_bytes, &mut buf)?;

    let decoder = Decoder::new(post.into_config())?;
    let mut restored = Vec::new();
    decoder.decode_format_std(StreamFormat::Plex, plex_bytes.as_slice(), &mut restored, &mut buf)?;
    assert_eq!(restored, b"x = 'ok'\n");
    Ok(())
}
```

### Cargo features

The default feature set builds both the library and the `qlex` binary (`std`,
`serde`, `cli`). Disable default features for embedded or minimal builds:

| Feature  | Enables                                                                                                         |
|----------|-----------------------------------------------------------------------------------------------------------------|
| *(none)* | `no_std` / `no_alloc` `Lexer`, `PostProcessor`, `Decoder`, fixed-capacity `Config`, and `amplify::io` streaming |
| `serde`  | `Serialize` and `Deserialize` for configuration types (works without `std` or `alloc`)                          |
| `alloc`  | Allocator support in dependencies and `serde`                                                                   |
| `std`    | `alloc`, `std::io::{Read, Write}` stream adapters (`*_std`), and signed file helpers (`*_file`)                 |
| `cli`    | `std`, `serde`, `toml`, `clap`, terminal coloring, and the `qlex` binary                                        |

## Documentation

Detailed manuals and specifications live under [`doc/`](doc/README.md):

| Document                                                | Contents                                                                                                                    |
|---------------------------------------------------------|-----------------------------------------------------------------------------------------------------------------------------|
| [Developer guide](doc/README.md)                        | End-to-end CLI walkthrough, flag reference, exit codes, and diagnostic formatting                                           |
| [Configuration and lexical rules](doc/configuration.md) | TOML schema, sentinel priority, whitespace normalization, string/comment options, bracket presets, and indentation rules    |
| [Library integration](doc/library.md)                   | `std` and heapless `no_std` usage, buffer and stream ownership, bracket stack sizing, and error types                       |
| [Wire format](doc/wire-format.md)                       | `.qlex` and `.plex` binary layout, `QLEX`/`PLEX` file signatures, `QlexHeader`, nibble-packed tags, and byte-level examples |
| [Development and testing](doc/development.md)           | Module map, internal architecture of all three passes, feature test matrix, and compatibility checklist                     |

## Building and testing

```sh
cargo test --locked --all-features
cargo test --locked --no-default-features --lib
cargo doc --locked --no-deps --all-features
```

## License

```text
Designed in 2026 by Dr Maxim Orlovsky <orlovsky@ubideco.org>
Written in 2026 by Dr Maxim Orlovsky <orlovsky@ubideco.org>

Copyright (C) 2026 Laboratories for Ubiquitous Deterministic Computing (UBIDECO),
                   Institute for Distributed and Cognitive Systems (InDCS), Switzerland.
Copyright (C) 2026 Dr Maxim Orlovsky.
All rights under the above copyrights are reserved.
```

Licensed under the Apache License, Version 2.0 (the "License"); you may not use
this file except in compliance with the License. You may obtain a copy of the
License at <http://www.apache.org/licenses/LICENSE-2.0>.

Unless required by applicable law or agreed to in writing, software distributed
under the License is distributed on an "AS IS" BASIS, WITHOUT WARRANTIES OR
CONDITIONS OF ANY KIND, either express or implied. See the License for the
specific language governing permissions and limitations under the License.

[strict-encoded]: https://github.com/strict-types/strict-encoding
[`amplify`]: https://github.com/rust-amplify/rust-amplify
