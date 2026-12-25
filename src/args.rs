//! The command line, read as `argparse` reads it: abbreviations, clusters, one block of positionals,
//! the same errors.

use crate::options::{Kind, Opt, Options, SPECS};
use crate::{Fatal, text};

/// What a parse stops with.
#[derive(Debug)]
pub enum Stop {
    Help,
    Version,
    /// `parser.error(...)`
    Usage(String),
    Fatal(Fatal),
}

/// An option found in the arguments: which one (none when unknown), how it was written, and the value
/// attached to it (`--skip=x`, `-Lx`).
struct Found {
    spec: Option<usize>,
    written: String,
    separator: Option<&'static str>,
    value: Option<String>,
}

fn name_of(spec: usize) -> String {
    let s = &SPECS[spec];
    s.short
        .iter()
        .chain(std::iter::once(&s.long))
        .copied()
        .collect::<Vec<_>>()
        .join("/")
}

fn argument_error(spec: usize, message: &str) -> Stop {
    Stop::Usage(format!("argument {}: {message}", name_of(spec)))
}

/// Every option string with its option.
fn option_strings() -> impl Iterator<Item = (&'static str, usize)> {
    SPECS.iter().enumerate().flat_map(|(index, s)| {
        s.short
            .into_iter()
            .chain([s.long])
            .map(move |name| (name, index))
    })
}

fn exact(name: &str) -> Option<usize> {
    option_strings()
        .find(|(n, _)| *n == name)
        .map(|(_, spec)| spec)
}

fn found(
    spec: Option<usize>,
    written: &str,
    separator: Option<&'static str>,
    value: Option<&str>,
) -> Found {
    Found {
        spec,
        written: written.to_string(),
        separator,
        value: value.map(str::to_string),
    }
}

/// `_parse_optional`: none when the argument is a positional one.
fn parse_optional(argument: &str) -> Option<Vec<Found>> {
    if !argument.starts_with('-') {
        return None;
    }
    if let Some(spec) = exact(argument) {
        return Some(vec![found(Some(spec), argument, None, None)]);
    }
    if argument.chars().count() == 1 {
        return None;
    }
    let (prefix, value) = match argument.split_once('=') {
        Some((prefix, value)) => (prefix, Some(value)),
        None => (argument, None),
    };
    let separator = value.map(|_| "=");
    if value.is_some()
        && let Some(spec) = exact(prefix)
    {
        return Some(vec![found(Some(spec), prefix, separator, value)]);
    }
    let mut matches = Vec::new();
    if argument.starts_with("--") {
        for (name, spec) in option_strings() {
            if name.starts_with(prefix) {
                matches.push(found(Some(spec), name, separator, value));
            }
        }
    } else {
        let mut chars = argument.char_indices().skip(2);
        let split = chars.next().map_or(argument.len(), |(at, _)| at);
        let (short, attached) = argument.split_at(split);
        for (name, spec) in option_strings() {
            if name == short {
                matches.push(found(Some(spec), name, Some(""), Some(attached)));
            } else if name.starts_with(prefix) {
                matches.push(found(Some(spec), name, separator, value));
            }
        }
    }
    if !matches.is_empty() {
        return Some(matches);
    }
    if is_negative_number(argument) || argument.contains(' ') {
        return None;
    }
    Some(vec![found(None, argument, None, None)])
}

/// `^-\d+$|^-\d*\.\d+$`, where `$` also matches before a final newline.
fn is_negative_number(argument: &str) -> bool {
    let argument = argument.strip_suffix('\n').unwrap_or(argument);
    let Some(rest) = argument.strip_prefix('-') else {
        return false;
    };
    let digits = |part: &str| part.chars().all(|c| text::decimal_digit(c).is_some());
    let (whole, fraction) = match rest.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (rest, None),
    };
    match fraction {
        None => !whole.is_empty() && digits(whole),
        Some(fraction) => !fraction.is_empty() && digits(whole) && digits(fraction),
    }
}

