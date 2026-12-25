//! A parsed Python pattern written in the syntax of `fancy-regex`.

use std::fmt::Write;

use super::Error;
use super::parse::{ASCII, At, Category, DOTALL, Greed, IGNORECASE, Item, MULTILINE, Node};

pub struct Emitter {
    /// Python's word boundary and `$` written out with lookarounds. Without it, `\b` and `$` are the
    /// engine's own, much faster, and the same on text that has none of the characters they differ on.
    pub exact: bool,
    /// The pattern has something that `exact` changes.
    pub differs: bool,
    pub out: String,
}

fn category_class(category: Category, ascii: bool) -> &'static str {
    match (category, ascii) {
        (Category::Digit, false) => r"\p{Nd}",
        (Category::Digit, true) => "0-9",
        (Category::Space, false) => r"\s\x1c-\x1f",
        (Category::Space, true) => r" \t\n\r\x0c\x0b",
        (Category::Word, false) => r"\p{L}\p{N}_",
        (Category::Word, true) => "0-9A-Za-z_",
    }
}

/// The character a code point of a Python pattern stands for, if text can hold it.
fn character(code: u32) -> Option<char> {
    match code {
        // A lone surrogate is how a byte that is not UTF-8 is written.
        0xDC80..=0xDCFF => char::from_u32(0x10FF00 + code - 0xDC00),
        _ => char::from_u32(code),
    }
}

/// Python ignores case between `i`, `I`, `İ` and `ı`; the engine only between the first two.
fn is_i(c: char) -> bool {
    matches!(c, 'i' | 'I' | 'İ' | 'ı')
}

impl Emitter {
    pub fn sequence(&mut self, nodes: &[Node], flags: u32) -> Result<(), Error> {
        for node in nodes {
            self.node(node, flags)?;
        }
        Ok(())
    }

    fn literal(&mut self, c: char, flags: u32) {
        if flags & IGNORECASE != 0 {
            if flags & ASCII != 0 && c.is_ascii_alphabetic() {
                let _ = write!(
                    self.out,
                    "(?-i:[{}{}])",
                    c.to_ascii_lowercase(),
                    c.to_ascii_uppercase()
                );
                return;
            }
            if flags & ASCII == 0 && is_i(c) {
                self.out.push_str("[iIİı]");
                return;
            }
        }
        let _ = write!(self.out, r"\x{{{:x}}}", u32::from(c));
    }

    fn class(&mut self, negated: bool, items: &[Item], flags: u32) {
        let ascii = flags & ASCII != 0;
        let ignore = flags & IGNORECASE != 0;
        let mut inside = String::new();
        let mut has_i = false;
        for item in items {
            match *item {
                Item::Char(code) => {
                    if let Some(c) = character(code) {
                        has_i |= is_i(c);
                        let _ = write!(inside, r"\x{{{:x}}}", u32::from(c));
                    }
                }
                Item::Range(low, high) => {
                    // Surrogates are not characters: cut them out, and keep the escaped bytes.
                    for (from, to) in [(low, high.min(0xD7FF)), (low.max(0xE000), high)] {
                        if from <= to {
                            has_i |= ['i', 'I', 'İ', 'ı']
                                .iter()
                                .any(|&c| (from..=to).contains(&u32::from(c)));
                            let _ = write!(inside, r"\x{{{from:x}}}-\x{{{to:x}}}");
                        }
                    }
                    let (from, to) = (low.max(0xDC80), high.min(0xDCFF));
                    if from <= to
                        && let (Some(from), Some(to)) = (character(from), character(to))
                    {
                        let _ = write!(
                            inside,
                            r"\x{{{:x}}}-\x{{{:x}}}",
                            u32::from(from),
                            u32::from(to)
                        );
                    }
                }
                Item::Category(category, false) => inside.push_str(category_class(category, ascii)),
                Item::Category(category, true) => {
                    let _ = write!(inside, "[^{}]", category_class(category, ascii));
                }
            }
        }
        if ignore && !ascii && has_i {
            inside.push_str("iIİı");
        }
        if inside.is_empty() {
            // Nothing: matches no character, or any when negated.
            self.out
                .push_str(if negated { r"[\s\S]" } else { r"[^\s\S]" });
            return;
        }
        let _ = write!(self.out, "[{}{inside}]", if negated { "^" } else { "" });
    }

