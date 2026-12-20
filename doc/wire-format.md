# The .qlex and .plex wire formats

[Developer guide](README.md) · [Configuration](configuration.md) · [Implementation](development.md)

A stream contains one language header followed by zero or more
token records. A lexical stream holds the lexer’s tokens. A post-processed
stream can also hold matched brackets and zero-width layout markers.
Both formats preserve the same normalized source.
All multibyte integers are unsigned and little-endian. Text lengths count
**UTF-8 bytes**. There is no padding, record count or end marker.

## File signature

A file holding a stream starts with four ASCII bytes naming its format. A
`.qlex` file starts with `QLEX` (`51 4c 45 58`) and a `.plex` file with
`PLEX` (`50 4c 45 58`). The signature belongs to the file, not to the
stream, and is outside the stream’s `u32::MAX` byte limit. With the `std`
feature, `Lexer::lex_file`, `PostProcessor::process_file` and
`Decoder::decode_file` write and check it, and `StreamFormat::read_magic`
and `write_magic` handle it on their own. All of them take a `std::fs::File`. The CLI also checks the signature
against the file extension.

Older files without a signature used length-prefixed punctuation runs.
Regenerate those files from source before using the current version.

## Header

Both stream formats start with the same strict-encoded `QlexHeader`.
Add 4 to these offsets when reading a file.

| Stream offset in bytes | Size | Field |
| --- | --- | --- |
| `0` | 1 | Language name length `n` in `1..=255` |
| `1` | `n` | Graphic ASCII name, bytes `0x21..=0x7E` |
| `1 + n` | 2 | Major version |
| `3 + n` | 2 | Minor version |
| `5 + n` | 2 | Patch version |
| `7 + n` | variable | First token, or EOF for empty source |

The decoder checks the language name and all three version components
against `Config::header()` before writing source. The version
identifies the **language specification**. Two sets of rules with the same
name and version can disagree on how many bytes to read for a string length.
Distribute the matching configuration alongside a stream or retrieve it by
name and version.

## Token records

The upper four bits of the tag select the token family. The lower four bits
select its subtype. Each length field below is followed immediately by that
many payload bytes. A whitespace record ends after its count.

| Tag in hex | Token | After the tag | Valid range |
| --- | --- | --- | --- |
| `10` | `Ident` | `u8` length, text | 1–255 bytes |
| `20` | `Punct(char)` | One UTF-8 scalar | 1–4 bytes |
| `31`, `35`, `39`, `3D` | `Comment::SingleLine` | `u24` length, text | 0–1,048,576 bytes |
| `32`, `36`, `3A`, `3E` | `Comment::MultiLine` | `u24` length, text | 0–1,048,576 bytes |
| `33`, `37`, `3B`, `3F` | `Comment::DocSingleLine` | `u24` length, text | 0–1,048,576 bytes |
| `34`, `38`, `3C`, `30` | `Comment::DocMultiLine` | `u24` length, text | 0–1,048,576 bytes |
| `41` | `Whitespace::Newline` | `u8` count | 1–255 line endings |
| `42` | `Whitespace::Spaces` | `u8` count | 1–255 spaces |
| `43` | `Whitespace::Tabs` | `u8` count | 1–255 tabs, only when `tab.join = false` |
| `50`–`5F` | `String { ty }` | Rule-sized length, text | 0 through the configured byte limit |

These records are common to both formats. For `20`, the first UTF-8 byte
determines the number of bytes to read. There is no length prefix.
For example, `+=` encodes as `20 2b 20 3d` and `⟦` as `20 e2 9f a6`.

The four comment tags in each row correspond to marker indices 0 through 3
in configuration order. For a base subtype `b` from 1 to 4 and index `i`,
the low nibble is `(b + 4 * i) & 0x0f`. In particular, `30` selects the fourth
documentation block marker. An unconfigured index is an error. Existing
single-marker configurations still use `31` through `34`.

For a string, the low four bits are the configured `id`. Choose the prefix
width from that rule's **limit**, even for an empty string.

| Configured limit in bytes | Prefix | Bytes encoding a length of 1 |
| --- | --- | --- |
| 1–255 | `u8` | `01` |
| 256–65,535 | `u16` | `01 00` |
| 65,536–1,048,576 | `u24` | `01 00 00` |

String and comment payloads exclude their surrounding markers. The decoder
puts those markers back from the configuration. Escapes remain in the text.
A line comment leaves its terminating line ending for a separate record.

