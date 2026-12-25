//! Finding misspellings in a file's lines, and saying so.

mod comments;
mod rewrite;
mod uri;

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

pub use rewrite::fix_case;
use rewrite::{expand_template, replace_word, starts_with_sic};
pub use uri::UriPattern;

use crate::dictionary::{Misspelling, Misspellings};
use crate::interactive::Question;
use crate::options::Options;
use crate::output::{Colors, Output};
use crate::{Fatal, pyre, text};

const ENCODING: u32 = 1;
const BINARY_FILE: u32 = 2;
const DISABLED_FIXES: u32 = 4;
const NON_AUTOMATIC_FIXES: u32 = 8;
const FIXES: u32 = 16;
pub const CONFIG_FILES: u32 = 32;

/// Everything that stays the same from file to file.
pub struct Checker {
    pub options: Options,
    pub colors: Colors,
    pub misspellings: Misspellings,
    pub ignore_words_cased: HashSet<String>,
    pub uri_ignore_words: HashSet<String>,
    pub exclude_lines: HashSet<String>,
    pub word_regex: pyre::Regex,
    pub ignore_regex: Option<pyre::Regex>,
    pub multiline_regex: Option<pyre::Regex>,
    pub uri_regex: UriPattern,
    pub context: Option<(i64, i64)>,
    /// How many times each fixable word was found.
    pub summary: HashMap<String, u64>,
}

/// A word where it was found: in the line with the ignored patterns blanked.
struct Word<'a> {
    text: &'a str,
    start: usize,
    end: usize,
}

/// One file's lines and what has been done to them.
pub struct Fragment {
    /// Matched by `--ignore-multiline-regex`: left as it is.
    pub ignored: bool,
    pub first_line: i64,
    pub lines: Vec<String>,
}

#[derive(Default)]
pub struct Changes {
    pub any: bool,
    pub made: Vec<(i64, String, String)>,
}

/// Answers for the rest of a file: the word, whether to fix, and the replacement as the dictionary has it.
type Asked = HashMap<String, (bool, String)>;

impl Checker {
    pub fn warns(&self, level: u32) -> bool {
        self.options.quiet_level & level == 0
    }

    pub fn warns_encoding(&self) -> bool {
        self.warns(ENCODING)
    }

    pub fn warns_binary(&self) -> bool {
        self.warns(BINARY_FILE)
    }

    pub fn lists_fixes(&self) -> bool {
        self.warns(FIXES)
    }

    fn count(&mut self, word: &str) {
        if self.options.summary {
            *self.summary.entry(word.to_string()).or_default() += 1;
        }
    }

    /// The `  | reason` to print after a suggestion, or `None` when it is not to be printed.
    fn reason(&self, misspelling: &Misspelling) -> Option<String> {
        if misspelling.reason.is_empty() {
            return self.warns(NON_AUTOMATIC_FIXES).then(String::new);
        }
        self.warns(DISABLED_FIXES).then(|| {
            format!(
                "  | {}{}{}",
                self.colors.file, misspelling.reason, self.colors.disable
            )
        })
    }

