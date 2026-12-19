# The .qlex wire format

[Developer guide](README.md) · [Configuration](configuration.md) · [Implementation](development.md)

A stream contains one `QlexHeader` followed by zero or more token records.
All multibyte integers are unsigned and little-endian. Text lengths count
**UTF-8 bytes**. There is no padding, record count or end marker.

## Header

| Offset in bytes | Size | Field |
| --- | --- | --- |
| `0` | 1 | Language name length `n` in `1..=255` |
| `1` | `n` | Graphic ASCII name, bytes `0x21..=0x7E` |
| `1 + n` | 2 | Major version |
| `3 + n` | 2 | Minor version |
| `5 + n` | 2 | Patch version |
| `7 + n` | variable | First token, or EOF for empty source |

The decoder checks the name and all three version components before writing
source. The header carries the **language specification version**. It carries
neither the crate version nor the full `Config`. Two sets of rules with the same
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
| `20` | `Punct` | `u8` length, text | 1–32 Unicode scalars, at most 128 bytes |
| `31`, `35`, `39`, `3D` | `CommentKind::SingleLine` | `u24` length, text | 0–1,048,576 bytes |
| `32`, `36`, `3A`, `3E` | `CommentKind::MultiLine` | `u24` length, text | 0–1,048,576 bytes |
| `33`, `37`, `3B`, `3F` | `CommentKind::DocSingleLine` | `u24` length, text | 0–1,048,576 bytes |
| `34`, `38`, `3C`, `30` | `CommentKind::DocMultiLine` | `u24` length, text | 0–1,048,576 bytes |
| `41` | `Whitespace::Newline` | `u8` count | 1–255 line endings |
| `42` | `Whitespace::Spaces` | `u8` count | 1–255 spaces |
| `43` | `Whitespace::Tabs` | `u8` count | 1–255 tabs, only when `tab.join = false` |
| `50`–`5F` | `String { ty }` | Rule-sized length, text | 0 through the configured byte limit |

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

**When using `strict_encoding` directly**, `Token::strict_encode` writes only
the tag and any whitespace count. `Token::strict_decode` consumes the same
fields. The [lexer](../src/lexer/mod.rs) and [decoder](../src/decoder/mod.rs) handle
lengths and payloads. Standalone `Comment` and `Whitespace` encodings begin
with a subtype byte. For example, `Comment::SingleLine` encodes as `01` on
its own and as `31` inside `Token::Comment`.

## Worked example

The [CLI example](README.md#run-a-conversion) encodes `x\t= 'λ'--ok\n\r` using
ParselTongue 1.0.0. Here `\t`, `\n` and `\r` stand for actual control characters.
The 41 bytes below use hexadecimal notation and decimal offsets.

| Offset | Bytes | Meaning |
| ---: | --- | --- |
| 0 | `0c 50 61 72 73 65 6c 54 6f 6e 67 75 65` | 12 bytes spelling `ParselTongue` |
| 13 | `01 00 00 00 00 00` | Version 1.0.0 |
| 19 | `10 01 78` | Identifier `x` |
| 22 | `42 04` | One tab expanded to four spaces |
| 24 | `20 01 3d` | Punctuation `=` |
| 27 | `42 01` | One space |
| 29 | `50 02 ce bb` | String ID 0, two bytes for `λ` |
| 33 | `31 02 00 00 6f 6b` | Line comment with payload `ok` |
| 39 | `41 01` | LF–CR recognized as one newline |

The decoder emits `x    = 'λ'--ok\n`. Under the same configuration a
double-quoted `"λ"` would use `51 02 00 ce bb` because rule 1 has a 16-bit limit.

## Validation and framing

- Unknown tags, missing rules, zero whitespace counts, invalid UTF-8 and
  lengths outside the applicable bounds are errors. Check the exact bound
  even if the prefix can represent a larger value.
- Adjacent equal tags are invalid, regardless of count or payload. For example,
  `42 ff 42 01` cannot represent 256 spaces. `41 01 42 01` is valid when
  newlines are enabled.
- The decoder checks individual payloads against the configuration. For
  example, it rejects punctuation in an identifier and an enabled newline
  inside a line comment. It does not re-lex the reconstructed document.
- EOF is valid only after the complete header or a complete record. A dangling
  `41` still needs a count. Truncation exactly at a record boundary is
  indistinguishable from a shorter valid stream. Use an outer length if your
  transport must detect that case or carry multiple streams.

See the [header](../src/header/mod.rs), [name](../src/header/name.rs) and
[token](../src/token.rs) implementations for strict encoding. The
[lexer tests](../src/lexer/tests.rs) check the exact bytes of complete streams.
