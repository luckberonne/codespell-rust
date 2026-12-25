//! Text as the original sees it: Python's `str`, with the bytes that are not UTF-8 kept.

use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::sync::LazyLock;

use regex::Regex;

/// A byte that is not UTF-8 is kept as this plus its value: a private use character, which is no
/// letter, digit or space, like the lone surrogate Python keeps it as (`surrogateescape`).
const ESCAPE: u32 = 0x10FF00;

fn is_escape(c: char) -> bool {
    u32::from(c) >= ESCAPE + 0x80 && u32::from(c) <= ESCAPE + 0xFF
}

fn escape_byte(byte: u8) -> char {
    char::from_u32(ESCAPE + u32::from(byte)).unwrap_or(char::REPLACEMENT_CHARACTER)
}

fn push_clean(out: &mut String, text: &str) {
    if !text.chars().any(is_escape) {
        out.push_str(text);
        return;
    }
    // A real character of the escape range: keep its bytes, so that it is written back as it was.
    for c in text.chars() {
        if is_escape(c) {
            let mut buffer = [0; 4];
            out.extend(c.encode_utf8(&mut buffer).bytes().map(escape_byte));
        } else {
            out.push(c);
        }
    }
}

/// UTF-8 where it is, escaped bytes where it is not.
pub fn decode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        push_clean(&mut out, chunk.valid());
        out.extend(chunk.invalid().iter().copied().map(escape_byte));
    }
    out
}

/// The bytes `decode` came from.
pub fn encode(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        if is_escape(c) {
            out.push((u32::from(c) - ESCAPE) as u8);
        } else {
            let mut buffer = [0; 4];
            out.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
        }
    }
    out
}

/// The code point Python has at this place.
pub fn python_code(c: char) -> u32 {
    if is_escape(c) {
        0xDC00 + u32::from(c) - ESCAPE
    } else {
        u32::from(c)
    }
}

/// What Python prints on stderr (`backslashreplace`).
pub fn for_stderr(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if is_escape(c) {
            out.push_str(&format!("\\u{:04x}", python_code(c)));
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(unix)]
pub fn from_os(value: &OsStr) -> String {
    use std::os::unix::ffi::OsStrExt;
    decode(value.as_bytes())
}

#[cfg(unix)]
pub fn to_os(text: &str) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(encode(text))
}

#[cfg(not(unix))]
pub fn from_os(value: &OsStr) -> String {
    value.to_string_lossy().into_owned()
}

#[cfg(not(unix))]
pub fn to_os(text: &str) -> OsString {
    OsString::from(String::from_utf8_lossy(&encode(text)).into_owned())
}

/// Python's order of strings: by code point.
pub fn order(a: &str, b: &str) -> Ordering {
    a.chars().map(python_code).cmp(b.chars().map(python_code))
}

/// `str.isspace`: Unicode's white space and the four information separators.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

pub fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

pub fn rstrip(text: &str) -> &str {
    text.trim_end_matches(is_space)
}

/// `\w`: letters, numbers and the underscore (not marks, which Rust's `\w` also takes).
pub fn is_word(c: char) -> bool {
    static WORD: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}]$").ok());
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || c == '_';
    }
    let mut buffer = [0; 4];
    WORD.as_ref()
        .is_some_and(|word| word.is_match(c.encode_utf8(&mut buffer)))
}

