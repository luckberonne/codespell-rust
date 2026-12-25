//! The INI format as Python's `configparser` reads it, with its error messages.

use std::collections::HashSet;

use crate::{Fatal, text};

pub enum IniError {
    /// A `configparser.Error`: the program reports it and exits 78.
    Format(String),
    Fatal(Fatal),
}

type Section = Vec<(String, Vec<String>)>;

/// Sections and their options, in the order they appear. A value is its lines.
#[derive(Default)]
pub struct Ini {
    defaults: Section,
    sections: Vec<(String, Section)>,
}

/// The option being read, which a more indented line continues.
struct Reading {
    section: Option<Option<usize>>,
    option: Option<String>,
    indent: usize,
}

fn find(section: &mut Section, name: &str) -> Option<usize> {
    section.iter().position(|(n, _)| n == name)
}

fn set(section: &mut Section, name: &str, value: Vec<String>) {
    match find(section, name) {
        Some(at) => section[at].1 = value,
        None => section.push((name.to_string(), value)),
    }
}

/// `\[(?P<header>.+)\]`
fn header(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('[')?;
    let end = rest.rfind(']')?;
    (end > 0).then(|| &rest[..end])
}

impl Ini {
    fn section_mut(&mut self, section: Option<usize>) -> &mut Section {
        match section {
            Some(at) => &mut self.sections[at].1,
            None => &mut self.defaults,
        }
    }

    pub fn has_section(&self, name: &str) -> bool {
        self.sections.iter().any(|(n, _)| n == name)
    }

    fn section_index(&mut self, name: &str) -> usize {
        match self.sections.iter().position(|(n, _)| n == name) {
            Some(at) => at,
            None => {
                self.sections.push((name.to_string(), Vec::new()));
                self.sections.len() - 1
            }
        }
    }

    /// The options of a section, then those only `[DEFAULT]` has.
    pub fn items(&self, name: &str) -> Vec<(String, String)> {
        let empty = Vec::new();
        let section = self
            .sections
            .iter()
            .find(|(n, _)| n == name)
            .map_or(&empty, |(_, s)| s);
        let only_default = self
            .defaults
            .iter()
            .filter(|(k, _)| !section.iter().any(|(n, _)| n == k));
        section
            .iter()
            .chain(only_default)
            .map(|(key, lines)| {
                // Blank lines at the end of a value are not part of it. A TOML string is one "line",
                // kept as it is.
                let end = lines
                    .iter()
                    .rposition(|l| !l.is_empty())
                    .map_or(0, |at| at + 1);
                (key.clone(), lines[..end].join("\n"))
            })
            .collect()
    }

    pub fn read_dict(
        &mut self,
        name: &str,
        entries: Vec<(String, String)>,
    ) -> Result<(), IniError> {
        let at = self.section_index(name);
        let mut added = HashSet::new();
        for (key, value) in entries {
            let key = key.to_lowercase();
            if !added.insert(key.clone()) {
                return Err(IniError::Format(format!(
                    "While reading from '<dict>': option {} in section {} already exists",
                    text::repr(&key),
                    text::repr(name)
                )));
            }
            set(&mut self.sections[at].1, &key, vec![value]);
        }
        Ok(())
    }

    /// Reads a file into what is already there. One that cannot be opened is left alone.
    pub fn read(&mut self, path: &str) -> Result<(), IniError> {
        let Ok(bytes) = std::fs::read(text::to_os(path)) else {
            return Ok(());
        };
        let content = String::from_utf8(bytes).map_err(|e| {
            IniError::Fatal(Fatal(crate::unicode_error(e.as_bytes(), e.utf8_error())))
        })?;
        let content = content.replace("\r\n", "\n").replace('\r', "\n");
        self.parse(path, &content)
    }

    fn parse(&mut self, path: &str, content: &str) -> Result<(), IniError> {
        let file = text::repr(path);
        let mut state = Reading {
            section: None,
            option: None,
            indent: 0,
        };
        let mut seen_sections = HashSet::new();
        let mut seen_options = HashSet::new();
        let mut errors = String::new();
        for (number, line) in content.split_inclusive('\n').enumerate() {
            let number = number + 1;
            let mut clean = text::strip(line);
            let comment = clean.starts_with('#') || clean.starts_with(';');
            if comment {
                clean = "";
            }
            if clean.is_empty() {
                // A blank line may be part of a value.
                if !comment && let (Some(section), Some(option)) = (state.section, &state.option) {
                    let section = self.section_mut(section);
                    if let Some(at) = find(section, option) {
                        section[at].1.push(String::new());
                    }
                }
                continue;
            }
            let indent = line.chars().position(|c| !text::is_space(c)).unwrap_or(0);
            if let (Some(section), Some(option)) = (state.section, &state.option)
                && indent > state.indent
            {
                let section = self.section_mut(section);
                if let Some(at) = find(section, option) {
                    section[at].1.push(clean.to_string());
                }
                continue;
            }
            state.indent = indent;
            if let Some(name) = header(clean) {
                if name == "DEFAULT" {
                    state.section = Some(None);
                } else {
                    let known = self.has_section(name);
                    if known && seen_sections.contains(name) {
                        return Err(IniError::Format(format!(
                            "While reading from {file} [line {number:2}]: section {} already exists",
                            text::repr(name)
                        )));
                    }
                    seen_sections.insert(name.to_string());
                    state.section = Some(Some(self.section_index(name)));
                }
                state.option = None;
                continue;
            }
            let Some(section) = state.section else {
                return Err(IniError::Format(format!(
                    "File contains no section headers.\nfile: {file}, line: {number}\n{}",
                    text::repr(line)
                )));
            };
            let bad = format!("\n\t[line {number:2}]: {}", text::repr(line));
            let Some(delimiter) = clean.find(['=', ':']) else {
                errors.push_str(&bad);
                continue;
            };
            let name = text::rstrip(&clean[..delimiter]).to_lowercase();
            if name.is_empty() {
                errors.push_str(&bad);
            }
            let section_name = section
                .map_or("DEFAULT", |at| self.sections[at].0.as_str())
                .to_string();
            if !seen_options.insert((section_name.clone(), name.clone())) {
                return Err(IniError::Format(format!(
                    "While reading from {file} [line {number:2}]: option {} in section {} already exists",
                    text::repr(&name),
                    text::repr(&section_name)
                )));
            }
            let value = text::strip(&clean[delimiter + 1..]).to_string();
            set(self.section_mut(section), &name, vec![value]);
            state.option = Some(name).filter(|n| !n.is_empty());
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(IniError::Format(format!(
                "Source contains parsing errors: {file}{errors}"
            )))
        }
    }
}
