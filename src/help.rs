//! `--help` and the usage line, laid out as `argparse` and `textwrap` lay them out.

use crate::options::{Kind, SPECS, Spec};
use crate::{pyre, text};

const PROGRAM: &str = "codespell";
const EPILOG: &str = "Use @PATH to read additional arguments from file PATH.";
const FILES_HELP: &str = "files or directories to check";

/// The expression `textwrap` splits words with.
const WORD_SEPARATOR: &str = r#"([\t\n\x0b\x0c\r ]+|(?<=[\w!"'&.,?])-{2,}(?=\w)|[^\t\n\x0b\x0c\r ]+?(?:-(?:(?<=[^\d\W]{2}-)|(?<=[^\d\W]-[^\d\W]-))(?=[^\d\W]-?[^\d\W])|(?=[\t\n\x0b\x0c\r ]|\Z)|(?<=[\w!"'&.,?])(?=-{2,}\w)))"#;

/// `COLUMNS`, the terminal, or 80; less 2.
fn width() -> i64 {
    let columns = std::env::var("COLUMNS")
        .ok()
        .and_then(|value| text::python_int(&value))
        .filter(|&n| n > 0);
    columns.unwrap_or(80) - 2
}

fn length(text: &str) -> i64 {
    text.chars().count() as i64
}

/// The words of a text with the blanks between them.
fn chunks(text: &str) -> Vec<&str> {
    let Ok(separator) = pyre::Regex::new(WORD_SEPARATOR, 0) else {
        return text.split_inclusive(' ').collect();
    };
    let found = separator.find_all(text).unwrap_or_default();
    let mut out = Vec::new();
    let mut at = 0;
    for m in found {
        if m.start > at {
            out.push(&text[at..m.start]);
        }
        out.push(&text[m.start..m.end]);
        at = m.end;
    }
    if at < text.len() {
        out.push(&text[at..]);
    }
    out
}

/// `textwrap.wrap` for a text whose blanks are single spaces.
fn wrap(text: &str, width: i64) -> Vec<String> {
    let mut remaining: Vec<&str> = chunks(text);
    remaining.reverse();
    let mut lines = Vec::new();
    let blank = |chunk: &str| chunk.chars().all(|c| c == ' ');
    while !remaining.is_empty() {
        let mut line: Vec<&str> = Vec::new();
        let mut used = 0;
        if !lines.is_empty() && remaining.last().is_some_and(|c| blank(c)) {
            remaining.pop();
        }
        while let Some(chunk) = remaining.last() {
            if used + length(chunk) > width {
                break;
            }
            used += length(chunk);
            line.extend(remaining.pop());
        }
        // A word longer than a line is cut, after its last hyphen when one fits.
        if let Some(chunk) = remaining.last().copied()
            && length(chunk) > width
        {
            let space = if width < 1 { 1 } else { width - used };
            let space = usize::try_from(space).unwrap_or(0);
            let limit = chunk
                .char_indices()
                .nth(space)
                .map_or(chunk.len(), |(at, _)| at);
            let mut end = limit;
            if let Some(hyphen) = chunk[..limit].rfind('-')
                && hyphen > 0
                && chunk[..hyphen].chars().any(|c| c != '-')
            {
                end = hyphen + 1;
            }
            line.push(&chunk[..end]);
            if let Some(last) = remaining.last_mut() {
                *last = &chunk[end..];
            }
        }
        if line.last().is_some_and(|c| blank(c)) {
            line.pop();
        }
        if !line.is_empty() {
            lines.push(line.concat());
        }
    }
    lines
}