    fn at(&mut self, at: At, flags: u32) {
        let ascii = flags & ASCII != 0;
        let word = if ascii {
            "[0-9A-Za-z_]"
        } else {
            r"[\p{L}\p{N}_]"
        };
        match at {
            At::Start => self.out.push_str(r"\A"),
            At::End => self.out.push_str(r"\z"),
            At::Caret if flags & MULTILINE != 0 => self.out.push_str("(?m:^)"),
            At::Caret => self.out.push_str(r"\A"),
            At::Dollar if flags & MULTILINE != 0 => self.out.push_str("(?m:$)"),
            At::Dollar => {
                self.differs = true;
                // Also just before a last newline.
                self.out
                    .push_str(if self.exact { r"(?=\n\z|\z)" } else { r"\z" });
            }
            At::Boundary | At::NotBoundary => {
                self.differs = true;
                let boundary = at == At::Boundary;
                if !self.exact && !ascii {
                    self.out.push_str(if boundary { r"\b" } else { r"\B" });
                } else if boundary {
                    let _ = write!(self.out, "(?:(?<={word})(?!{word})|(?<!{word})(?={word}))");
                } else {
                    let _ = write!(self.out, "(?:(?<={word})(?={word})|(?<!{word})(?!{word}))");
                }
            }
        }
    }

    fn node(&mut self, node: &Node, flags: u32) -> Result<(), Error> {
        match node {
            Node::Literal(code) => match character(*code) {
                Some(c) => self.literal(c, flags),
                None => self.out.push_str(r"[^\s\S]"),
            },
            Node::Any if flags & DOTALL != 0 => self.out.push_str("(?s:.)"),
            Node::Any => self.out.push_str(r"[^\n]"),
            Node::Class { negated, items } => self.class(*negated, items, flags),
            Node::At(at) => self.at(*at, flags),
            Node::Repeat { min, node, .. } if matches!(**node, Node::Look { .. }) => {
                // The engine refuses to repeat a lookaround. Repeating what takes no text is
                // matching it once, or, when none is needed, not needing it.
                self.out.push_str("(?:");
                self.node(node, flags)?;
                self.out.push_str(if *min == 0 { "|)" } else { ")" });
            }
            Node::Repeat {
                min,
                max,
                greed,
                node,
            } => {
                if *greed == Greed::Possessive {
                    self.out.push_str("(?>");
                }
                self.out.push_str("(?:");
                self.node(node, flags)?;
                self.out.push(')');
                let _ = match (min, max) {
                    (0, None) => write!(self.out, "*"),
                    (1, None) => write!(self.out, "+"),
                    (min, None) => write!(self.out, "{{{min},}}"),
                    (min, Some(max)) => write!(self.out, "{{{min},{max}}}"),
                };
                match greed {
                    Greed::Lazy => self.out.push('?'),
                    Greed::Possessive => self.out.push(')'),
                    Greed::Greedy => {}
                }
            }
            Node::Group {
                capture,
                on,
                off,
                body,
            } => {
                let inside = (flags | on) & !off;
                self.out
                    .push_str(if capture.is_some() { "(" } else { "(?:" });
                // The engine reads literals and classes under its own flag: turn it on or off with ours.
                let change = match (flags & IGNORECASE != 0, inside & IGNORECASE != 0) {
                    (false, true) => Some("(?i:"),
                    (true, false) => Some("(?-i:"),
                    _ => None,
                };
                self.out.push_str(change.unwrap_or_default());
                self.sequence(body, inside)?;
                if change.is_some() {
                    self.out.push(')');
                }
                self.out.push(')');
            }
            Node::Branch(branches) => {
                self.out.push_str("(?:");
                for (number, branch) in branches.iter().enumerate() {
                    if number > 0 {
                        self.out.push('|');
                    }
                    self.sequence(branch, flags)?;
                }
                self.out.push(')');
            }
            Node::Look {
                behind,
                negated,
                body,
            } => {
                self.out.push_str(match (behind, negated) {
                    (false, false) => "(?=",
                    (false, true) => "(?!",
                    (true, false) => "(?<=",
                    (true, true) => "(?<!",
                });
                self.sequence(body, flags)?;
                self.out.push(')');
            }
            Node::Atomic(body) => {
                self.out.push_str("(?>");
                self.sequence(body, flags)?;
                self.out.push(')');
            }
            Node::Backref(group) => {
                if flags & IGNORECASE != 0 {
                    return Err(Error::unsupported(
                        "a backreference in a pattern that ignores case",
                    ));
                }
                let _ = write!(self.out, r"(?:\{group})");
            }
        }
        Ok(())
    }
}
