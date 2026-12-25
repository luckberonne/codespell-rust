//! `-S` patterns, as `fnmatch` reads them: `*` also crosses `/`.

use crate::{Fatal, pyre, text};

/// `fnmatch.translate`: the glob as a Python pattern.
fn translate(glob: &str) -> String {
    let chars: Vec<char> = glob.chars().collect();
    // Pieces between stars; `None` is a star.
    let mut parts: Vec<Option<String>> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '*' => {
                if !matches!(parts.last(), Some(None)) {
                    parts.push(None);
                }
            }
            '?' => parts.push(Some(".".into())),
            '[' => {
                let (piece, next) = translate_class(&chars, i);
                parts.push(Some(piece));
                i = next;
            }
            c => parts.push(Some(escape(c))),
        }
    }
    join(&parts)
}

fn escape(c: char) -> String {
    if c.is_ascii_punctuation() || c == ' ' || "\t\n\r\x0b\x0c".contains(c) {
        format!("\\{c}")
    } else {
        c.to_string()
    }
}

/// A `[...]` that starts before `start`: its pattern and where the glob goes on.
fn translate_class(chars: &[char], start: usize) -> (String, usize) {
    let n = chars.len();
    let mut j = start;
    if j < n && chars[j] == '!' {
        j += 1;
    }
    if j < n && chars[j] == ']' {
        j += 1;
    }
    while j < n && chars[j] != ']' {
        j += 1;
    }
    if j >= n {
        return ("\\[".into(), start);
    }
    let inside: String = chars[start..j].iter().collect();
    let stuff = if inside.contains('-') {
        // Split at the hyphens that make ranges, and drop the empty ranges.
        let mut chunks: Vec<Vec<char>> = Vec::new();
        let mut i = start;
        let mut k = if chars[start] == '!' {
            start + 2
        } else {
            start + 1
        };
        while k < j {
            let Some(at) = chars[k..j].iter().position(|&c| c == '-') else {
                break;
            };
            let at = k + at;
            chunks.push(chars[i..at].to_vec());
            i = at + 1;
            k = at + 3;
        }
        if i < j {
            chunks.push(chars[i..j].to_vec());
        } else if let Some(last) = chunks.last_mut() {
            last.push('-');
        }
        for k in (1..chunks.len()).rev() {
            if chunks[k - 1].last() > chunks[k].first() {
                let next = chunks.remove(k);
                chunks[k - 1].pop();
                chunks[k - 1].extend(next.into_iter().skip(1));
            }
        }
        chunks
            .iter()
            .map(|c| {
                c.iter()
                    .collect::<String>()
                    .replace('\\', "\\\\")
                    .replace('-', "\\-")
            })
            .collect::<Vec<_>>()
            .join("-")
    } else {
        inside.replace('\\', "\\\\")
    };
    let mut safe = String::new();
    for c in stuff.chars() {
        if "&~|".contains(c) {
            safe.push('\\');
        }
        safe.push(c);
    }
    let piece = match safe.as_str() {
        "" => "(?!)".to_string(),
        "!" => ".".to_string(),
        _ => match safe.chars().next() {
            Some('!') => format!("[^{}]", &safe[1..]),
            Some('^' | '[') => format!("[\\{safe}]"),
            _ => format!("[{safe}]"),
        },
    };
    (piece, j + 1)
}

/// Each `*` but the last takes as little as it can and is not tried again.
fn join(parts: &[Option<String>]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < parts.len() {
        if let Some(part) = &parts[i] {
            out.push_str(part);
            i += 1;
            continue;
        }
        i += 1;
        let fixed: String = parts[i..].iter().map_while(|p| p.as_deref()).collect();
        let length = parts[i..].iter().take_while(|p| p.is_some()).count();
        i += length;
        if length == 0 {
            out.push_str(".*");
        } else if i == parts.len() {
            out.push_str(".*");
            out.push_str(&fixed);
        } else {
            out.push_str(&format!("(?>.*?{fixed})"));
        }
    }
    format!("\\A(?s:{out})\\Z")
}

pub struct Globs {
    patterns: Vec<pyre::Regex>,
}

impl Globs {
    pub fn new(globs: &[String]) -> Result<Self, pyre::Error> {
        let patterns = globs
            .iter()
            .map(|g| pyre::Regex::new(&translate(g), 0))
            .collect::<Result<_, _>>()?;
        Ok(Self { patterns })
    }

    pub fn matches(&self, name: &str) -> Result<bool, Fatal> {
        // A byte that is not UTF-8 is one character here as in Python.
        for pattern in &self.patterns {
            if pattern.search(name)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }
}

/// The file name at the end of a path, `os.path.basename`.
pub fn base_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// Names that start with a dot, unless `-H`.
pub fn is_hidden(path: &str, check_hidden: bool) -> bool {
    let name = base_name(path);
    !check_hidden && !matches!(name, "" | "." | "..") && name.starts_with('.')
}

/// Decodes a name from the file system.
pub fn name_text(name: &std::ffi::OsStr) -> String {
    text::from_os(name)
}