/// Runs of ASCII white space become one space, and the ends are trimmed.
fn collapse(text: &str) -> String {
    text.split([' ', '\t', '\n', '\x0b', '\x0c', '\r'])
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The lines of an option's help: each line of the text on its own, list items indented.
fn split_help(text: &str, width: i64) -> Vec<String> {
    let mut out = Vec::new();
    for part in text.split('\n') {
        let (offset, part) = match part.strip_prefix("- ") {
            Some(rest) => (2, rest),
            None => (0, part),
        };
        let mut lines = wrap(&collapse(part), width - offset);
        if offset > 0 {
            for (number, line) in lines.iter_mut().enumerate() {
                let lead = if number == 0 { "- " } else { "  " };
                *line = format!("{lead}{line}");
            }
        }
        out.extend(lines);
    }
    out
}

fn usage_parts() -> Vec<String> {
    SPECS
        .iter()
        .map(|s| {
            let name = s.short.unwrap_or(s.long);
            match s.kind {
                Kind::Flag => format!("[{name}]"),
                Kind::Value(value) => format!("[{name} {value}]"),
            }
        })
        .collect()
}

/// Fills lines with `parts`, the first after `taken` columns, the others indented.
fn fill(parts: &[String], indent: usize, taken: Option<usize>, width: i64) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line: Vec<&str> = Vec::new();
    let start = taken.unwrap_or(indent) as i64 - 1;
    let mut used = start;
    for part in parts {
        if used + 1 + length(part) > width && !line.is_empty() {
            lines.push(format!("{}{}", " ".repeat(indent), line.join(" ")));
            line.clear();
            used = indent as i64 - 1;
        }
        line.push(part);
        used += length(part) + 1;
    }
    if !line.is_empty() {
        lines.push(format!("{}{}", " ".repeat(indent), line.join(" ")));
    }
    if taken.is_some()
        && let Some(first) = lines.first_mut()
    {
        first.replace_range(..indent, "");
    }
    lines
}

fn usage_text(width: i64) -> String {
    const PREFIX: &str = "usage: ";
    let optional = usage_parts();
    let positional = vec!["[files ...]".to_string()];
    let all: Vec<String> = [
        vec![PROGRAM.to_string()],
        optional.clone(),
        positional.clone(),
    ]
    .concat();
    let line = all.join(" ");
    if (PREFIX.len() + line.len()) as i64 <= width {
        return format!("{PREFIX}{line}");
    }
    let program = vec![PROGRAM.to_string()];
    let lines = if (PREFIX.len() + PROGRAM.len()) as f64 <= 0.75 * width as f64 {
        let indent = PREFIX.len() + PROGRAM.len() + 1;
        let first = [program, optional].concat();
        let mut lines = fill(&first, indent, Some(PREFIX.len()), width);
        lines.extend(fill(&positional, indent, None, width));
        lines
    } else {
        let indent = PREFIX.len();
        let both = [optional.clone(), positional.clone()].concat();
        let mut lines = fill(&both, indent, None, width);
        if lines.len() > 1 {
            lines = fill(&optional, indent, None, width);
            lines.extend(fill(&positional, indent, None, width));
        }
        [program, lines].concat()
    };
    format!("{PREFIX}{}", lines.join("\n"))
}

/// `parser.format_usage()`
pub fn usage() -> String {
    format!("{}\n", usage_text(width()))
}

fn invocation(s: &Spec) -> String {
    let names = match s.short {
        Some(short) => format!("{short}, {}", s.long),
        None => s.long.to_string(),
    };
    match s.kind {
        Kind::Flag => names,
        Kind::Value(value) => format!("{names} {value}"),
    }
}

/// One entry of the list: the option, and its help in a column of its own.
fn entry(out: &mut String, name: &str, help: &str, column: i64, width: i64) {
    let help_width = (width - column).max(11);
    let room = column - 4;
    let lines = split_help(help, help_width);
    let column = usize::try_from(column).unwrap_or(0);
    let mut lines = lines.into_iter();
    if length(name) <= room {
        let room = usize::try_from(room).unwrap_or(0);
        out.push_str(&format!(
            "  {name:<room$}  {}\n",
            lines.next().unwrap_or_default()
        ));
    } else {
        out.push_str(&format!("  {name}\n"));
    }
    for line in lines {
        out.push_str(&format!("{}{line}\n", " ".repeat(column)));
    }
}

/// `parser.format_help()`
pub fn help() -> String {
    let width = width();
    let longest = SPECS
        .iter()
        .map(|s| length(&invocation(s)))
        .chain([5])
        .max()
        .unwrap_or(0)
        + 2;
    let max_column = 24.min((width - 20).max(4));
    let column = (longest + 2).min(max_column);
    let mut out = format!("{}\n\npositional arguments:\n", usage_text(width));
    entry(&mut out, "files", FILES_HELP, column, width);
    out.push_str("\noptions:\n");
    for s in SPECS {
        entry(&mut out, &invocation(s), s.help, column, width);
    }
    out.push('\n');
    for line in wrap(EPILOG, width.max(11)) {
        out.push_str(&line);
        out.push('\n');
    }
    out
}
