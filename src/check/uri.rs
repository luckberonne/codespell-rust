//! What is a URI in a line: the built-in pattern, or the one of `--uri-regex`.
//!
//! The built-in one is matched by hand. As a pattern it needs a lookahead, which only a
//! backtracking engine runs, and that one gives up on long lines.

use crate::{Fatal, pyre, text};

/// Where a URI is, in bytes.
type Span = (usize, usize);

pub enum UriPattern {
    /// `(\b(?:https?|[ts]?ftp|file|git|smb)://[^\s]+(?=$|\s)|\b[\w.%+-]+@[\w.-]+\b)`
    BuiltIn,
    User(Box<pyre::Regex>),
}

impl UriPattern {
    /// The text of each of `findall`'s results.
    pub fn found<'t>(&self, line: &'t str) -> Result<Vec<&'t str>, Fatal> {
        Ok(match self {
            Self::BuiltIn => spans(line).iter().map(|&(a, b)| &line[a..b]).collect(),
            Self::User(regex) => {
                let found = regex.find_all(line)?;
                if regex.groups() > 1 && !found.is_empty() {
                    return Err(Fatal(
                        "TypeError: expected string or bytes-like object, got 'tuple'".into(),
                    ));
                }
                found.iter().map(|m| regex.found_text(line, m)).collect()
            }
        })
    }

    /// The line with every URI turned into one space.
    pub fn blank(&self, line: &str) -> Result<String, Fatal> {
        let spans = match self {
            Self::BuiltIn => spans(line),
            Self::User(regex) => return regex.replace_all(line, " "),
        };
        let mut out = String::with_capacity(line.len());
        let mut copied = 0;
        for (start, end) in spans {
            out.push_str(&line[copied..start]);
            out.push(' ');
            copied = end;
        }
        out.push_str(&line[copied..]);
        Ok(out)
    }
}

/// `\b`
fn boundary(line: &str, at: usize) -> bool {
    let before = line[..at].chars().next_back().is_some_and(text::is_word);
    let after = line[at..].chars().next().is_some_and(text::is_word);
    before != after
}

/// Where the run of characters that are `wanted`, starting at `from`, ends.
fn run_end(line: &str, from: usize, wanted: impl Fn(char) -> bool) -> usize {
    line[from..]
        .find(|c| !wanted(c))
        .map_or(line.len(), |length| from + length)
}

/// `(?:https?|[ts]?ftp|file|git|smb)://[^\s]+` at `from`: where it ends.
fn address(line: &str, from: usize) -> Option<usize> {
    const SCHEMES: [&str; 8] = [
        "https://", "http://", "tftp://", "sftp://", "ftp://", "file://", "git://", "smb://",
    ];
    let rest = &line[from..];
    let scheme = SCHEMES.iter().find(|s| rest.starts_with(**s))?;
    let body = from + scheme.len();
    let end = run_end(line, body, |c| !text::is_space(c));
    (end > body).then_some(end)
}

/// Every match of the built-in pattern, in time that grows with the length of the line.
fn spans(line: &str) -> Vec<Span> {
    let local = |c: char| text::is_word(c) || matches!(c, '.' | '%' | '+' | '-');
    let domain = |c: char| text::is_word(c) || matches!(c, '.' | '-');
    let mut spans = Vec::new();
    // A mail address that fails from one character of a run fails from all of them.
    let mut no_mail_before = 0;
    let mut at = 0;
    while let Some(c) = line[at..].chars().next() {
        let mut end = None;
        if boundary(line, at) {
            end = address(line, at);
            if end.is_none() && at >= no_mail_before && local(c) {
                let name_end = run_end(line, at, local);
                if line[name_end..].starts_with('@') {
                    let host = name_end + 1;
                    let mut last = run_end(line, host, domain);
                    while last > host && !boundary(line, last) {
                        last -= line[..last].chars().next_back().map_or(1, char::len_utf8);
                    }
                    end = (last > host).then_some(last);
                }
                if end.is_none() {
                    no_mail_before = name_end;
                }
            }
        }
        match end {
            Some(end) => {
                spans.push((at, end));
                at = end;
            }
            None => at += c.len_utf8(),
        }
    }
    spans
}