    fn words<'a>(&self, text: &'a str) -> Result<Vec<Word<'a>>, Fatal> {
        Ok(self
            .word_regex
            .find_all(text)?
            .into_iter()
            .map(|m| Word {
                text: &text[m.start..m.end],
                start: m.start,
                end: m.end,
            })
            .collect())
    }

    fn blank_ignored<'a>(&self, text: &'a str) -> Result<std::borrow::Cow<'a, str>, Fatal> {
        Ok(match &self.ignore_regex {
            Some(ignore) => ignore.replace_all(text, " ")?.into(),
            None => text.into(),
        })
    }

    /// `word_regex.findall`: the group of a pattern that has one. More than one gives tuples, which the
    /// original cannot use.
    fn find_words<'a>(
        &self,
        regex: &pyre::Regex,
        text: &'a str,
        tuple_error: &str,
    ) -> Result<Vec<&'a str>, Fatal> {
        let found = regex.find_all(text)?;
        if regex.groups() > 1 && !found.is_empty() {
            return Err(Fatal(tuple_error.to_string()));
        }
        Ok(found.iter().map(|m| regex.found_text(text, m)).collect())
    }

    /// `-f`: the words of the file's name. Returns how many are wrong.
    pub fn check_name(&mut self, name: &str, out: &mut Output) -> Result<u64, Fatal> {
        let blanked = self.blank_ignored(name)?;
        let words = self.find_words(
            &self.word_regex,
            &blanked,
            "AttributeError: 'tuple' object has no attribute 'lower'",
        )?;
        let words: Vec<String> = words.into_iter().map(str::to_string).collect();
        let mut bad = 0;
        for word in words {
            if self.ignore_words_cased.contains(&word) {
                continue;
            }
            let lower = word.to_lowercase();
            let Some(misspelling) = self.misspellings.get(lower.as_str()) else {
                continue;
            };
            let fix = misspelling.fix;
            let fixed = fix_case(&word, &misspelling.data);
            let reason = self.reason(misspelling);
            if fix {
                self.count(&lower);
            }
            let Some(reason) = reason else {
                continue;
            };
            bad += 1;
            let c = &self.colors;
            out.line(&format!(
                "{}{name}{d}: {}{word}{d} ==> {}{fixed}{d}{reason}",
                c.file,
                c.wrong,
                c.right,
                d = c.disable
            ))?;
        }
        Ok(bad)
    }

    /// Drops the matches that are words of a URI the user said to ignore there, one match each.
    fn apply_uri_ignore_words<'a>(
        &self,
        matches: &mut Vec<Word<'a>>,
        line: &str,
    ) -> Result<(), Fatal> {
        if self.uri_ignore_words.is_empty() {
            return Ok(());
        }
        // Counted first and dropped in one pass: a line may hold any number of both.
        let mut dropped: HashMap<String, usize> = HashMap::new();
        for uri in self.uri_regex.found(line)? {
            let blanked = self.blank_ignored(uri)?;
            let words = self.find_words(&self.word_regex, &blanked, "TypeError: unhashable")?;
            for word in words {
                if self.uri_ignore_words.contains(word) {
                    *dropped.entry(word.to_string()).or_default() += 1;
                }
            }
        }
        if !dropped.is_empty() {
            matches.retain(|m| match dropped.get_mut(m.text) {
                Some(left) if *left > 0 => {
                    *left -= 1;
                    false
                }
                _ => true,
            });
        }
        Ok(())
    }

    fn print_context(&self, lines: &[String], index: usize, out: &mut Output) -> Result<(), Fatal> {
        let Some((before, after)) = self.context else {
            return Ok(());
        };
        // PARITY: the original walks the whole window, lines that are not there too, so a window
        // of astronomical size never ends.
        let index = index as i64;
        for i in index.saturating_sub(before)..=index.saturating_add(after) {
            let Some(line) = usize::try_from(i).ok().and_then(|i| lines.get(i)) else {
                continue;
            };
            let mark = if i == index { '>' } else { ':' };
            out.line(&format!("{mark} {}", text::rstrip(line)))?;
        }
        Ok(())
    }

    /// Checks the lines of a fragment, fixing them with `-w`. Returns how many words are wrong.
    pub fn check_lines(
        &mut self,
        filename: &str,
        fragment: &mut Fragment,
        changes: &mut Changes,
        asked: &mut Asked,
        out: &mut Output,
    ) -> Result<u64, Fatal> {
        let mut bad = 0;
        let mut next_ignore: Option<HashSet<String>> = None;
        for index in 0..fragment.lines.len() {
            let original = text::rstrip(&fragment.lines[index]).to_string();
            let pending = next_ignore.take();
            let Some(ignore) = self.directives(&original, pending, &mut next_ignore) else {
                continue;
            };
            let number = fragment.first_line + index as i64;
            let everywhere = self.uri_ignore_words.contains("*");
            let line = if everywhere {
                self.uri_regex.blank(&original)?
            } else {
                original
            };
            let blanked = self.blank_ignored(&line)?;
            let mut matches = self.words(&blanked)?;
            if self.word_regex.groups() > 0 && self.ignore_regex.is_none() && matches.is_empty() {
                continue;
            }
            if !everywhere {
                self.apply_uri_ignore_words(&mut matches, &line)?;
            }
            let found = Line {
                filename,
                number,
                index,
                line: &line,
                blanked: &blanked,
                same: line == blanked,
                starts: OnceCell::new(),
            };
            let mut words = LineWords {
                ignore,
                fixed: HashSet::new(),
            };
            let mut file = OpenFragment {
                fragment: &mut *fragment,
                changes: &mut *changes,
                asked: &mut *asked,
                out: &mut *out,
            };
            for word in matches {
                bad += self.check_word(&found, &word, &mut words, &mut file)?;
            }
        }
        Ok(bad)
    }

    fn check_word(
        &mut self,
        at: &Line,
        found: &Word,
        words: &mut LineWords,
        file: &mut OpenFragment,
    ) -> Result<u64, Fatal> {
        let word = found.text;
        let LineWords {
            ignore,
            fixed: fixed_words,
        } = words;
        let OpenFragment {
            fragment,
            changes,
            asked,
            out,
        } = file;
        if self.ignore_words_cased.contains(word) {
            return Ok(0);
        }
        let lower = word.to_lowercase();
        let Some(misspelling) = self.misspellings.get(lower.as_str()) else {
            return Ok(0);
        };
        if ignore.contains(&lower) {
            return Ok(0);
        }
        // A word after a backslash that starts like an escape (`\nabbr`) is likely not a typo.
        if at.follows_backslash(found)?
            && word.starts_with(['a', 'b', 'f', 'n', 'r', 't', 'v'])
            && !self
                .misspellings
                .contains_key(&lower[lower.chars().next().map_or(0, char::len_utf8)..])
        {
            return Ok(0);
        }
        // PARITY: the position is that of the blanked line, the text that of the line.
        if self.options.ignore_sic
            && at
                .line
                .get(at.same_place(found.end)..)
                .is_some_and(starts_with_sic)
        {
            return Ok(0);
        }
        let mut context_shown = false;
        let mut fix = misspelling.fix;
        let data = misspelling.data.to_string();
        let has_reason = !misspelling.reason.is_empty();
        let reason = self.reason(misspelling);
        let mut fixed = fix_case(word, &data);
        let interactive = self.options.interactive;
        if interactive != 0 {
            let answer = match asked.get(&lower) {
                Some(answer) => answer.clone(),
                None => {
                    if self.context.is_some() {
                        context_shown = true;
                        self.print_context(&fragment.lines, at.index, out)?;
                    }
                    let question = Question {
                        line: &fragment.lines[at.index],
                        word,
                        span: at.in_original(&fragment.lines[at.index], found),
                        fix,
                        data: &data,
                        has_reason,
                        interactive,
                        colors: &self.colors,
                        filename: at.filename,
                        number: at.number + 1,
                    };
                    let (fix, data, remember) = question.ask(out)?;
                    if remember {
                        asked.insert(lower.clone(), (fix, data.clone()));
                    }
                    (fix, data)
                }
            };
            fix = answer.0;
            fixed = fix_case(word, &answer.1);
        }
        if fix {
            self.count(&lower);
        }
        if fixed_words.contains(word) {
            return Ok(0);
        }
        if self.options.write_changes && fix {
            let replacement = expand_template(&fixed, word)?;
            if let Some(new_line) = replace_word(&fragment.lines[at.index], word, &replacement)
                && new_line != fragment.lines[at.index]
            {
                changes.any = true;
                fragment.lines[at.index] = new_line;
                fixed_words.insert(word.to_string());
                changes.made.push((at.number + 1, word.to_string(), fixed));
                return Ok(0);
            }
        }
        if interactive & 2 != 0 && !fix && !has_reason {
            return Ok(0);
        }
        let Some(reason) = reason else {
            return Ok(0);
        };
        if !context_shown {
            self.print_context(&fragment.lines, at.index, out)?;
        }
        let c = &self.colors;
        let d = &c.disable;
        let number = format!("{}{}{d}", c.file, at.number + 1);
        let change = format!("{}{word}{d} ==> {}{fixed}{d}{reason}", c.wrong, c.right);
        out.line(&if at.filename != "-" {
            format!("{}{}{d}:{number}: {change}", c.file, at.filename)
        } else if self.options.stdin_single_line {
            format!("{number}: {change}")
        } else {
            format!("{number}: {}\n\t{change}", text::strip(at.line))
        })?;
        Ok(1)
    }
}

