# Developing qlex

[Developer guide](README.md) · [Configuration](configuration.md) · [Wire format](wire-format.md)

## Follow a conversion through the code

[main.rs](../src/main.rs) handles the command line, TOML and file replacement.
It checks the [file signature](wire-format.md#file-signature) against the
input extension. The [library](../src/lib.rs) works with streams starting
at the language header. With `std`, its `lex_file`, `process_file` and
`decode_file` functions also write and check the signature of a file.
Both targets forbid unsafe code.

### Find a type

Each module directory contains a `mod.rs` entry point alongside its
submodules. For example, `src/config/mod.rs` re-exports `Limit` from
`src/config/limit.rs`. Import it as `qlex::config::Limit` or `qlex::Limit`.

| Entry point | Related implementations |
| --- | --- |
| [Configuration and comments](../src/config/mod.rs) | [Delimiters](../src/config/delim.rs), [limits](../src/config/limit.rs), [string rules](../src/config/strings.rs) and [whitespace](../src/config/whitespace.rs) |
| [Header and version](../src/header/mod.rs) | Both formats use `QlexHeader`. Language names and string rule keys use Amplify’s confined heapless ASCII strings. |
| [Post-processing](../src/post/mod.rs) | [Bracket presets and rules](../src/config/post.rs) and [layout and bracket records](../src/post/token.rs) |
| [Serde implementations](../src/serde_impl/mod.rs) | Limits, string rules, [delimiters](../src/serde_impl/delim.rs) and [bracket names and sets](../src/serde_impl/post.rs) |

### Compile the configuration

The `serde` feature enables derives on the configuration types and compiles
the private `serde_impl` module for custom representations. `Limit` and
`DepthLimit` are the same `Bound` type with different upper bounds. It
serializes transparently through Serde's `NonZeroU32` implementation.
The deserializer checks the upper bound and accepts [text shortcuts](configuration.md#byte-limits)
in human-readable formats. It reads a typed `NonZeroU32` in other formats.

`StringRules` keeps entries sorted by name in fixed-capacity storage.
`StringRules::insert` replaces an existing name. Both
`StringRules::try_from_entries` and the Serde map visitor reject duplicates.

[sentinel.rs](../src/sentinel.rs) validates the rules and converts markers to
`CharPattern` values. `SentinelTable::compile` sorts opening markers by
decreasing character count. It includes escapes and closing markers when
computing the maximum lookahead, even though they only apply inside a token.
All three stages keep the table so they can make the same decision when a
short string opener falls back to punctuation or identifier text. The table
maps each four-bit string ID to a position in the sorted rules. A position
can change when another rule is inserted, so use the ID on the wire.

`BracketSet` represents [enabled pairs](configuration.md#bracket-presets)
as bits indexed by `BracketKind`. Serde accepts opening characters and
pair names, checks for duplicates and writes opening characters in ID order. Non-human-readable formats use a `u32`
mask. Bracket selection leaves sentinel priority unchanged.

### Lex source

1. [lexer/mod.rs](../src/lexer/mod.rs) writes the [`QlexHeader`](../src/header/mod.rs)
   from `Config::header()`.
   [unicode.rs](../src/unicode.rs) reads through a `LargeReader` in 4 KiB
   chunks and retains incomplete UTF-8 sequences between reads.
2. [`LookaheadScanner`](../src/lexer/scanner.rs) buffers the longest marker
   and any extra lookahead needed for `max_len.error = false`. The largest
   probe spans 304 scalars for two 16-scalar delimiters and 16 escaped
   characters, each with a 16-scalar escape prefix. The lexer checks for a
   sentinel before consuming each additional identifier scalar. This is where
   `foo--note` splits. Each punctuation scalar outside a matched sentinel
   becomes one `Token::Punct(char)`.
3. A `ConfinedWriter` stages variable-length payloads in the caller's buffer.
   [`unindent_in_place`](../src/lexer/unindent.rs) can shrink or expand a
   string when a removed indent ends inside a tab. The final length determines
   the value written in the prefix. The rule limit determines its width.
4. The lexer rejects repeated tags except `Punct`. For valid input, it
   strict-encodes the `Token` and then any staged payload as a
   [`Text`](../src/token.rs) into a `StrictWriter::stream`. The length prefix
   of a `Text` is as wide as that of a string confined to the limit of its
   token. Punctuation goes straight to the writer without staging in the
   token buffer.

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

### Read a binary stream

The post-processor and decoder share a [stream reader](../src/decoder/stream.rs).
It verifies the language and version before reading records. At each record boundary it probes for a tag. The caller passes
the tag back through `PrependByte` to `Token::strict_decode` with
`read_token` or to `PlexToken::strict_decode` with `read_plex`. This
distinguishes clean EOF from a truncated record. At exactly `u32::MAX` input bytes, the
reader probes once more for trailing data.

`QlexHeader`, `PlexToken`, `BracketKind` and `Whitespace` derive
`StrictEncode` and `StrictDecode`. The lexical `Token` implementation packs
the token family and subtype into one byte. A derived outer enum would
write a separate byte for each nested subtype.

The reader checks [tag restrictions](wire-format.md#validation-and-framing)
and [validates payloads](../src/decoder/validate.rs) against the active rules.
The next read can overwrite any identifier, comment or string in `TokenBuf`.

### Post-process tokens

With `lex -p`, the CLI stages the raw lexical stream in a private temporary
file, rewinds it and passes it to [`PostProcessor`](../src/post/mod.rs).
`process_file` checks its `QLEX` signature and writes `PLEX`. The processor’s
[reader](../src/post/reader.rs) tracks positions in the normalized source
for diagnostics.

The [state machine](../src/post/machine.rs) pulls token descriptors on demand.
It can hold one punctuation scalar while checking for a two-character
delimiter. It tracks open brackets separately from indentation levels.
For a line transition, it holds the newline and leading spaces or tabs
until it can decide whether to insert layout markers. It emits any markers
first, then the whitespace, then the pending token. A comment or another
newline lets it flush earlier whitespace without accumulating whole lines.
The machine drains a staged payload before requesting another record.
After an error or EOF it stops polling input.

### Decode a stream

[decoder/mod.rs](../src/decoder/mod.rs) inserts configured delimiters and
renders whitespace counts into a `LargeWriter`. For `StreamFormat::Plex`, it checks each
opening and closing bracket against the configured presets and nesting depth,
then writes the corresponding characters. Layout markers contribute zero
bytes. At EOF both bracket and indentation depth must be zero. See the
[error enums](../src/error/mod.rs) for the failures reported at each stage.

## Test a change

Run commands from the repository root. Unit tests live beside the code.
The [shared fixtures](../src/test_support.rs) build the ParselTongue rules
and provide a scratch buffer. The [Serde tests](../src/serde_impl/tests/mod.rs)
exercise the adapters without a heap. The [TOML tests](../src/serde_impl/tests/toml_config.rs)
also check the CLI configuration against the programmatic fixture.
The [post-processing tests](../src/post/tests.rs) exercise bracket depth,
layout ordering, preserved trivia and iterator termination. The
[ParselTongue](../tests/parseltongue_roundtrip.rs) and
[Rust](../tests/rust_roundtrip.rs) integration tests use the public API.
With `cli` enabled, the suite also runs the binary against temporary files.

```sh
cargo test --locked --all-features
cargo test --locked --no-default-features --lib post::tests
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
| New bracket preset | Keep existing wire IDs stable. Check name uniqueness, punctuation classification and longest matches next to other brackets. |
| Layout rule change | Check marker order around comments and blank lines, indentation errors before emission and identical decoded source from both formats. |
| Different payload bound | Test the limit and one byte over it. Exercise prefix transitions at 255/256 and 65,535/65,536 bytes. |
| Whitespace or unindent changes | Verify both tab modes, mixed line endings, partial tabs and the reconstructed source. |
| Unicode table update | Update `UNICODE_VERSION` with the ranges and test characters on category boundaries. |
| File handling changes | Verify failed conversions preserve existing output and leave no temporary files. |

For a language change that alters decoding, assign a new language version and
retain the rules needed for old files. For example, increasing a rule's limit
from 255 to 256 changes the encoding of **every** string using that ID. Keep
an exact-byte fixture alongside round-trip tests so matching mistakes in the
encoder and decoder cannot hide a compatibility break.
