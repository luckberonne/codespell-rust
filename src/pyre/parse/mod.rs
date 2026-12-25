//! Python's `re` pattern syntax, read the way `re._parser` reads it: the same tree and the same errors.

mod escape;
mod group;
mod width;

use super::Error;
use crate::text;

pub const IGNORECASE: u32 = 1;
pub const MULTILINE: u32 = 2;
pub const DOTALL: u32 = 4;
pub const VERBOSE: u32 = 8;
pub const ASCII: u32 = 16;
pub const UNICODE: u32 = 32;

const MAXREPEAT: u64 = 4_294_967_295;
const MAXWIDTH: u128 = 1 << 64;
/// Groups nested deeper than this would use up the stack: Python stops with a `RecursionError`.
const MAXNESTING: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Category {
    Digit,
    Space,
    Word,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Char(u32),
    Range(u32, u32),
    /// A category, and whether it is negated (`\D`).
    Category(Category, bool),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At {
    /// `^`
    Caret,
    /// `$`
    Dollar,
    /// `\A`
    Start,
    /// `\Z`
    End,
    Boundary,
    NotBoundary,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Greed {
    Greedy,
    Lazy,
    Possessive,
}

#[derive(Debug)]
pub enum Node {
    Literal(u32),
    Any,
    Class {
        negated: bool,
        items: Vec<Item>,
    },
    At(At),
    Repeat {
        min: u64,
        max: Option<u64>,
        greed: Greed,
        node: Box<Node>,
    },
    /// A plain or numbered group, with the flags it turns on and off.
    Group {
        capture: Option<usize>,
        on: u32,
        off: u32,
        body: Vec<Node>,
    },
    Branch(Vec<Vec<Node>>),
    Look {
        behind: bool,
        negated: bool,
        body: Vec<Node>,
    },
    Atomic(Vec<Node>),
    Backref(usize),
}

pub struct Pattern {
    pub nodes: Vec<Node>,
    pub flags: u32,
}

/// What Python warns about while reading a pattern, in order.
pub type Warnings = Vec<String>;

struct Parser<'a> {
    chars: &'a [char],
    /// The next token: one character, or a backslash and the one after it.
    at: usize,
    flags: u32,
    /// Width of each closed group; group 0 and open ones have none.
    widths: Vec<Option<(u128, u128)>>,
    names: Vec<(String, usize)>,
    lookbehind: Option<usize>,
    depth: usize,
    warnings: &'a mut Warnings,
}

type Result<T> = std::result::Result<T, Error>;

impl Parser<'_> {
    /// The next token, as text: empty at the end.
    pub(super) fn next(&self) -> Result<Option<(char, Option<char>)>> {
        match self.chars.get(self.at) {
            None => Ok(None),
            Some('\\') => match self.chars.get(self.at + 1) {
                Some(&c) => Ok(Some(('\\', Some(c)))),
                None => Err(self.error_at("bad escape (end of pattern)", self.chars.len() - 1)),
            },
            Some(&c) => Ok(Some((c, None))),
        }
    }

    pub(super) fn get(&mut self) -> Result<Option<(char, Option<char>)>> {
        let token = self.next()?;
        if let Some((_, escaped)) = token {
            self.at += if escaped.is_some() { 2 } else { 1 };
        }
        Ok(token)
    }

    pub(super) fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied().filter(|&c| c != '\\')
    }

    pub(super) fn eat(&mut self, wanted: char) -> bool {
        let found = self.peek() == Some(wanted);
        if found {
            self.at += 1;
        }
        found
    }

    /// Python's tokenizer reads one token ahead: a lone backslash at the end is its error as soon
    /// as everything before it has been taken, whatever else is wrong there.
    pub(super) fn error_at(&self, message: &str, position: usize) -> Error {
        let backslashes = self.chars.iter().rev().take_while(|&&c| c == '\\').count();
        if backslashes % 2 == 1 && self.at + 1 >= self.chars.len() {
            let end = self.chars.len() - 1;
            return Error::syntax("bad escape (end of pattern)", self.chars, end);
        }
        Error::syntax(message, self.chars, position)
    }

    /// An error `back` characters before the next token.
    pub(super) fn error(&self, message: &str, back: usize) -> Error {
        self.error_at(message, self.at.saturating_sub(back))
    }

    pub(super) fn take_while(&mut self, most: usize, wanted: impl Fn(char) -> bool) -> String {
        let mut out = String::new();
        while out.len() < most {
            match self.peek() {
                Some(c) if wanted(c) => out.push(c),
                _ => break,
            }
            self.at += 1;
        }
        out
    }

    pub(super) fn take_until(&mut self, terminator: char, what: &str) -> Result<String> {
        let mut out = String::new();
        loop {
            match self.get()? {
                None if out.is_empty() => return Err(self.error(&format!("missing {what}"), 0)),
                None => {
                    let message = format!("missing {terminator}, unterminated name");
                    return Err(self.error(&message, out.chars().count()));
                }
                Some((c, None)) if c == terminator => {
                    if out.is_empty() {
                        return Err(self.error(&format!("missing {what}"), 1));
                    }
                    return Ok(out);
                }
                Some((c, escaped)) => {
                    out.push(c);
                    out.extend(escaped);
                }
            }
        }
    }

    pub(super) fn alternation(&mut self, verbose: bool, nested: usize) -> Result<Vec<Node>> {
        self.depth += 1;
        if self.depth > MAXNESTING {
            return Err(Error::unsupported("groups nested this deep"));
        }
        let mut branches = Vec::new();
        let mut verbose = verbose;
        loop {
            let first = nested == 0 && branches.is_empty();
            branches.push(self.sequence(verbose, nested + 1, first)?);
            if !self.eat('|') {
                break;
            }
            if nested == 0 {
                verbose = self.flags & VERBOSE != 0;
            }
        }
        self.depth -= 1;
        Ok(if branches.len() == 1 {
            branches.remove(0)
        } else {
            vec![Node::Branch(branches)]
        })
    }

    pub(super) fn sequence(
        &mut self,
        verbose: bool,
        nested: usize,
        first: bool,
    ) -> Result<Vec<Node>> {
        let mut verbose = verbose;
        let mut nodes: Vec<Node> = Vec::new();
        // A bare `(?:...)` is spliced in, but a repeat right after it still sees it as one item.
        while let Some((c, escaped)) = self.next()? {
            if escaped.is_none() && (c == '|' || c == ')') {
                break;
            }
            self.get()?;
            if verbose && escaped.is_none() {
                if " \t\n\r\x0b\x0c".contains(c) {
                    continue;
                }
                if c == '#' {
                    while !matches!(self.get()?, None | Some(('\n', None))) {}
                    continue;
                }
            }
            match (c, escaped) {
                ('\\', Some(letter)) => nodes.push(self.escape(letter)?),
                ('[', _) => nodes.push(self.class()?),
                ('*' | '+' | '?' | '{', _) => self.repeat(c, &mut nodes)?,
                ('.', _) => nodes.push(Node::Any),
                ('(', _) => self.group(&mut nodes, &mut verbose, nested, first)?,
                ('^', _) => nodes.push(Node::At(At::Caret)),
                ('$', _) => nodes.push(Node::At(At::Dollar)),
                (c, _) => nodes.push(Node::Literal(text::python_code(c))),
            }
        }
        Ok(nodes)
    }

    pub(super) fn class(&mut self) -> Result<Node> {
        let here = self.at - 1;
        if self.peek() == Some('[') {
            self.warnings
                .push(format!("Possible nested set at position {}", self.at));
        }
        let negated = self.eat('^');
        let mut items: Vec<Item> = Vec::new();
        let push = |items: &mut Vec<Item>, item: Item| {
            if !items.contains(&item) {
                items.push(item);
            }
        };
        let unterminated = |p: &Parser| p.error("unterminated character set", p.at - here);
        loop {
            let (c, escaped) = match self.get()? {
                None => return Err(unterminated(self)),
                Some(token) => token,
            };
            if c == ']' && escaped.is_none() && !items.is_empty() {
                break;
            }
            let low = match escaped {
                Some(letter) => self.class_escape(letter)?,
                None => {
                    if !items.is_empty() && "-&~|".contains(c) && self.peek() == Some(c) {
                        self.warn_set(c, self.at - 1);
                    }
                    Item::Char(text::python_code(c))
                }
            };
            if !self.eat('-') {
                push(&mut items, low);
                continue;
            }
            let (to, to_escaped) = match self.get()? {
                None => return Err(unterminated(self)),
                Some(token) => token,
            };
            if to == ']' && to_escaped.is_none() {
                push(&mut items, low);
                push(&mut items, Item::Char(u32::from('-')));
                break;
            }
            let high = match to_escaped {
                Some(letter) => self.class_escape(letter)?,
                None => {
                    if to == '-' {
                        self.warn_set(to, self.at.saturating_sub(2));
                    }
                    Item::Char(text::python_code(to))
                }
            };
            let mut shown = String::from(c);
            shown.extend(escaped);
            shown.push('-');
            shown.push(to);
            shown.extend(to_escaped);
            match (low, high) {
                (Item::Char(low), Item::Char(high)) if low <= high => {
                    push(&mut items, Item::Range(low, high))
                }
                _ => {
                    let back = shown.chars().count();
                    return Err(self.error(&format!("bad character range {shown}"), back));
                }
            }
        }
        Ok(Node::Class { negated, items })
    }

    /// Syntax that may one day mean a set operation.
    pub(super) fn warn_set(&mut self, symbol: char, position: usize) {
        let name = match symbol {
            '-' => "difference",
            '&' => "intersection",
            '~' => "symmetric difference",
            _ => "union",
        };
        self.warnings
            .push(format!("Possible set {name} at position {position}"));
    }

    pub(super) fn repeat(&mut self, symbol: char, nodes: &mut Vec<Node>) -> Result<()> {
        let here = self.at;
        let (min, max) = match symbol {
            '?' => (0, Some(1)),
            '*' => (0, None),
            '+' => (1, None),
            _ => {
                if self.peek() == Some('}') {
                    nodes.push(Node::Literal(u32::from('{')));
                    return Ok(());
                }
                let low = self.take_while(usize::MAX, |c| c.is_ascii_digit());
                let high = if self.eat(',') {
                    self.take_while(usize::MAX, |c| c.is_ascii_digit())
                } else {
                    low.clone()
                };
                if !self.eat('}') {
                    // Not a repeat after all: a plain brace.
                    nodes.push(Node::Literal(u32::from('{')));
                    self.at = here;
                    return Ok(());
                }
                let number = |digits: &str| -> Result<Option<u64>> {
                    if digits.is_empty() {
                        return Ok(None);
                    }
                    match digits.parse::<u64>() {
                        Ok(n) if n < MAXREPEAT => Ok(Some(n)),
                        _ => Err(Error::fatal(
                            "OverflowError: the repetition number is too large",
                        )),
                    }
                };
                let min = number(&low)?.unwrap_or(0);
                let max = number(&high)?;
                if max.is_some_and(|max| max < min) {
                    return Err(self.error("min repeat greater than max repeat", self.at - here));
                }
                (min, max)
            }
        };
        match nodes.last() {
            None | Some(Node::At(_)) => {
                return Err(self.error("nothing to repeat", self.at - here + 1));
            }
            Some(Node::Repeat { .. }) => {
                return Err(self.error("multiple repeat", self.at - here + 1));
            }
            _ => {}
        }
        let greed = if self.eat('?') {
            Greed::Lazy
        } else if self.eat('+') {
            Greed::Possessive
        } else {
            Greed::Greedy
        };
        if let Some(node) = nodes.pop() {
            nodes.push(Node::Repeat {
                min,
                max,
                greed,
                node: Box::new(node),
            });
        }
        Ok(())
    }
}

pub fn parse(pattern: &str, flags: u32, warnings: &mut Warnings) -> Result<Pattern> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut parser = Parser {
        chars: &chars,
        at: 0,
        flags,
        widths: vec![None],
        names: Vec::new(),
        lookbehind: None,
        depth: 0,
        warnings,
    };
    let nodes = parser.alternation(flags & VERBOSE != 0, 0)?;
    if parser.flags & ASCII != 0 && parser.flags & UNICODE != 0 {
        return Err(Error::fatal(
            "ValueError: ASCII and UNICODE flags are incompatible",
        ));
    }
    if parser.at < chars.len() {
        return Err(parser.error("unbalanced parenthesis", 0));
    }
    parser.check_lookbehind_widths(&nodes)?;
    Ok(Pattern {
        nodes,
        flags: parser.flags,
    })
}
