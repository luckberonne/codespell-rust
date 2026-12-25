//! The user's patterns are Python's: read as Python reads them, run on `fancy-regex`.

mod emit;
mod parse;

use std::fmt;
use std::sync::{LazyLock, OnceLock};

use fancy_regex::{Captures, RegexBuilder};

pub use parse::{DOTALL, Warnings};

#[derive(Debug)]
pub enum Error {
    /// What `re.error` says about the pattern.
    Syntax(String),
    /// Python takes it and this port does not: saying so beats another result.
    Unsupported(String),
    /// Python stops with this exception.
    Fatal(String),
}

impl Error {
    fn syntax(message: &str, pattern: &[char], position: usize) -> Self {
        let mut text = format!("{message} at position {position}");
        if pattern.contains(&'\n') {
            let before = &pattern[..position.min(pattern.len())];
            let line = before.iter().filter(|&&c| c == '\n').count() + 1;
            let column = position
                - before
                    .iter()
                    .rposition(|&c| c == '\n')
                    .map_or(0, |at| at + 1)
                + 1;
            text.push_str(&format!(" (line {line}, column {column})"));
        }
        Self::Syntax(text)
    }

    fn plain(message: &str) -> Self {
        Self::Syntax(message.to_string())
    }

    fn unsupported(what: &str) -> Self {
        Self::Unsupported(what.to_string())
    }

    fn fatal(message: &str) -> Self {
        Self::Fatal(message.to_string())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Syntax(message) | Self::Fatal(message) => f.write_str(message),
            Self::Unsupported(what) => write!(f, "not supported by this port: {what}"),
        }
    }
}

/// Only the user's patterns that need backtracking come near it: the engine hands the others to the
/// `regex` crate, which takes linear time. Python has no limit; this one is a few seconds of work.
const BACKTRACK_LIMIT: usize = 1 << 29;

fn build(pattern: &str) -> Result<fancy_regex::Regex, Error> {
    RegexBuilder::new(pattern)
        .backtrack_limit(BACKTRACK_LIMIT)
        .delegate_size_limit(1 << 27)
        .build()
        .map_err(|error| {
            Error::unsupported(&format!("this pattern, which the engine refuses ({error})"))
        })
}

/// Characters the engine counts as part of a word and Python does not, or the reverse.
fn has_odd_word_characters(text: &str) -> bool {
    static ODD: LazyLock<Option<regex::Regex>> = LazyLock::new(|| {
        regex::Regex::new(
            r"[[\p{Alphabetic}\p{M}\p{Nd}\p{Pc}\p{Join_Control}]--[\p{L}\p{N}_]]|[\p{No}]",
        )
        .ok()
    });
    !text.is_ascii() && ODD.as_ref().is_some_and(|odd| odd.is_match(text))
}

/// One translation of a pattern.
struct Engine {
    regex: fancy_regex::Regex,
    /// The pattern's inline flags and the rest of it.
    source: (String, String),
    /// `regex` that may not end where the search starts, built when it is first needed.
    advancing: OnceLock<Option<fancy_regex::Regex>>,
}

impl Engine {
    fn new(prefix: String, body: String) -> Result<Self, Error> {
        Ok(Self {
            regex: build(&format!("{prefix}{body}"))?,
            source: (prefix, body),
            advancing: OnceLock::new(),
        })
    }

    /// After an empty match Python looks again from the same place, for a match that is not empty
    /// there: `\G` is that place.
    fn advancing(&self) -> Result<&fancy_regex::Regex, crate::Fatal> {
        let (prefix, body) = &self.source;
        self.advancing
            .get_or_init(|| build(&format!("{prefix}(?:{body})(?!\\G)")).ok())
            .as_ref()
            .ok_or_else(|| crate::Fatal("ERROR: a pattern is too large for this port".into()))
    }
}

pub struct Regex {
    fast: Engine,
    exact: Option<Engine>,
    groups: usize,
}

/// A match: where it is, and where its first group is.
#[derive(Clone, Copy)]
pub struct Match {
    pub start: usize,
    pub end: usize,
    group: Option<(usize, usize)>,
}