/// Reads `@file` arguments in: one `shlex.split` per line.
fn read_argument_files(arguments: &[String], depth: usize) -> Result<Vec<String>, Stop> {
    let mut out = Vec::new();
    for argument in arguments {
        let Some(path) = argument.strip_prefix('@') else {
            out.push(argument.clone());
            continue;
        };
        if depth > 100 {
            return Err(Stop::Fatal(Fatal(
                "RecursionError: maximum recursion depth exceeded".into(),
            )));
        }
        let bytes = std::fs::read(text::to_os(path))
            .map_err(|error| Stop::Usage(crate::os_error(&error, path)))?;
        let content = text::decode(&bytes)
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        let mut inside = Vec::new();
        for line in text::split_lines(&content) {
            let line = line.trim_end_matches([
                '\n', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
            ]);
            inside.extend(
                shell_split(line)
                    .map_err(|message| Stop::Fatal(Fatal(format!("ValueError: {message}"))))?,
            );
        }
        out.extend(read_argument_files(&inside, depth + 1)?);
    }
    Ok(out)
}

/// `shlex.split`: POSIX quoting, no comments.
fn shell_split(line: &str) -> Result<Vec<String>, &'static str> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' => words.extend(word.take()),
            '\\' => word
                .get_or_insert_default()
                .push(chars.next().ok_or("No escaped character")?),
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next().ok_or("No closing quotation")? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next().ok_or("No closing quotation")? {
                        '"' => break,
                        '\\' => {
                            let next = chars.next().ok_or("No escaped character")?;
                            if next != '"' && next != '\\' {
                                word.push('\\');
                            }
                            word.push(next);
                        }
                        c => word.push(c),
                    }
                }
            }
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    Ok(words)
}

/// The value of a `-i` or `-q` option: a number, or names to add up.
fn bit_mask(value: &str, names: &[(&str, u32)]) -> Result<u32, Option<String>> {
    let all: u32 = names.iter().map(|(_, bit)| bit).sum();
    // `str.isdigit` also takes superscripts, which `int` then refuses.
    let superscript = |c: char| matches!(c, '²' | '³' | '¹' | '⁰' | '⁴'..='⁹' | '₀'..='₉');
    if !value.is_empty()
        && value
            .chars()
            .all(|c| text::decimal_digit(c).is_some() || superscript(c))
    {
        let number = text::python_int(value).ok_or(None)?;
        return match u32::try_from(number) {
            Ok(level) if level <= all => Ok(level),
            _ => Err(Some(format!(
                "invalid choice: {value} (choose from 0-{all})"
            ))),
        };
    }
    let mut level = 0;
    for name in value.split(',') {
        match names.iter().find(|(n, _)| *n == text::strip(name)) {
            Some((_, bit)) => level |= bit,
            None => {
                let choices: Vec<&str> = names.iter().map(|(n, _)| *n).collect();
                return Err(Some(format!(
                    "invalid choice: {} (choose from {})",
                    text::repr(name),
                    choices.join(", ")
                )));
            }
        }
    }
    Ok(level)
}

const INTERACTIVE: &[(&str, u32)] = &[("ask", 1), ("choose", 2)];
const QUIET: &[(&str, u32)] = &[
    ("encoding", 1),
    ("binary-file", 2),
    ("disabled-fixes", 4),
    ("non-automatic-fixes", 8),
    ("fixes", 16),
    ("config-files", 32),
];

