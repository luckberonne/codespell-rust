//! What follows a backslash: characters, categories, anchors and references to groups.

use super::*;

impl Parser<'_> {
    /// Hex digits after `\x`, `\u` or `\U`.
    pub(super) fn hex_escape(&mut self, letter: char, length: usize) -> Result<u32> {
        let digits = self.take_while(length, |c| c.is_ascii_hexdigit());
        let escape = format!("\\{letter}{digits}");
        if digits.len() != length {
            return Err(self.error(&format!("incomplete escape {escape}"), escape.len()));
        }
        match u32::from_str_radix(&digits, 16) {
            Ok(code) if code <= 0x10FFFF => Ok(code),
            _ => Err(self.error(&format!("bad escape {escape}"), escape.len())),
        }
    }

    /// The escapes that are one character everywhere.
    pub(super) fn simple_escape(c: char) -> Option<u32> {
        Some(match c {
            'a' => 7,
            'b' => 8,
            'f' => 12,
            'n' => 10,
            'r' => 13,
            't' => 9,
            'v' => 11,
            '\\' => 92,
            _ => return None,
        })
    }

    pub(super) fn category(c: char) -> Option<Item> {
        Some(match c {
            'd' => Item::Category(Category::Digit, false),
            'D' => Item::Category(Category::Digit, true),
            's' => Item::Category(Category::Space, false),
            'S' => Item::Category(Category::Space, true),
            'w' => Item::Category(Category::Word, false),
            'W' => Item::Category(Category::Word, true),
            _ => return None,
        })
    }

    /// `\x41`, `\u..`, `\U..`, `\N{..}` and unknown letters: what classes and patterns share.
    pub(super) fn literal_escape(&mut self, c: char) -> Result<u32> {
        match c {
            'x' => self.hex_escape('x', 2),
            'u' => self.hex_escape('u', 4),
            'U' => self.hex_escape('U', 8),
            'N' => {
                if !self.eat('{') {
                    return Err(self.error("missing {", 0));
                }
                let name = self.take_until('}', "character name")?;
                // No Unicode name is written any other way.
                let possible = name.starts_with(|c: char| c.is_ascii_alphabetic())
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-');
                if !possible {
                    let message = format!("undefined character name {}", text::repr(&name));
                    return Err(self.error(&message, name.chars().count() + 4));
                }
                Err(Error::unsupported(&format!(
                    "the named character \\N{{{name}}}"
                )))
            }
            c if c.is_ascii_alphabetic() => Err(self.error(&format!("bad escape \\{c}"), 2)),
            c => Ok(u32::from(c)),
        }
    }

    pub(super) fn class_escape(&mut self, c: char) -> Result<Item> {
        if let Some(code) = Self::simple_escape(c) {
            return Ok(Item::Char(code));
        }
        if let Some(category) = Self::category(c) {
            return Ok(category);
        }
        match c {
            '0'..='7' => {
                let digits = format!("{c}{}", self.take_while(2, |c| ('0'..='7').contains(&c)));
                let code = u32::from_str_radix(&digits, 8).unwrap_or(0);
                if code > 0o377 {
                    let message = format!("octal escape value \\{digits} outside of range 0-0o377");
                    return Err(self.error(&message, digits.len() + 1));
                }
                Ok(Item::Char(code))
            }
            '8' | '9' => Err(self.error(&format!("bad escape \\{c}"), 2)),
            c => self.literal_escape(c).map(Item::Char),
        }
    }

    pub(super) fn escape(&mut self, c: char) -> Result<Node> {
        if let Some(category) = Self::category(c) {
            return Ok(Node::Class {
                negated: false,
                items: vec![category],
            });
        }
        let at = match c {
            'A' => Some(At::Start),
            'Z' => Some(At::End),
            'b' => Some(At::Boundary),
            'B' => Some(At::NotBoundary),
            _ => None,
        };
        if let Some(at) = at {
            return Ok(Node::At(at));
        }
        if let Some(code) = Self::simple_escape(c) {
            return Ok(Node::Literal(code));
        }
        match c {
            '0' => {
                let digits = self.take_while(2, |c| ('0'..='7').contains(&c));
                Ok(Node::Literal(
                    u32::from_str_radix(&format!("0{digits}"), 8).unwrap_or(0),
                ))
            }
            '1'..='9' => self.group_reference(c),
            c => self.literal_escape(c).map(Node::Literal),
        }
    }

    /// `\1` to `\99`, or three octal digits.
    pub(super) fn group_reference(&mut self, first: char) -> Result<Node> {
        let mut digits = String::from(first);
        if let Some(second) = self.peek().filter(char::is_ascii_digit) {
            self.at += 1;
            digits.push(second);
            let octal = |c: char| ('0'..='7').contains(&c);
            if octal(first) && octal(second) && self.peek().is_some_and(octal) {
                digits.extend(self.peek());
                self.at += 1;
                let code = u32::from_str_radix(&digits, 8).unwrap_or(0);
                if code > 0o377 {
                    let message = format!("octal escape value \\{digits} outside of range 0-0o377");
                    return Err(self.error(&message, digits.len() + 1));
                }
                return Ok(Node::Literal(code));
            }
        }
        let group: usize = digits.parse().unwrap_or(usize::MAX);
        if group < self.widths.len() {
            if self.widths[group].is_none() {
                return Err(self.error("cannot refer to an open group", digits.len() + 1));
            }
            self.check_lookbehind_group(group)?;
            return Ok(Node::Backref(group));
        }
        Err(self.error(&format!("invalid group reference {group}"), digits.len()))
    }

    pub(super) fn check_lookbehind_group(&self, group: usize) -> Result<()> {
        if let Some(first_inside) = self.lookbehind {
            if self.widths.get(group).copied().flatten().is_none() {
                return Err(self.error("cannot refer to an open group", 0));
            }
            if group >= first_inside {
                return Err(self.error(
                    "cannot refer to group defined in the same lookbehind subpattern",
                    0,
                ));
            }
        }
        Ok(())
    }
}
