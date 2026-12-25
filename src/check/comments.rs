//! The comments that silence a line: `codespell:ignore` and `codespell:ignore-next-line`.

use std::collections::HashSet;

use super::Checker;
use crate::text;

const IGNORE_TAG: &str = "codespell:ignore";
const NEXT_LINE_TAG: &str = "codespell:ignore-next-line";

/// `[^\w\s]\s*TAG\b(\s+(?P<words>[\w,]*))?`, with `(?!-)` after the inline tag: whether the line
/// has such a comment, and its words. By hand, so that no line is too long for it.
fn comment<'a>(line: &'a str, tag: &str) -> Option<Option<&'a str>> {
    for (at, _) in line.match_indices(tag) {
        let mark = line[..at]
            .trim_end_matches(text::is_space)
            .chars()
            .next_back();
        if !mark.is_some_and(|c| !text::is_word(c)) {
            continue;
        }
        let after = &line[at + tag.len()..];
        if tag == IGNORE_TAG && after.starts_with('-') || after.starts_with(text::is_word) {
            continue;
        }
        let words = after.trim_start_matches(text::is_space);
        return Some((words.len() < after.len()).then(|| {
            let end = words.find(|c| !text::is_word(c) && c != ',');
            &words[..end.unwrap_or(words.len())]
        }));
    }
    None
}

/// The words of a comment such as `codespell:ignore a,b`.
fn listed(words: Option<&str>) -> HashSet<String> {
    words
        .unwrap_or_default()
        .split(',')
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

impl Checker {
    /// The comments that silence a line: `None` to skip it, else the words to leave alone.
    pub(super) fn directives(
        &self,
        line: &str,
        pending: Option<HashSet<String>>,
        next: &mut Option<HashSet<String>>,
    ) -> Option<HashSet<String>> {
        let mut here = HashSet::new();
        if let Some(words) = comment(line, NEXT_LINE_TAG) {
            here = listed(words);
            *next = Some(here.clone());
        }
        if line.is_empty() || self.exclude_lines.contains(line) {
            return None;
        }
        let mut ignore = HashSet::new();
        if let Some(words) = comment(line, IGNORE_TAG) {
            ignore = listed(words);
            if ignore.is_empty() {
                return None;
            }
        }
        ignore.extend(here);
        if let Some(words) = pending {
            if words.is_empty() {
                return None;
            }
            ignore.extend(words);
        }
        Some(ignore)
    }
}