/// Does what one option says with its value (none for a flag).
fn apply(options: &mut Options, spec: usize, value: Option<&str>) -> Result<(), Stop> {
    let entry = &SPECS[spec];
    let value = value.unwrap_or_default();
    let owned = || value.to_string();
    let integer = || {
        text::python_int(value).ok_or_else(|| {
            argument_error(spec, &format!("invalid int value: {}", text::repr(value)))
        })
    };
    let mask = |names| {
        bit_mask(value, names).map_err(|message| {
            let message =
                message.unwrap_or_else(|| format!("invalid parse value: {}", text::repr(value)));
            argument_error(spec, &message)
        })
    };
    match entry.option {
        Opt::Help => return Err(Stop::Help),
        Opt::Version => return Err(Stop::Version),
        Opt::DisableColors => options.colors = false,
        Opt::EnableColors => options.colors = true,
        Opt::WriteChanges => options.write_changes = true,
        Opt::ExitNonZeroOnFix => options.exit_non_zero_on_fix = true,
        Opt::Dictionary => options.dictionary.push(owned()),
        Opt::Builtin => options.builtin = owned(),
        Opt::IgnoreRegex => options.ignore_regex = Some(owned()),
        Opt::IgnoreMultilineRegex => options.ignore_multiline_regex = Some(owned()),
        Opt::IgnoreWords => options.ignore_words.push(owned()),
        Opt::IgnoreWordsList => options.ignore_words_list.push(owned()),
        Opt::UriIgnoreWordsList => options.uri_ignore_words_list.push(owned()),
        Opt::Regex => options.regex = Some(owned()),
        Opt::UriRegex => options.uri_regex = Some(owned()),
        Opt::Summary => options.summary = true,
        Opt::Count => options.count = true,
        Opt::Skip => options.skip.push(owned()),
        Opt::ExcludeFile => options.exclude_file.push(owned()),
        Opt::Interactive => options.interactive = mask(INTERACTIVE)?,
        Opt::QuietLevel => options.quiet_level = mask(QUIET)?,
        Opt::HardEncodingDetection => options.hard_encoding_detection = true,
        Opt::CheckFilenames => options.check_filenames = true,
        Opt::CheckHidden => options.check_hidden = true,
        Opt::AfterContext => options.after_context = Some(integer()?),
        Opt::BeforeContext => options.before_context = Some(integer()?),
        Opt::Context => options.context = Some(integer()?),
        Opt::IgnoreSic => options.ignore_sic = true,
        Opt::StdinSingleLine => options.stdin_single_line = true,
        Opt::Config => options.config = Some(owned()),
        Opt::Toml => options.toml = Some(owned()),
    }
    Ok(())
}

/// The arguments being read. `pattern` has a letter for each: `O`ption, `A`rgument, or `-` for `--`.
struct Parse<'a> {
    arguments: Vec<String>,
    pattern: Vec<u8>,
    found: Vec<Option<Vec<Found>>>,
    options: &'a mut Options,
    /// The one positional, `files`, is taken once.
    files_taken: bool,
    extras: Vec<String>,
}