**When using `strict_encoding` directly**, `Token::strict_encode` writes
the tag and any punctuation scalar or whitespace count. `Token::strict_decode`
consumes the same fields. The text of an identifier, string or comment
follows its token as a strict-encoded string confined to the limit of the
token. The [lexer](../src/lexer/mod.rs) writes it and the
[decoder](../src/decoder/mod.rs) validates it against the configuration.
A `Comment` exists only as the low four bits of its token tag. Its variant
is the kind of the comment and its `u2` field is the marker index. A
standalone `Whitespace` encoding begins with a subtype byte. Whitespace
variants take a `NonZeroU8` count. A single space encodes as `02 01` on its
own and `42 01` inside `Token::Whitespace`.

## Layout and brackets

Only post-processed streams can contain [`PlexToken`](../src/post/token.rs) records.
The table shows their complete payloads.

| Tag in hex | Token | After the tag | Reconstructed source |
| --- | --- | --- | --- |
| `61` | `LogicalNewline` | Nothing | Empty |
| `62` | `Indent` | Nothing | Empty |
| `63` | `Dedent` | Nothing | Empty |
| `70` | `OpenBracket` | `u8` kind, `u16` depth | Opening delimiter |
| `71` | `CloseBracket` | `u8` kind, `u16` depth | Closing delimiter |

Each bracket replaces one or two punctuation records. The kind is the
[preset ID](configuration.md#bracket-presets), independent of selection
order in TOML. The outermost pair has depth zero. Each opener carries the
number of already open pairs. Each closer repeats the kind and depth of
the most recent unmatched opener. The maximum valid depth is 65,534.

With `brackets = ["("]`, `indent = true` and default continuation rules,
`x\n  (y)\n` has these records after the header. Layout markers precede
the preserved whitespace. `Indent` itself occupies just one byte.

| Bytes | Meaning |
| --- | --- |
| `10 01 78` | Identifier `x` |
| `61 62` | Logical newline and indent |
| `41 01 42 02` | One physical newline and two spaces |
| `70 00 00 00` | Opening `(` at depth 0 |
| `10 01 79` | Identifier `y` |
| `71 00 00 00` | Closing `)` at depth 0 |
| `61 63` | Logical newline and dedent |
| `41 01` | Final physical newline |

## Worked example

The [CLI example](README.md#run-a-conversion) encodes `x\t= 'λ'--ok\n\r` using
ParselTongue 1.0.0. Here `\t`, `\n` and `\r` stand for actual control characters.
The 44-byte `.qlex` file contains a four-byte signature and a 40-byte
stream. Bytes are hexadecimal and file offsets are decimal.

| File offset | Bytes | Meaning |
| ---: | --- | --- |
| 0 | `51 4c 45 58` | File signature `QLEX` |
| 4 | `0c 50 61 72 73 65 6c 54 6f 6e 67 75 65` | 12 bytes spelling `ParselTongue` |
| 17 | `01 00 00 00 00 00` | Version 1.0.0 |
| 23 | `10 01 78` | Identifier `x` |
| 26 | `42 04` | One tab expanded to four spaces |
| 28 | `20 3d` | Punctuation `=` |
| 30 | `42 01` | One space |
| 32 | `50 02 ce bb` | String ID 0, two bytes for `λ` |
| 36 | `31 02 00 00 6f 6b` | Line comment with payload `ok` |
| 42 | `41 01` | LF–CR recognized as one newline |

The 45-byte `.plex` file begins with `50 4c 45 58` and inserts `61`
at file offset 42 immediately before `41 01`. The decoder emits
`x    = 'λ'--ok\n` for both streams. Under the same configuration a
double-quoted `"λ"` would use `51 02 00 ce bb` because rule 1 has a 16-bit limit.

## Validation and framing

- Unknown tags, missing rules, zero whitespace counts, invalid UTF-8 and
  lengths outside the applicable bounds are errors. Check the exact bound
  even if the prefix can represent a larger value.
- Adjacent equal tags are valid only for `20`, `63`, `70` and `71`. For
  example, `42 ff 42 01` cannot represent 256 spaces. `41 01 42 01` is
  valid when newlines are enabled.
- In `.plex`, bracket kinds must be enabled and depths strictly below
  `max-bracket-depth`. Layout markers require `indent = true` and an
  empty bracket stack. Indentation can increase up to 256 levels.
  Each closer or dedent needs a matching opener or indent. Both stacks
  must be empty at EOF.
- The decoder checks individual payloads against the configuration. For
  example, it rejects punctuation in an identifier and an enabled newline
  inside a line comment. It does not re-lex the reconstructed document.
- EOF is valid only after the complete header or a complete record. A dangling
  `41` still needs a count. Truncation at a record boundary can leave a
  shorter valid stream. Use an outer length if your transport must detect
  that case or carry multiple streams.

See the [header](../src/header/mod.rs) and
[token](../src/token.rs) implementations for strict encoding. The
[lexer tests](../src/lexer/tests.rs) check the exact bytes of complete streams.
