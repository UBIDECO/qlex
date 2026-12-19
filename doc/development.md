# Developing qlex

[Developer guide](README.md) · [Configuration](configuration.md) · [Wire format](wire-format.md)

## Follow a conversion through the code

[main.rs](../src/main.rs) handles the command line, TOML and file replacement.
The [library](../src/lib.rs) works with streams and owns no file paths.
Both targets forbid unsafe code.

### Find a type

Each module directory contains a `mod.rs` entry point alongside its
submodules. For example, `src/config/mod.rs` re-exports `Limit` from
`src/config/limit.rs`. Import it as `qlex::config::Limit` or `qlex::Limit`.

| Entry point | Related implementations |
| --- | --- |
| [Configuration and comments](../src/config/mod.rs) | [Delimiters](../src/config/delim.rs), [limits](../src/config/limit.rs), [string rules](../src/config/strings.rs) and [whitespace](../src/config/whitespace.rs) |
| [Header and version](../src/header/mod.rs) | [Language names and rule keys](../src/header/name.rs) and their [graphic ASCII charset](../src/header/charset.rs) |
| [Serde implementations](../src/serde_impl/mod.rs) | Limits, names and string rule maps, plus [required and optional delimiter adapters](../src/serde_impl/delim.rs) |

### Compile the configuration

The `serde` feature enables derives on the configuration types and compiles
the private `serde_impl` module for custom representations. `Limit`
serializes transparently through Serde's `NonZeroU32` implementation.
Nonzero values can still exceed the 1 MiB token buffer. The deserializer
checks this upper bound and accepts [text shortcuts](configuration.md#byte-limits)
in human-readable formats. It reads a typed `NonZeroU32` in other formats.

`StringRules` keeps entries sorted by name in fixed-capacity storage.
`StringRules::insert` replaces an existing name. Both
`StringRules::try_from_entries` and the Serde map visitor reject duplicates.

[sentinel.rs](../src/sentinel.rs) validates the rules and converts markers to
`CharPattern` values. `SentinelTable::compile` sorts opening markers by
decreasing character count. It includes escapes and closing markers when
computing the maximum lookahead, even though they only apply inside a token.
Both engines keep the table so they can make the same decision when a
short string opener falls back to punctuation or identifier text. The table
maps each four-bit string ID to a position in the sorted rules. A position
can change when another rule is inserted, so use the ID on the wire.

### Lex source

1. [lexer/mod.rs](../src/lexer/mod.rs) writes the [header](../src/header/mod.rs).
   [unicode.rs](../src/unicode.rs) reads through a `LargeReader` in 4 KiB
   chunks and retains incomplete UTF-8 sequences between reads.
2. [`LookaheadScanner`](../src/lexer/scanner.rs) buffers the longest marker
   and any extra lookahead needed for `max_len.error = false`. The largest
   probe spans 304 scalars for two 16-scalar delimiters and 16 escaped
   characters, each with a 16-scalar escape prefix. When scanning an identifier
   or punctuation run, the lexer checks for a sentinel before consuming each
   additional scalar. This is where
   `foo--note` splits.
3. A `ConfinedWriter` stages variable-length payloads in the caller's buffer.
   [`unindent_in_place`](../src/lexer/unindent.rs) can shrink or expand a
   string when a removed indent ends inside a tab. The final length determines
   the value written in the prefix. The rule limit determines its width.
4. The lexer checks the tag against its predecessor. For valid input,
   `emit_token` calls the [token encoder](../src/token.rs) and writes the
   length and payload through `StrictWriter<LargeWriter<_>>`.

The scanner tracks byte offsets and editor line and column numbers when
it consumes characters. Malformed UTF-8 ends the lookahead window so valid
characters before it are handled first. An oversized token stops filling
the buffer but continues to its normal boundary, respecting escapes. A
forbidden newline ends a single-line string and remains available to the
whitespace scanner. Unterminated tokens point back to their opening marker.
If the token already had a diagnostic, reaching EOF skips this secondary
message so the callback never jumps back to an earlier position.

`Scan::error` delivers each diagnostic and enforces the caller's limit.
The [CLI renderer](../src/diagnostics.rs) uses a separate file handle to
read a bounded excerpt around the offending span. The library needs no
file access, list of diagnostics or source line buffer.

### Decode a stream

[decoder/mod.rs](../src/decoder/mod.rs) checks the header first. At each record
boundary it probes for a tag byte. The [stream helpers](../src/decoder/stream.rs)
pass that byte back through `PrependByte` to `Token::strict_decode`.
This distinguishes clean EOF from a truncated whitespace count. At the
exact `u32::MAX` input limit, both engines probe the underlying reader once
more to detect trailing data.

The decoder rejects repeated tags, resolves the subtype and checks payload
bounds and UTF-8. It [validates the text against the rules](../src/decoder/validate.rs)
before writing source to a `LargeWriter`. It inserts configured delimiters
and renders whitespace counts. The [error enums](../src/error.rs) distinguish
configuration, lexical, strict decoding and stream failures.

## Test a change

Run commands from the repository root. Unit tests live beside the code.
The [shared fixtures](../src/test_support.rs) build the ParselTongue rules
and provide a scratch buffer. The [Serde tests](../src/serde_impl/tests/mod.rs)
exercise the adapters without a heap. The [TOML tests](../src/serde_impl/tests/toml_config.rs)
also check the CLI configuration against the programmatic fixture.
The [integration suite](../tests/parseltongue_roundtrip.rs) uses the public
API and runs the binary against temporary files when `cli` is enabled.

```sh
cargo test --locked --all-features
cargo test --locked --no-default-features --features serde --lib serde_impl
cargo test --locked --lib exact_wire_bytes
cargo test --locked --test parseltongue_roundtrip
cargo doc --locked --no-deps --all-features
```

Open `target/doc/qlex/index.html` to browse the generated API reference.
To exercise each feature profile with Clippy and rustdoc warnings treated as
errors, run this in a POSIX shell with the Clippy component installed.

```sh
(
    set -e
    check_qlex_profile() {
        cargo check --locked --all-targets "$@"
        cargo build --locked "$@"
        cargo clippy --locked --all-targets "$@" -- -D warnings
        RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps "$@"
        cargo test --locked "$@"
    }

    check_qlex_profile --no-default-features
    check_qlex_profile --no-default-features --features serde
    check_qlex_profile --no-default-features --features alloc
    check_qlex_profile --no-default-features --features std
    check_qlex_profile --no-default-features --features alloc,serde
    check_qlex_profile --no-default-features --features std,serde
    check_qlex_profile --all-features
)
```

## Review a format or rule change

| Change | Checks to add or update |
| --- | --- |
| New delimiter or escape | Test shared prefixes, adjacency to punctuation and matches split across input reads. |
| New token subtype | Check tag uniqueness, exact encoded bytes, unknown tags and repeated tags in both directions. |
| Different payload bound | Test the limit and one byte over it. Exercise prefix transitions at 255/256 and 65,535/65,536 bytes. |
| Whitespace or unindent changes | Verify both tab modes, mixed line endings, partial tabs and the reconstructed source. |
| Unicode table update | Update `UNICODE_VERSION` with the ranges and test characters on category boundaries. |
| File handling changes | Verify failed conversions preserve existing output and leave no temporary files. |

For a language change that alters decoding, assign a new language version and
retain the rules needed for old files. For example, increasing a rule's limit
from 255 to 256 changes the encoding of **every** string using that ID. Keep
an exact-byte fixture alongside round-trip tests so matching mistakes in the
encoder and decoder cannot hide a compatibility break.