fn gave_up(error: &fancy_regex::Error) -> crate::Fatal {
    crate::Fatal(format!("ERROR: a pattern took too long to match ({error})"))
}

impl Regex {
    pub fn new(pattern: &str, flags: u32) -> Result<Self, Error> {
        Self::with_warnings(pattern, flags, &mut Warnings::new())
    }

    /// `new`, keeping what Python would warn about.
    pub fn with_warnings(
        pattern: &str,
        flags: u32,
        warnings: &mut Warnings,
    ) -> Result<Self, Error> {
        let parsed = parse::parse(pattern, flags, warnings)?;
        let emit = |exact: bool| -> Result<(Engine, bool), Error> {
            let mut emitter = emit::Emitter {
                exact,
                differs: false,
                out: String::new(),
            };
            emitter.sequence(&parsed.nodes, parsed.flags)?;
            let prefix = if parsed.flags & parse::IGNORECASE != 0 {
                "(?i)"
            } else {
                ""
            };
            Ok((Engine::new(prefix.into(), emitter.out)?, emitter.differs))
        };
        let (fast, differs) = emit(false)?;
        let exact = if differs { Some(emit(true)?.0) } else { None };
        let groups = fast.regex.captures_len() - 1;
        Ok(Self {
            fast,
            exact,
            groups,
        })
    }

    pub fn groups(&self) -> usize {
        self.groups
    }

    fn engine(&self, text: &str) -> &Engine {
        match &self.exact {
            Some(exact) if text.ends_with('\n') || has_odd_word_characters(text) => exact,
            _ => &self.fast,
        }
    }

    /// The first match that starts at `from` or later. With `advance`, not an empty one at `from`.
    fn find_from(
        &self,
        engine: &Engine,
        text: &str,
        from: usize,
        advance: bool,
    ) -> Result<Option<Match>, crate::Fatal> {
        let engine = if advance {
            engine.advancing()?
        } else {
            &engine.regex
        };
        if self.groups == 0 {
            let found = engine.find_from_pos(text, from).map_err(|e| gave_up(&e))?;
            return Ok(found.map(|m| Match {
                start: m.start(),
                end: m.end(),
                group: None,
            }));
        }
        let found: Option<Captures> = engine
            .captures_from_pos(text, from)
            .map_err(|e| gave_up(&e))?;
        Ok(found.and_then(|captures| {
            captures.get(0).map(|whole| Match {
                start: whole.start(),
                end: whole.end(),
                group: captures.get(1).map(|g| (g.start(), g.end())),
            })
        }))
    }

    /// Every match, as `re.finditer` walks them: an empty one may follow one that is not, and one
    /// that is not may start where an empty one did.
    pub fn find_all(&self, text: &str) -> Result<Vec<Match>, crate::Fatal> {
        let mut found = Vec::new();
        let (mut from, mut advance) = (0, false);
        // Chosen once: it reads the whole text.
        let engine = self.engine(text);
        while let Some(next) = self.find_from(engine, text, from, advance)? {
            found.push(next);
            (from, advance) = (next.end, next.end == next.start);
        }
        Ok(found)
    }

    /// `re.search`, and `re.match` for a pattern that starts with `\A`.
    pub fn search(&self, text: &str) -> Result<Option<Match>, crate::Fatal> {
        self.find_from(self.engine(text), text, 0, false)
    }

    /// `re.sub` with a fixed replacement.
    pub fn replace_all(&self, text: &str, with: &str) -> Result<String, crate::Fatal> {
        let mut out = String::with_capacity(text.len());
        let mut copied = 0;
        for m in self.find_all(text)? {
            out.push_str(&text[copied..m.start]);
            out.push_str(with);
            copied = m.end;
        }
        out.push_str(&text[copied..]);
        Ok(out)
    }

    /// The text of one of `re.findall`'s results: the group when the pattern has one.
    pub fn found_text<'t>(&self, text: &'t str, m: &Match) -> &'t str {
        match (self.groups, m.group) {
            (0, _) => &text[m.start..m.end],
            (_, Some((start, end))) => &text[start..end],
            (_, None) => "",
        }
    }
}