impl Parse<'_> {
    /// `consume_positionals`: the block of arguments at `start` goes to `files`; where it ends.
    fn positionals(&mut self, start: usize) -> usize {
        if self.files_taken {
            return start;
        }
        let count = self.pattern[start..]
            .iter()
            .take_while(|&&c| c != b'O')
            .count();
        let end = start + count;
        // With nothing here and an option next, the files may still come later.
        if count == 0 && self.pattern.get(end) == Some(&b'O') {
            return start;
        }
        let mut files = self.arguments[start..end].to_vec();
        if self.pattern[start..end].contains(&b'-')
            && let Some(at) = files.iter().position(|a| a == "--")
        {
            files.remove(at);
        }
        self.options.files = files;
        self.files_taken = true;
        end
    }

    fn value_count(&self, spec: usize, from: usize) -> Result<usize, Stop> {
        if SPECS[spec].kind == Kind::Flag {
            return Ok(0);
        }
        if self.pattern.get(from) == Some(&b'A') {
            Ok(1)
        } else {
            Err(argument_error(spec, "expected one argument"))
        }
    }

    /// `consume_optional`: the option at `start`, and the others clustered with it.
    fn optional(&mut self, start: usize) -> Result<usize, Stop> {
        let mut candidates = self.found[start].take().unwrap_or_default();
        if candidates.len() > 1 {
            let names: Vec<&str> = candidates.iter().map(|f| f.written.as_str()).collect();
            return Err(Stop::Usage(format!(
                "ambiguous option: {} could match {}",
                self.arguments[start],
                names.join(", ")
            )));
        }
        let Some(Found {
            spec,
            mut written,
            mut separator,
            mut value,
        }) = candidates.pop()
        else {
            return Ok(start + 1);
        };
        let mut spec = spec;
        let mut taken: Vec<(usize, Option<String>)> = Vec::new();
        let stop = loop {
            let Some(current) = spec else {
                self.extras.push(self.arguments[start].clone());
                return Ok(start + 1);
            };
            let flag = SPECS[current].kind == Kind::Flag;
            let Some(attached) = value.take() else {
                let count = self.value_count(current, start + 1)?;
                taken.push((
                    current,
                    (count == 1).then(|| self.arguments[start + 1].clone()),
                ));
                break start + 1 + count;
            };
            if !flag {
                taken.push((current, Some(attached)));
                break start + 1;
            }
            let ignored = |text_value: &str| {
                argument_error(
                    current,
                    &format!("ignored explicit argument {}", text::repr(text_value)),
                )
            };
            // `-sc`: a flag followed by more single letter options.
            if written.starts_with("--") || attached.is_empty() {
                return Err(ignored(&attached));
            }
            if separator.is_some_and(|s| !s.is_empty()) || attached.starts_with('-') {
                return Err(ignored(&attached));
            }
            taken.push((current, None));
            let mut rest = attached.chars();
            let letter = rest.next().unwrap_or_default();
            written = format!("-{letter}");
            spec = exact(&written);
            if spec.is_none() {
                self.extras.push(format!("-{attached}"));
                break start + 1;
            }
            let rest = rest.as_str();
            (separator, value) = if rest.is_empty() {
                (None, None)
            } else if let Some(after) = rest.strip_prefix('=') {
                (Some("="), Some(after.to_string()))
            } else {
                (Some(""), Some(rest.to_string()))
            };
        };
        for (spec, value) in taken {
            apply(self.options, spec, value.as_deref())?;
        }
        Ok(stop)
    }

    fn run(mut self) -> Result<(), Stop> {
        let last_option = self.found.iter().rposition(Option::is_some);
        let mut start = 0;
        while let Some(last) = last_option
            && start <= last
        {
            let mut next = start;
            while next <= last && self.found[next].is_none() {
                next += 1;
            }
            if start != next {
                let end = self.positionals(start);
                if end > start {
                    start = end;
                    continue;
                }
            }
            if self.found.get(start).is_none_or(Option::is_none) {
                self.extras.extend_from_slice(&self.arguments[start..next]);
                start = next;
            }
            start = self.optional(start)?;
        }
        let end = self.positionals(start);
        self.extras.extend_from_slice(&self.arguments[end..]);
        if !self.extras.is_empty() {
            return Err(Stop::Usage(format!(
                "unrecognized arguments: {}",
                self.extras.join(" ")
            )));
        }
        Ok(())
    }
}

/// `parser.parse_args(arguments, namespace=options)`.
pub fn parse(arguments: &[String], options: &mut Options) -> Result<(), Stop> {
    let arguments = read_argument_files(arguments, 0)?;
    let mut pattern = Vec::with_capacity(arguments.len());
    let mut found = Vec::with_capacity(arguments.len());
    let mut rest = false;
    for argument in &arguments {
        let option = if rest || argument == "--" {
            None
        } else {
            parse_optional(argument)
        };
        pattern.push(match &option {
            _ if rest => b'A',
            _ if argument == "--" => b'-',
            Some(_) => b'O',
            None => b'A',
        });
        rest |= argument == "--";
        found.push(option);
    }
    Parse {
        arguments,
        pattern,
        found,
        options,
        files_taken: false,
        extras: Vec::new(),
    }
    .run()
}
