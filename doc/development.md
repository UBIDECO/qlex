# Developing qlex

[Developer guide](README.md) · [Configuration](configuration.md) · [Wire format](wire-format.md)

## Follow a conversion through the code

[main.rs](../src/main.rs) handles the command line, TOML and file replacement.
The [library](../src/lib.rs) works with streams and owns no file paths.
Both targets forbid unsafe code.

### Compile the configuration

[config.rs](../src/config.rs) keeps string rules sorted by name in a
fixed-capacity collection. `StringRules::insert` replaces an existing name.
Use `StringRules::try_from_entries` if duplicates should fail. The Serde
visitor also rejects duplicate names while loading rules.

[sentinel.rs](../src/sentinel.rs) validates the rules and converts markers to
`CharPattern` values. `SentinelTable::compile` sorts opening markers by
decreasing character count. It includes escapes and closing markers when
computing the maximum lookahead, even though they only apply inside a token.
The lexer keeps the table. The decoder keeps the mapping from each four-bit
string ID to a position in the sorted rules. A position can change when
another rule is inserted, so use the ID on the wire.

### Lex source

1. [lexer.rs](../src/lexer.rs) writes the [header](../src/header.rs).
   [unicode.rs](../src/unicode.rs) reads through a `LargeReader` in 4 KiB
   chunks and retains incomplete UTF-8 sequences between reads.
2. `LookaheadScanner` keeps up to 16 Unicode scalars available. When scanning
   an identifier or punctuation run, the lexer checks for a sentinel before
   consuming each additional scalar. This is where `foo--note` splits.
3. A `ConfinedWriter` stages variable-length payloads in the caller's buffer.
   `unindent_in_place` can shrink or expand a string when a removed indent
   ends inside a tab. The final length determines the value written in the
   prefix. The rule limit determines its width.
4. `emit_token_tag` rejects a repeated tag and calls the [token encoder](../src/token.rs).
   The lexer writes any length and payload through `StrictWriter<LargeWriter<_>>`.

### Decode a stream

[decoder.rs](../src/decoder.rs) checks the header first. At each record
boundary it probes for a tag byte, then passes that byte back through
`PrependByte` to `Token::strict_decode`. This distinguishes clean EOF from a
truncated whitespace count. At the exact `u32::MAX` input limit, both engines
probe the underlying reader once more to detect trailing data.

The decoder enforces tag adjacency, resolves the subtype, checks payload
bounds and UTF-8, then writes source to a `LargeWriter`. It inserts configured
delimiters and renders whitespace counts. The [error enums](../src/error.rs)
distinguish configuration, lexical, strict decoding and stream failures.

## Test a change

Run commands from the repository root. Unit tests live beside the code.
The [integration suite](../tests/parseltongue_roundtrip.rs) uses the public
API and runs the binary against temporary files when `cli` is enabled.

```sh
cargo test --locked --all-features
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
