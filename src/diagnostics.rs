//! File-backed excerpts for lexical and post-processing diagnostics.

use std::fmt::Display;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use anstream::eprintln;
use clap::builder::styling::{AnsiColor, Style};
use qlex::{Config, LexDiagnostic, PostDiagnostic, SourceSpan};
use unicode_width::UnicodeWidthStr;

const ERROR: Style = AnsiColor::BrightRed.on_default().bold();
const LOCATION: Style = AnsiColor::BrightBlue.on_default().bold();
const BOLD: Style = Style::new().bold();

pub(super) fn message(label: &str, text: impl Display) {
    eprintln!("{ERROR}{label}{ERROR:#}{BOLD}: {text}{BOLD:#}");
}

pub(super) fn reporter<'a>(path: &'a Path, config: &'a Config) -> impl FnMut(LexDiagnostic) + 'a {
    // Open an independent handle only on error. Never seek the lexer's
    // buffered input, or try to reopen a pipe for a second read.
    let mut source = None;
    let tab_width = config.whitespace.tab.spaces;
    move |diagnostic| {
        message("error", diagnostic.error.display_with(config));
        let file = source.get_or_insert_with(|| open_source(path));
        location(path, diagnostic.span, file.as_mut(), tab_width);
    }
}

pub(super) fn post(path: &Path, config: &Config, diagnostic: PostDiagnostic) {
    // The post-processor reports normalized byte offsets. Only seek the raw
    // file when lexical transformations cannot have changed those offsets.
    let ws = config.whitespace;
    let changed_width = (ws.tab.join && ws.tab.spaces != 1) ||
        ((ws.lf || ws.cr) && (ws.crlf || ws.lfcr)) ||
        config.strings.iter().any(|(_, rule)| rule.newline_unindent);
    let mut file = if changed_width {
        None
    } else {
        open_source(path)
    };
    message("error", diagnostic.error);
    location(path, diagnostic.span, file.as_mut(), ws.tab.spaces);
    if let Some(opener) = diagnostic.opener {
        eprintln!("{LOCATION}note{LOCATION:#}: opening bracket here");
        location(path, opener, file.as_mut(), ws.tab.spaces);
    }
}

fn open_source(path: &Path) -> Option<File> {
    if path.is_file() {
        File::open(path).ok()
    } else {
        None
    }
}

fn location(path: &Path, span: SourceSpan, file: Option<&mut File>, tab_width: u8) {
    let start = span.start;
    eprintln!(" {LOCATION}--> {LOCATION:#}{}:{}:{}", path.display(), start.line, start.column);
    if let Some(file) = file &&
        let Ok(excerpt) = excerpt(file, span, tab_width)
    {
        eprintln!("{excerpt}");
    }
    eprintln!();
}

// Bound both I/O and rendering even for a multi-gigabyte source line.
const CONTEXT: usize = 80;

fn excerpt(file: &mut File, span: SourceSpan, tab_width: u8) -> io::Result<String> {
    let offset = span.start.offset;
    let from = offset.saturating_sub(CONTEXT as u64);
    let at = (offset - from) as usize;
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::with_capacity(at + CONTEXT + 1);
    file.take((at + CONTEXT + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() <= at {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }

    let newline = |byte: &u8| matches!(byte, b'\r' | b'\n');
    let mut left = bytes[..at].iter().rposition(newline).map_or(0, |i| i + 1);
    let mut right = bytes[at..]
        .iter()
        .position(newline)
        .map_or(bytes.len(), |i| at + i);
    let clipped_left = left == 0 && from != 0;
    let clipped_right = right > at + CONTEXT;
    if clipped_left {
        while left < at && bytes[left] & 0xc0 == 0x80 {
            left += 1;
        }
    }
    if clipped_right {
        right = at + CONTEXT;
        while right > at && bytes[right] & 0xc0 == 0x80 {
            right -= 1;
        }
    }
    let end = at + (span.end.offset - offset).min((right - at) as u64) as usize;

    let mut text = String::new();
    if clipped_left {
        text.push_str("...");
    }
    render(&mut text, &bytes[left..at], tab_width);
    let indent = text.width();
    render(&mut text, &bytes[at..end], tab_width);
    let width = text.width().saturating_sub(indent).max(1);
    render(&mut text, &bytes[end..right], tab_width);
    if clipped_right {
        text.push_str("...");
    }

    let line = span.start.line;
    let gutter = " ".repeat(line.to_string().len());
    let spaces = " ".repeat(indent);
    let underline = "^".repeat(width);
    // Insert styles only after measuring the source text in display columns.
    let bar = format!("{LOCATION}|{LOCATION:#}");
    Ok(format!(
        "{gutter} {bar}\n{LOCATION}{line}{LOCATION:#} {bar} {text}\n{gutter} {bar} \
         {spaces}{ERROR}{underline}{ERROR:#}"
    ))
}

fn render(text: &mut String, bytes: &[u8], tab_width: u8) {
    for ch in String::from_utf8_lossy(bytes).chars() {
        match ch {
            '\t' => text.extend(std::iter::repeat_n(' ', usize::from(tab_width.max(1)))),
            ch if ch.is_control() => text.extend(ch.escape_default()),
            ch => text.push(ch),
        }
    }
}
