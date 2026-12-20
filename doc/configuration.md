# Configuration and lexical rules

[Developer guide](README.md) · [Rust API](library.md) · [Wire format](wire-format.md)

A `Config` defines one language. The CLI loads it from TOML. Rust callers
can build the same [configuration types](../src/config/mod.rs) directly.

## Define a language

This complete example recognizes line comments, block comments and quoted
strings. The [ParselTongue configuration](../example/parseltongue.toml) also uses
documentation comments and several overlapping string delimiters.

```toml
name = "MiniQuotes"
version = { major = 1, minor = 0, patch = 0 }

[whitespace]
lf = true
crlf = true
tab = { spaces = 4, join = false }

[strings]
quoted = { id = 0, delim = '"', limit = 4096, escape = "\\" }

[comments]
singleline = "#"
multiline = { start = "/*", end = "*/" }
```

`name`, `version` and `whitespace` are required. `strings` and `comments`
default to empty. [Post-processing](#post-processing) is optional.
Unknown fields in configuration structs cause a parse error.

| Field | Constraints |
| --- | --- |
| `name` | 1–255 graphic ASCII bytes. `c++` is valid. Spaces, control characters and non-ASCII characters are rejected. |
| `version` | `major`, `minor` and `patch` each fit in a `u16`. |
| `strings.<name>` | Up to 16 rules. Keys contain 1–64 graphic ASCII bytes. |
| Delimiters, comment markers and escape prefixes | Each contains 1–16 Unicode scalar values and at most 64 UTF-8 bytes. |

Parsing checks individual field types and byte bounds. Call `Config::validate()`
to check the rules together, or construct a `Lexer`, `PostProcessor` or `Decoder`
to validate and use them in one step. Validation checks marker lengths in Unicode scalars,
rejects duplicate string IDs and catches duplicate top-level markers, including
collisions with active whitespace.

## How a token starts

A sentinel is a character sequence that starts a token or has a special
meaning inside one. The lexer checks the longest matching top-level sentinel
at each position, including within an identifier run. In
ParselTongue, `---` wins over `--`, and `foo--note` splits into the identifier
`foo` and a line comment containing `note`.

When no sentinel matches, the lexer emits one `Punct(char)` per ASCII punctuation
character except `_` and per Unicode punctuation or symbol (categories `P*`
and `S*`). Other characters form identifier runs, including digits and `_`.
For example, `λ_2+=1` gives `λ_2`, `+`, `=` and `1`.
The classifier uses the table identified by
`qlex::UNICODE_VERSION`. It does not apply a general Unicode whitespace rule.

An identifier can occupy 255 UTF-8 bytes and a whitespace count can reach
255. Longer runs fail. Only punctuation tokens can repeat the same wire tag
consecutively in `.qlex`. ParselTongue rejects `'a''b'` but accepts
`'a'"b"` because the second string uses a different rule ID.

## Whitespace and reconstruction

| TOML field | If omitted | Effect |
| --- | --- | --- |
| `lf`, `cr`, `lfcr`, `crlf` | Each defaults to `false` | Enable `\n`, `\r`, `\n\r` or `\r\n` independently. |
| `tab` | `{ spaces = 4, join = false }` | When supplying the table, include `spaces`. `join` is optional. |
| `tab.join` | `false` | Keep tab runs separate. With `true`, expand each tab by `spaces` and merge with adjacent spaces. |

An empty TOML `[whitespace]` table leaves every newline disabled. In Rust,
`WhitespaceConfig::default()` enables LF. Set the flags explicitly when
comparing a Rust configuration with TOML.

The lexer matches two-character line endings first, then counts adjacent
enabled endings in one token. The decoder uses the first enabled entry in
this order for **every** reconstructed newline.

1. LF (`\n`)
2. CR–LF (`\r\n`)
3. LF–CR (`\n\r`)
4. CR (`\r`)

ParselTongue enables LF, CR and LF–CR. Its `\n\r` counts once, while `\r\n`
counts twice. With four-column joined tabs, two spaces, a tab and one more
space produce seven spaces. The 255-count limit applies after expansion.

## Strings

Each rule requires a unique `id` from 0 to 15, a shared opening and closing
`delim` and a payload `limit`. The rule key is for lookup. Only the ID goes
into the tag, so reordering entries leaves the mapping intact.

| Option | Default | Behavior |
| --- | --- | --- |
| `multiline` | `false` | An enabled newline inside the string is an error unless this is true. |
| `escape` | Absent | Preserve the prefix and the next Unicode scalar verbatim. The escaped scalar cannot close the string. |
| `newline-unindent` | `false` | Remove common indentation after the first enabled line ending. |

An escape prefix must differ from the rule's delimiter. If both match at
one position, the longer match wins. Escaping a newline does not make it
valid in a single-line rule.

### Character limits

Use `max_len` for a logical character bound in addition to the byte `limit`.
The [Rust example](../example/rust.toml) distinguishes single-quoted literals
from lifetime names with this rule. The example covers a subset of Rust.
It does not handle raw strings with embedded quotes, nested block comments
or multi-scalar escape forms such as `\u{1F980}`.

```toml
[strings]
single = { id = 0, delim = "'", limit = "8bit", escape = "\\", max_len = { chars = 1, error = false } }
```

Count Unicode scalars between the delimiters. An escape prefix and the next
scalar count together as one character. For example, `'λ'` and `'\n'` each
contain one character and two payload bytes. Empty strings are allowed.

- With `error = true` (the default), `chars` can be 1–1,048,576. The first
  excess character triggers an error. Both the raw and unindented payloads
  must fit.
- With `error = false`, `chars` can be 1–16. The lexer checks for a closing
  delimiter within that bound before consuming the opener. If the check fails,
  it tries shorter matching markers and then ordinary tokenization. For
  example, `&'static` becomes punctuation `&` and `'` followed by identifier `static`.
  An enabled line ending ends the search for a single-line literal.

Omitting `max_len` leaves the byte limit as the only length check.
The byte limit always determines the encoded length prefix.

### Byte limits

An integer specifies the maximum payload size in bytes, from 1 through
1,048,576 inclusive. You can also write decimal digits in quotes.
The shortcut `"Nbit"` with `N` from 1 through 20 means `(1 << N) - 1`.
For example, `"8bit"`, `"255"` and `255` all produce the same
[`Limit`](../src/config/limit.rs). Serde writes all three as the integer `255`.

| TOML value | Maximum bytes | Length prefix |
| --- | ---: | ---: |
| `"8bit"` | 255 | 1 byte |
| `4096` | 4,096 | 2 bytes |
| `"16bit"` | 65,535 | 2 bytes |
| `"20bit"` | 1,048,575 | 3 bytes |
| `1048576` | 1,048,576 | 3 bytes |

Use `1048576` or `Limit::MAX` for a full 1 MiB. A `"24bit"` shortcut is invalid.
Outer delimiters do not count toward the limit. Escape sequences do.

### Removing indentation

With `newline-unindent = true`, the first line stays intact. The lexer finds
the minimum indentation of subsequent nonblank lines, then removes up to
that many columns from each subsequent line. Each tab counts as `tab.spaces`
columns even when `tab.join` is false. If the cut falls inside a tab, the
remaining columns become spaces.

For example, with a tab width of four, `header\n     a\n\t\tb` becomes
`header\na\n   b`. The raw and transformed payloads must both fit the rule's
limit. Unindenting requires an enabled newline. Unindenting and joining tabs
both require a nonzero tab width.

## Comments

`singleline` and `doc-singleline` take a prefix. The payload ends at EOF or
just before the next enabled line ending. `multiline` and `doc-multiline`
take `{ start, end }` pairs. The first matching end marker closes the comment.
Nested opening markers are ordinary content.

Each field accepts one marker or an ordered array of one to four markers.
Omit a field to disable it. The lexer matches the longest opener and uses
its paired closer. For example, `//!` takes priority over `//`.

```toml
[comments]
singleline = "//"
multiline = { start = "/*", end = "*/" }
doc-singleline = ["///", "//!"]
doc-multiline = [{ start = "/**", end = "*/" }, { start = "/*!", end = "*/" }]
```

The [wire tag](wire-format.md#token-records) records the position in the array.
Keep the order stable for a given language version so decoding restores
the original markers. Serde writes a single marker in the scalar or table form.

Each comment can hold up to 1 MiB of UTF-8 excluding its markers. Within
comment and string payloads, tabs and line endings are preserved except for
the explicit string indentation transformation.

## Post-processing

Add a `[post-process]` table to the language configuration and pass
`--post-process` to `qlex lex` to produce a `.plex` file. The second pass
reads the normalized tokens. It preserves all whitespace, comments and strings.
Decoding either the `.qlex` or the `.plex` file yields identical source.

```toml
[post-process]
brackets = ["(", "[", "{", "[|", "<|", "⟦", "angles", "ceil", "floor"]
max-bracket-depth = "16bit"
indent = true
punct-continuation = true
```

| Field | Default | Effect |
| --- | --- | --- |
| `brackets` | `[]` | Match the selected pairs and report stray, mismatched or unclosed brackets. |
| `max-bracket-depth` | `"16bit"` | Limit simultaneously open brackets to 1–65,535. Write a number or a bit width from `"1bit"` to `"16bit"`, as for [byte limits](#byte-limits). The [Rust API](library.md#post-process-a-stream) also sets a stack capacity. |
| `indent` | `false` | Insert layout markers. Requires an enabled newline and a positive `whitespace.tab.spaces`. |
| `punct-continuation` | `false` | With `indent`, continue a logical line across a break touching punctuation or a bracket. |

### Bracket presets

Use the **opening** characters or the lowercase name of the pair. A name is
a plural noun, followed after a hyphen by what tells a variant apart.
`bold` selects the white or doubled variant, so `brackets` is `[]` and
`brackets-bold` is `⟦⟧`. `angular` is the ASCII pair `<>` and `angles` is
`⟨⟩`. In TOML, `"angles"` and `"⟨"` select the same pair. Listing the same
pair twice is an error. The table gives decimal wire IDs, pairs and names
in matching order.

| IDs | Pairs | Names |
| --- | --- | --- |
| 0–3 | `()` `[]` `{}` `<>` | `parentheses`, `brackets`, `braces`, `angular` |
| 4–7 | `(\|\|)` `[\|\|]` `{\|\|}` `<\|\|>` | `parentheses-bar`, `brackets-bar`, `braces-bar`, `angular-bar` |
| 8–11 | `⌈⌉` `⌊⌋` `⌜⌝` `⌞⌟` | `ceil`, `floor`, `corners-upper`, `corners-lower` |
| 12–14 | `⟦⟧` `⟨⟩` `⟪⟫` | `brackets-bold`, `angles`, `angles-bold` |
| 15–18 | `⟬⟭` `⟮⟯` `⟅⟆` `❲❳` | `tortoise-bold`, `group`, `bag`, `tortoise` |
| 19–22 | `⦃⦄` `⦅⦆` `⦇⦈` `⦉⦊` | `braces-bold`, `parentheses-bold`, `image`, `binding` |
| 23–27 | `⦋⦌` `⦑⦒` `⦗⦘` `⧼⧽` `«»` | `brackets-underbar`, `angles-dot`, `tortoise-black`, `angles-curvy`, `guillemets` |

Only these presets are accepted. Symmetric delimiters such as `|` and
repeated-character delimiters such as `[[` are invalid. With both `[` and
`[|` active, `[[a]]` nests two square pairs. In `[[|a|]]`, the inner pair
uses bars. The longest enabled delimiter wins only across adjacent
punctuation tokens. A space or comment between `[` and `|` prevents a match.
Delimiters inside strings and comments have no effect.

### Logical lines and indentation

With `indent = true`, each logical line of code ends with `LogicalNewline`.
An increase in indentation adds `Indent`. A decrease adds one `Dedent` per
level closed. These markers **precede** the line break and leading whitespace
at the transition. An indented first line starts with `Indent`. At EOF the
last line of code gets a logical newline and all remaining levels close,
even if the source ends without a physical newline. See the
[wire example](wire-format.md#layout-and-brackets).

Blank and comment-only lines add no markers. Layout pauses inside open
brackets, including the line break before a closer. With
`punct-continuation = true`, skip layout whenever the last code token
before a break or the first code token after it is punctuation or a bracket.
Both `a +\n    b` and `a\n    + b` then form a single logical line.

For each indentation level the processor records two columns. A space
advances both by one. A preserved tab advances the first to the next
multiple of `tab.spaces` and the second by one. Joined tabs have already
become spaces. Both columns must increase together or match a previous
level exactly. For example, with `join = false` and width four, replacing
a single leading tab with four spaces at the same level is ambiguous.
Dedenting to a new column is an error. The indentation stack holds
256 levels independently of bracket depth.
