//! Writing a correction: its case, its place in the line, and `[sic]` after the word.

use crate::{Fatal, text};

/// `fix_case`: the correction in the case of the word it replaces.
pub fn fix_case(word: &str, fix: &str) -> String {
    if word == text::capitalize(word) {
        fix.split(',')
            .map(|w| text::capitalize(text::strip(w)))
            .collect::<Vec<_>>()
            .join(", ")
    } else if word == word.to_uppercase() {
        fix.to_uppercase()
    } else {
        fix.to_string()
    }
}

/// `[\"'’”)\s]*\[sic\]` with `re.IGNORECASE`, matched at the start of `rest`.
pub(super) fn starts_with_sic(rest: &str) -> bool {
    let rest =
        rest.trim_start_matches(|c| matches!(c, '"' | '\'' | '’' | '”' | ')') || text::is_space(c));
    let mut chars = rest.chars();
    chars.next() == Some('[')
        && matches!(chars.next(), Some('s' | 'S' | 'ſ'))
        && matches!(chars.next(), Some('i' | 'I' | 'İ' | 'ı'))
        && matches!(chars.next(), Some('c' | 'C'))
        && chars.next() == Some(']')
}

/// `re.sub(rf"\b{word}\b", template, line)` for a word of letters, digits, `_`, `-` and apostrophes.
/// `None` when the word is nowhere on its own.
pub(super) fn replace_word(line: &str, word: &str, with: &str) -> Option<String> {
    let boundary = |at: usize| {
        let before = line[..at].chars().next_back().is_some_and(text::is_word);
        let after = line[at..].chars().next().is_some_and(text::is_word);
        before != after
    };
    let mut out = String::new();
    let mut copied = 0;
    let mut from = 0;
    let mut found = false;
    while let Some(at) = line[from..].find(word).map(|at| from + at) {
        let end = at + word.len();
        if boundary(at) && boundary(end) {
            out.push_str(&line[copied..at]);
            out.push_str(with);
            copied = end;
            from = end;
            found = true;
        } else {
            from = at + line[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push_str(&line[copied..]);
    found.then_some(out)
}

/// The escapes `re.sub` reads in a replacement. Only a dictionary of one's own can have any.
pub(super) fn expand_template(template: &str, word: &str) -> Result<String, Fatal> {
    let bad = |what: String| Fatal(format!("re.PatternError: {what}"));
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '\\' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let Some(&next) = chars.get(i + 1) else {
            return Err(bad(format!("bad escape (end of pattern) at position {i}")));
        };
        match next {
            'g' => {
                let rest: String = chars[i + 2..].iter().collect();
                let Some(end) = rest.strip_prefix('<').and_then(|r| r.find('>')) else {
                    return Err(bad(format!("missing group name at position {}", i + 2)));
                };
                let name = &rest[1..=end];
                if name.parse::<u32>().ok() != Some(0) {
                    return Err(bad(format!(
                        "invalid group reference {name} at position {}",
                        i + 3
                    )));
                }
                out.push_str(word);
                i += 2 + name.chars().count() + 2;
                continue;
            }
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            'a' => out.push('\x07'),
            'b' => out.push('\x08'),
            'f' => out.push('\x0c'),
            'v' => out.push('\x0b'),
            '\\' => out.push('\\'),
            '0' => {
                let digits: String = chars[i + 2..]
                    .iter()
                    .take(2)
                    .take_while(|c| ('0'..='7').contains(*c))
                    .collect();
                let code = u32::from_str_radix(&format!("0{digits}"), 8).unwrap_or(0);
                out.extend(char::from_u32(code));
                i += 2 + digits.len();
                continue;
            }
            '1'..='9' => {
                return Err(bad(format!(
                    "invalid group reference {next} at position {}",
                    i + 1
                )));
            }
            c if c.is_ascii_alphabetic() => {
                return Err(bad(format!("bad escape \\{c} at position {i}")));
            }
            c => {
                out.push('\\');
                out.push(c);
            }
        }
        i += 2;
    }
    Ok(out)
}
