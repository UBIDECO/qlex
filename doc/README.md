# qlex developer guide

qlex turns UTF-8 source into a binary stream of tokens. An optional
second pass pairs brackets and marks logical lines and indentation.
The decoder uses the same language configuration to reconstruct source from
either stream. All three operations can reuse one caller-provided 1 MiB buffer,
including on targets without `std` or a heap.

**Expect normalized output.** A language can expand tabs, combine line endings
and remove common indentation inside strings. Those choices affect what the
decoder can recover.

| Task | Start here |
| --- | --- |
| Embed qlex in a Rust application or firmware | [Library integration](library.md) |
| Describe a language and predict how text will tokenize | [Configuration and lexical rules](configuration.md) |
| Read a binary stream or implement a compatible tool | [Wire format and worked example](wire-format.md) |
| Trace the implementation, change a rule or run tests | [Development and testing](development.md) |

## Run a conversion

Use a Rust toolchain that supports edition 2024. Run these commands from the
repository root in a POSIX shell. The first build needs access to the dependencies
in [Cargo.lock](../Cargo.lock), including a Git checkout of `strict_encoding`.

```sh
cargo build --locked
work=$(mktemp -d)
printf "x\t= 'λ'--ok\n\r" > "$work/input.pt"

cargo run --locked -- lex -c example/parseltongue.toml "$work/input.pt"
cargo run --locked -- decode -c example/parseltongue.toml "$work/input.pt.qlex" "$work/restored.pt"
cargo run --locked -- lex -p -c example/parseltongue.toml "$work/input.pt"
cargo run --locked -- decode -c example/parseltongue.toml "$work/input.pt.plex" "$work/post.pt"

printf "x    = 'λ'--ok\n" > "$work/expected.pt"
cmp "$work/expected.pt" "$work/restored.pt"
cmp "$work/expected.pt" "$work/post.pt"
od -An -tx1 -v "$work/input.pt.qlex"
od -An -tx1 -v "$work/input.pt.plex"
```

`cmp` exits silently on success. Under [parseltongue.toml](../example/parseltongue.toml),
the tab becomes four spaces and the final LF–CR pair becomes one LF. The comment
ends before the newline. Compare the bytes from `od` with the
[annotated files](wire-format.md#worked-example).

## CLI reference

```text
qlex lex    --config <CONFIG.toml> [--post-process] [--max-errors <N>] <INPUT> [OUTPUT]
qlex decode --config <CONFIG.toml> <INPUT.qlex|INPUT.plex> [OUTPUT]
```

- `-c` is the short form of `--config`. The output is the optional second
  argument of both commands.
- Both commands accept `--color auto|always|never` for conversion diagnostics.
  The default `auto` uses color on supported terminals and respects `NO_COLOR`.
  Use `--color always` to preserve color through a pipe or `--color never` for plain text.
- Without an output, `lex` appends `.qlex` to the full input name. Add `-p`
  or `--post-process` to apply the [post-processing rules](configuration.md#post-processing)
  and append `.plex` instead. An explicit output must use the corresponding
  lowercase extension.
- The lexer reports source errors until EOF or the error limit, which defaults to
  **20**. Pass a positive integer to `--max-errors`. Use `--max-errors 1` to stop
  on the first error. Post-processing starts only after a successful scan and
  stops at the first bracket or indentation error.
- Without an output, `decode` removes the `.qlex` or `.plex` extension from
  the input name. That is the path of the original source, so the default
  never replaces an existing file. Name the output to overwrite one. The
  input extension must match the [file signature](wire-format.md#file-signature)
  (`QLEX` or `PLEX`). The stream header identifies the language and version.
  Supply the matching rules separately.
- The CLI writes a temporary file beside the destination and renames it after
  the stream succeeds. With `-p`, allow disk space for both the intermediate
  lexical stream and the new `.plex` file. On failure the CLI tries to remove
  all temporary files. It rejects output paths that resolve to the input or
  config, as well as existing symlinks, read-only files and non-regular files.
- Exit status `0` means success, `1` means a file, configuration or conversion
  error, and `2` means a command-line usage error. Diagnostics go to stderr.

Use `cargo run --locked -- lex --help` or `cargo run --locked -- decode --help`
to see the options for the checked-out version.

## Read a source diagnostic

With the ParselTongue rules, two adjacent single-quoted strings both use
the `single` rule. For a file named `example.pt`, the lexer marks the second string.

```text
error: consecutive `single` string literals are not allowed
 --> example.pt:1:4
  |
1 | 'a''b'
  |    ^^^

qlex: scan complete, 1 error found
```

Line and column numbers start at one. CRLF counts as a single line break,
as do a lone CR and a lone LF. These locations follow the original file
even when the configured lexer normalizes whitespace differently. Columns
count Unicode scalars. The excerpt expands tabs and aligns the underline
using display widths. Long lines are clipped around the error. For inputs
that cannot be reopened and read at the reported offset, the CLI prints
the message and location alone.

Post-processing diagnostics use positions in the **normalized source**.
For example, a tab expanded to four spaces advances the column by four.
The CLI omits excerpts when normalization could misalign them. For a
mismatched closing bracket it also reports the opening bracket's location.