/// Lines as a text file opened with `newline=""` gives them: ended by `\n`, `\r\n` or `\r`.
pub fn file_lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while at < bytes.len() {
        let end = match bytes[at] {
            b'\n' => at + 1,
            b'\r' if bytes.get(at + 1) == Some(&b'\n') => at + 2,
            b'\r' => at + 1,
            _ => {
                at += 1;
                continue;
            }
        };
        lines.push(&text[start..end]);
        start = end;
        at = end;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `str.splitlines(True)`.
pub fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let breaks = matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !breaks {
            continue;
        }
        let mut end = at + c.len_utf8();
        if c == '\r' && chars.peek().is_some_and(|&(_, next)| next == '\n') {
            chars.next();
            end += 1;
        }
        lines.push(&text[start..end]);
        start = end;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// The title case of one character, where it is not its upper case.
fn title_case(c: char, out: &mut String) {
    let code = u32::from(c);
    let special = match c {
        'ß' => "Ss",
        'ﬀ' => "Ff",
        'ﬁ' => "Fi",
        'ﬂ' => "Fl",
        'ﬃ' => "Ffi",
        'ﬄ' => "Ffl",
        'ﬅ' | 'ﬆ' => "St",
        'և' => "Եւ",
        'ﬓ' => "Մն",
        'ﬔ' => "Մե",
        'ﬕ' => "Մի",
        'ﬖ' => "Վն",
        'ﬗ' => "Մխ",
        '\u{1c4}'..='\u{1c6}' => "\u{1c5}",
        '\u{1c7}'..='\u{1c9}' => "\u{1c8}",
        '\u{1ca}'..='\u{1cc}' => "\u{1cb}",
        '\u{1f1}'..='\u{1f3}' => "\u{1f2}",
        '\u{1fb2}' => "\u{1fba}\u{345}",
        '\u{1fb4}' => "\u{386}\u{345}",
        '\u{1fb7}' => "\u{391}\u{342}\u{345}",
        '\u{1fc2}' => "\u{1fca}\u{345}",
        '\u{1fc4}' => "\u{389}\u{345}",
        '\u{1fc7}' => "\u{397}\u{342}\u{345}",
        '\u{1ff2}' => "\u{1ffa}\u{345}",
        '\u{1ff4}' => "\u{38f}\u{345}",
        '\u{1ff7}' => "\u{3a9}\u{342}\u{345}",
        _ => "",
    };
    if !special.is_empty() {
        out.push_str(special);
        return;
    }
    let single = match code {
        // Letters with a subscript iota have one title case character each.
        0x1F80..=0x1FAF => Some(code | 8),
        0x1FB3 | 0x1FC3 | 0x1FF3 => Some(code + 9),
        0x1FBC | 0x1FCC | 0x1FFC => Some(code),
        // Georgian has an upper case that titles do not use.
        0x10D0..=0x10FA | 0x10FD..=0x10FF => Some(code),
        _ => None,
    };
    match single.and_then(char::from_u32) {
        Some(title) => out.push(title),
        None => out.extend(c.to_uppercase()),
    }
}

/// `str.capitalize`.
pub fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(word.len());
    if first.is_ascii() {
        out.push(first.to_ascii_uppercase());
    } else {
        title_case(first, &mut out);
    }
    if word.is_ascii() {
        out.extend(chars.map(|c| c.to_ascii_lowercase()));
    } else {
        // Lowered as a whole, for the Greek sigma that depends on what is before it.
        let lowered = word.to_lowercase();
        out.extend(lowered.chars().skip(first.to_lowercase().count()));
    }
    out
}

/// `repr(str)`, for messages that quote a value.
pub fn repr(text: &str) -> String {
    static HIDDEN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^[\p{C}\p{Z}]$").ok());
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in text.chars() {
        let mut buffer = [0; 4];
        let printable = c == ' '
            || !(is_escape(c)
                || HIDDEN
                    .as_ref()
                    .is_some_and(|hidden| hidden.is_match(c.encode_utf8(&mut buffer))));
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if printable => out.push(c),
            c => {
                let code = python_code(c);
                if code <= 0xFF {
                    out.push_str(&format!("\\x{code:02x}"));
                } else if code <= 0xFFFF {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    out.push_str(&format!("\\U{code:08x}"));
                }
            }
        }
    }
    out.push(quote);
    out
}

/// `int(str)`: blanks around, a sign, digits of any script with single underscores between them.
/// Values beyond `i64` stop at its limits: they only count lines.
pub fn python_int(text: &str) -> Option<i64> {
    let text = strip(text);
    let (negative, digits) = match text.strip_prefix(['-', '+']) {
        Some(rest) => (text.starts_with('-'), rest),
        None => (false, text),
    };
    let mut value: i64 = 0;
    let mut digit_before = false;
    for c in digits.chars() {
        if c == '_' && digit_before {
            digit_before = false;
            continue;
        }
        let digit = decimal_digit(c)?;
        value = value.saturating_mul(10).saturating_add(i64::from(digit));
        digit_before = true;
    }
    digit_before.then_some(if negative { -value } else { value })
}

/// The value of a character of Unicode's category `Nd`: they come in runs of ten, from zero.
pub fn decimal_digit(c: char) -> Option<u32> {
    static DECIMAL: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\p{Nd}$").ok());
    if c.is_ascii() {
        return c.to_digit(10);
    }
    let is = |code: u32| {
        let mut buffer = [0; 4];
        char::from_u32(code).is_some_and(|c| {
            DECIMAL
                .as_ref()
                .is_some_and(|d| d.is_match(c.encode_utf8(&mut buffer)))
        })
    };
    let code = u32::from(c);
    if !is(code) {
        return None;
    }
    let mut run = 0;
    while is(code - run - 1) {
        run += 1;
    }
    Some(run % 10)
}
