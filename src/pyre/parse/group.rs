//! What follows `(`: groups, lookarounds and inline flags.

use super::*;

impl Parser<'_> {
    pub(super) fn group_name(&self, name: &str, back: usize) -> Result<()> {
        // `str.isidentifier`, near enough: letters, then letters, numbers and marks.
        let mut chars = name.chars();
        let first = chars.next().is_some_and(|c| c == '_' || c.is_alphabetic());
        if first && chars.all(|c| text::is_word(c) || (!c.is_ascii() && c.is_alphabetic())) {
            return Ok(());
        }
        let message = format!("bad character in group name {}", text::repr(name));
        Err(self.error(&message, name.chars().count() + back))
    }

    pub(super) fn group(
        &mut self,
        nodes: &mut Vec<Node>,
        verbose: &mut bool,
        nested: usize,
        first: bool,
    ) -> Result<()> {
        let start = self.at - 1;
        let mut capture = true;
        let mut atomic = false;
        let mut name = None;
        let (mut on, mut off) = (0, 0);
        if self.eat('?') {
            let Some((c, escaped)) = self.get()? else {
                return Err(self.error("unexpected end of pattern", 0));
            };
            match c {
                'P' => {
                    if self.eat('<') {
                        let found = self.take_until('>', "group name")?;
                        self.group_name(&found, 1)?;
                        name = Some(found);
                    } else if self.eat('=') {
                        let found = self.take_until(')', "group name")?;
                        self.group_name(&found, 1)?;
                        let back = found.chars().count() + 1;
                        let Some(&(_, group)) = self.names.iter().find(|(n, _)| *n == found) else {
                            let message = format!("unknown group name {}", text::repr(&found));
                            return Err(self.error(&message, back));
                        };
                        if self.widths[group].is_none() {
                            return Err(self.error("cannot refer to an open group", back));
                        }
                        self.check_lookbehind_group(group)?;
                        nodes.push(Node::Backref(group));
                        return Ok(());
                    } else {
                        let Some((c, escaped)) = self.get()? else {
                            return Err(self.error("unexpected end of pattern", 0));
                        };
                        let shown: String = [Some(c), escaped].into_iter().flatten().collect();
                        let back = shown.chars().count() + 2;
                        return Err(self.error(&format!("unknown extension ?P{shown}"), back));
                    }
                }
                ':' => capture = false,
                '#' => loop {
                    if self.next()?.is_none() {
                        return Err(self.error("missing ), unterminated comment", self.at - start));
                    }
                    if matches!(self.get()?, Some((')', None))) {
                        return Ok(());
                    }
                },
                '=' | '!' | '<' => return self.look(c, start, nodes, *verbose, nested),
                '(' => {
                    let condition = self.take_until(')', "group name")?;
                    if !condition.chars().all(|c| c.is_ascii_digit()) {
                        self.group_name(&condition, 1)?;
                    }
                    return Err(Error::unsupported(&format!(
                        "the conditional group (?({condition})...)"
                    )));
                }
                '>' => {
                    capture = false;
                    atomic = true;
                }
                c if "imsxLau-".contains(c) => match self.inline_flags(c)? {
                    None => {
                        if !first || !nodes.is_empty() {
                            return Err(self.error(
                                "global flags not at the start of the expression",
                                self.at - start,
                            ));
                        }
                        *verbose = self.flags & VERBOSE != 0;
                        return Ok(());
                    }
                    Some(flags) => {
                        (on, off) = flags;
                        capture = false;
                    }
                },
                c => {
                    let shown: String = [Some(c), escaped].into_iter().flatten().collect();
                    let back = shown.chars().count() + 1;
                    return Err(self.error(&format!("unknown extension ?{shown}"), back));
                }
            }
        }
        let group = if capture {
            let number = self.widths.len();
            self.widths.push(None);
            if let Some(name) = name {
                if let Some(&(_, before)) = self.names.iter().find(|(n, _)| *n == name) {
                    let message = format!(
                        "redefinition of group name {} as group {number}; was group {before}",
                        text::repr(&name)
                    );
                    return Err(self.error(&message, name.chars().count() + 1));
                }
                self.names.push((name, number));
            }
            Some(number)
        } else {
            None
        };
        let inner_verbose = (*verbose || on & VERBOSE != 0) && off & VERBOSE == 0;
        let body = self.alternation(inner_verbose, nested + 1)?;
        if !self.eat(')') {
            return Err(self.error("missing ), unterminated subpattern", self.at - start));
        }
        if let Some(number) = group {
            self.widths[number] = Some(self.width(&body));
        }
        nodes.push(if atomic {
            Node::Atomic(body)
        } else {
            Node::Group {
                capture: group,
                on,
                off,
                body,
            }
        });
        Ok(())
    }

    pub(super) fn look(
        &mut self,
        c: char,
        start: usize,
        nodes: &mut Vec<Node>,
        verbose: bool,
        nested: usize,
    ) -> Result<()> {
        let mut kind = c;
        let behind = c == '<';
        let before = self.lookbehind;
        if behind {
            let Some((c, escaped)) = self.get()? else {
                return Err(self.error("unexpected end of pattern", 0));
            };
            if c != '=' && c != '!' {
                let shown: String = [Some(c), escaped].into_iter().flatten().collect();
                let back = shown.chars().count() + 2;
                return Err(self.error(&format!("unknown extension ?<{shown}"), back));
            }
            kind = c;
            if before.is_none() {
                self.lookbehind = Some(self.widths.len());
            }
        }
        let body = self.alternation(verbose, nested + 1)?;
        if behind && before.is_none() {
            self.lookbehind = None;
        }
        if !self.eat(')') {
            return Err(self.error("missing ), unterminated subpattern", self.at - start));
        }
        nodes.push(Node::Look {
            behind,
            negated: kind == '!',
            body,
        });
        Ok(())
    }

    /// `(?i)` turns flags on for everything (`None`); `(?i-s:` for a group.
    pub(super) fn inline_flags(&mut self, first: char) -> Result<Option<(u32, u32)>> {
        let flag = |c: char| match c {
            'i' => Some(IGNORECASE),
            'm' => Some(MULTILINE),
            's' => Some(DOTALL),
            'x' => Some(VERBOSE),
            'a' => Some(ASCII),
            'u' => Some(UNICODE),
            'L' => Some(0),
            _ => None,
        };
        let token = |p: &mut Parser, missing: &str| -> Result<char> {
            match p.get()? {
                Some((c, None)) => Ok(c),
                Some(_) => Ok('\\'),
                None => Err(p.error(missing, 0)),
            }
        };
        let unknown = |p: &Parser, c: char, missing: &str| {
            let message = if c.is_alphabetic() {
                "unknown flag"
            } else {
                missing
            };
            p.error(message, 1)
        };
        let (mut on, mut off) = (0, 0);
        let mut c = first;
        if c != '-' {
            loop {
                if c == 'L' {
                    return Err(self.error(
                        "bad inline flags: cannot use 'L' flag with a str pattern",
                        0,
                    ));
                }
                let value = flag(c).unwrap_or(0);
                on |= value;
                if value & (ASCII | UNICODE) != 0 && on & (ASCII | UNICODE) != value {
                    return Err(self.error(
                        "bad inline flags: flags 'a', 'u' and 'L' are incompatible",
                        0,
                    ));
                }
                c = token(self, "missing -, : or )")?;
                if ")-:".contains(c) {
                    break;
                }
                if flag(c).is_none() {
                    return Err(unknown(self, c, "missing -, : or )"));
                }
            }
        }
        if c == ')' {
            self.flags |= on;
            return Ok(None);
        }
        if c == '-' {
            c = token(self, "missing flag")?;
            if flag(c).is_none() {
                return Err(unknown(self, c, "missing flag"));
            }
            loop {
                let value = flag(c).unwrap_or(0);
                if value & (ASCII | UNICODE) != 0 || c == 'L' {
                    return Err(self.error(
                        "bad inline flags: cannot turn off flags 'a', 'u' and 'L'",
                        0,
                    ));
                }
                off |= value;
                c = token(self, "missing :")?;
                if c == ':' {
                    break;
                }
                if flag(c).is_none() {
                    return Err(unknown(self, c, "missing :"));
                }
            }
        }
        if on & off != 0 {
            return Err(self.error("bad inline flags: flag turned on and off", 1));
        }
        Ok(Some((on, off)))
    }
}