/// What holds for every word of one line.
struct LineWords {
    /// The words an inline comment ignores on this line.
    ignore: HashSet<String>,
    /// The words `-w` already replaced everywhere in this line.
    fixed: HashSet<String>,
}

/// The fragment being checked and what checking it writes to.
struct OpenFragment<'a> {
    fragment: &'a mut Fragment,
    changes: &'a mut Changes,
    asked: &'a mut Asked,
    out: &'a mut Output,
}

/// The line being checked.
struct Line<'a> {
    filename: &'a str,
    number: i64,
    index: usize,
    /// With the URIs blanked when all of them are ignored.
    line: &'a str,
    /// With `--ignore-regex` blanked too: where the words were found.
    blanked: &'a str,
    /// Whether the two are the same text.
    same: bool,
    /// Where each character of `blanked` and of `line` starts, for when they are not. Kept so that
    /// a line with many words is not read again for each.
    starts: OnceCell<(Vec<usize>, Vec<usize>)>,
}

impl Line<'_> {
    fn starts(&self) -> &(Vec<usize>, Vec<usize>) {
        let of = |text: &str| text.char_indices().map(|(at, _)| at).collect();
        self.starts
            .get_or_init(|| (of(self.blanked), of(self.line)))
    }

    /// How many characters of `blanked` come before byte `at`.
    fn characters_before(&self, at: usize) -> usize {
        self.starts()
            .0
            .binary_search(&at)
            .unwrap_or_else(|count| count)
    }

    /// The byte of `line` at the same character position as byte `at` of `blanked`. The original uses one
    /// string's positions on the other.
    fn same_place(&self, at: usize) -> usize {
        if self.same {
            return at;
        }
        let count = self.characters_before(at);
        self.starts()
            .1
            .get(count)
            .copied()
            .unwrap_or(self.line.len())
    }

    fn follows_backslash(&self, found: &Word) -> Result<bool, Fatal> {
        if found.start == 0 {
            return Ok(false);
        }
        if self.same {
            return Ok(self.line.as_bytes()[found.start - 1] == b'\\');
        }
        let before = self.characters_before(found.start) - 1;
        match self.starts().1.get(before) {
            Some(&at) => Ok(self.line.as_bytes()[at] == b'\\'),
            None => Err(Fatal("IndexError: string index out of range".into())),
        }
    }

    /// Where a match of the blanked line falls in the untrimmed one, for the question of `-i`.
    fn in_original(&self, original: &str, found: &Word) -> (usize, usize) {
        let place = |at: usize| {
            let count = self.blanked[..at].chars().count();
            original
                .char_indices()
                .nth(count)
                .map_or(original.len(), |(at, _)| at)
        };
        (place(found.start), place(found.end))
    }
}
