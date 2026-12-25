//! The whole run: options, dictionaries, patterns, the files, the totals.

use std::collections::{HashMap, HashSet};
use std::io::IsTerminal;

use crate::args::Stop;
use crate::check::{CONFIG_FILES, Checker, UriPattern};
use crate::options::Options;
use crate::output::{Colors, Output, warn};
use crate::walk::Total;
use crate::{Fatal, config, dictionary, glob, help, pyre, text, walk};

/// The version of the original this is a port of, which `--version` answers with.
const VERSION: &str = "2.4.3.dev0+gb9b0cab";

const EX_USAGE: u8 = 64;
const EX_DATAERR: u8 = 65;
const EX_CONFIG: u8 = 78;

const WORD_REGEX: &str = r"[\w\-'’]+";

/// Why the run stops before reading any file.
enum End {
    /// The usage and this message: exit status 64.
    Usage(String),
    Fatal(Fatal),
}

impl From<Fatal> for End {
    fn from(fatal: Fatal) -> Self {
        Self::Fatal(fatal)
    }
}

fn usage_error(out: &mut Output, message: &str) -> Result<u8, Fatal> {
    out.text(&help::usage())?;
    out.flush()?;
    warn(message);
    Ok(EX_USAGE)
}

/// What `argparse` does when it stops.
fn stopped(out: &mut Output, stop: Stop) -> Result<u8, Fatal> {
    match stop {
        Stop::Help => out.text(&help::help())?,
        Stop::Version => out.line(VERSION)?,
        Stop::Usage(message) => {
            warn(&format!("{}codespell: error: {message}", help::usage()));
            return Ok(2);
        }
        Stop::Fatal(fatal) => return Err(fatal),
    }
    Ok(0)
}

fn report_config_files(options: &Options, used: &[String], out: &mut Output) -> Result<(), Fatal> {
    if options.quiet_level & CONFIG_FILES != 0 {
        return Ok(());
    }
    let has = |name: &str| used.iter().any(|path| glob::base_name(path) == name);
    if has("pyproject.toml") && has(".codespellrc") {
        warn(
            "WARNING: both pyproject.toml and .codespellrc contain codespell settings; .codespellrc takes precedence",
        );
    }
    if !used.is_empty() {
        out.line("Used config files:")?;
    }
    for (number, path) in used.iter().enumerate() {
        out.line(&format!("    {}: {path}", number + 1))?;
    }
    Ok(())
}

/// The words of `-L` and the like: lower case ones match any case, the others only themselves.
#[derive(Default)]
struct IgnoreWords {
    any_case: HashSet<String>,
    cased: HashSet<String>,
}

impl IgnoreWords {
    fn add(&mut self, word: &str) {
        let word = text::strip(word);
        if word == word.to_lowercase() {
            self.any_case.insert(word.to_string());
        } else {
            self.cased.insert(word.to_string());
        }
    }

    fn from_lists(lists: &[String]) -> Self {
        let mut words = Self::default();
        lists
            .iter()
            .flat_map(|l| l.split(','))
            .for_each(|w| words.add(w));
        words
    }
}

/// The names in options given once or more, each a comma-separated list.
fn flatten(lists: &[String]) -> Vec<String> {
    lists
        .iter()
        .flat_map(|list| list.split(','))
        .filter(|item| !item.is_empty())
        .map(|item| text::strip(item).to_string())
        .collect()
}

fn require_file(path: &str, what: &str) -> Result<(), End> {
    if std::fs::metadata(text::to_os(path)).is_ok_and(|m| m.is_file()) {
        Ok(())
    } else {
        Err(End::Usage(format!("ERROR: cannot find {what}: {path}")))
    }
}

/// The user's patterns already compiled: Python keeps them, and warns about one only once.
type Compiled = HashSet<(String, u32)>;

/// Compiles the pattern of an option, printing Python's warnings about it.
fn compile(
    option: &str,
    pattern: &str,
    flags: u32,
    compiled: &mut Compiled,
) -> Result<pyre::Regex, End> {
    let mut warnings = pyre::Warnings::new();
    let regex = pyre::Regex::with_warnings(pattern, flags, &mut warnings);
    if compiled.insert((pattern.to_string(), flags)) {
        warnings
            .iter()
            .for_each(|w| warn(&format!("FutureWarning: {w}")));
    }
    regex.map_err(|error| match error {
        pyre::Error::Fatal(message) => End::Fatal(Fatal(message)),
        error => End::Usage(format!("ERROR: invalid {option} \"{pattern}\" ({error})")),
    })
}

fn given(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn context(options: &Options) -> Result<Option<(i64, i64)>, End> {
    let either = options.before_context.is_some() || options.after_context.is_some();
    if let Some(both) = options.context {
        if either {
            return Err(End::Usage(
                "ERROR: --context/-C cannot be used together with --context-before/-B or --context-after/-A".into(),
            ));
        }
        return Ok(Some((both.max(0), both.max(0))));
    }
    Ok(either.then(|| {
        (
            options.before_context.unwrap_or(0).max(0),
            options.after_context.unwrap_or(0).max(0),
        )
    }))
}

/// Builds the checker and the skip patterns, in the original's order: the first thing wrong is the one
/// reported.
fn prepare(mut options: Options) -> Result<(Checker, glob::Globs), End> {
    if options.interactive > 0 {
        options.write_changes = true;
    }
    if given(&options.regex).is_some() && options.write_changes {
        return Err(End::Usage(
            "ERROR: --write-changes cannot be used together with --regex".into(),
        ));
    }
    let word = given(&options.regex).unwrap_or(WORD_REGEX);
    let mut compiled = Compiled::new();
    let word_regex = compile("--regex", word, 0, &mut compiled)?;
    let ignore_regex = given(&options.ignore_regex)
        .map(|p| compile("--ignore-regex", p, 0, &mut compiled))
        .transpose()?;
    let multiline_regex = given(&options.ignore_multiline_regex)
        .map(|p| compile("--ignore-multiline-regex", p, pyre::DOTALL, &mut compiled))
        .transpose()?;
    let mut ignore = IgnoreWords::from_lists(&options.ignore_words_list);
    for path in flatten(&options.ignore_words) {
        require_file(&path, "ignore-words file")?;
        crate::read_text(&path)?
            .split_inclusive('\n')
            .for_each(|line| ignore.add(line));
    }
    let uri_regex = match given(&options.uri_regex) {
        Some(pattern) => {
            UriPattern::User(Box::new(compile("--uri-regex", pattern, 0, &mut compiled)?))
        }
        None => UriPattern::BuiltIn,
    };
    let uri_ignore = IgnoreWords::from_lists(&options.uri_ignore_words_list);
    let uri_ignore_words = uri_ignore
        .any_case
        .into_iter()
        .chain(uri_ignore.cased)
        .collect();

    let dictionaries = if options.dictionary.is_empty() {
        vec!["-".to_string()]
    } else {
        flatten(&options.dictionary)
    };
    // `None` is a built-in one, with its text.
    let mut chosen: Vec<Result<&'static str, String>> = Vec::new();
    for path in dictionaries {
        if path == "-" {
            let builtins = dictionary::select_builtins(&options.builtin)
                .map_err(|name| End::Usage(format!("ERROR: Unknown builtin dictionary: {name}")))?;
            chosen.extend(builtins.into_iter().map(Ok));
        } else {
            require_file(&path, "dictionary file")?;
            chosen.push(Err(path));
        }
    }
    let mut misspellings = HashMap::with_capacity(80_000);
    for source in chosen {
        match source {
            Ok(data) => dictionary::add_builtin(&mut misspellings, data, &ignore.any_case)?,
            Err(path) => dictionary::add_file(&mut misspellings, &path, &ignore.any_case)?,
        }
    }
    let context = context(&options)?;
    let mut exclude_lines = HashSet::new();
    for path in flatten(&options.exclude_file) {
        require_file(&path, "exclude-file")?;
        let content = crate::read_text(&path)?;
        exclude_lines.extend(
            content
                .split_inclusive('\n')
                .map(|l| text::rstrip(l).to_string()),
        );
    }
    if options.hard_encoding_detection {
        return Err(End::Fatal(Fatal(
            "ERROR: -e/--hard-encoding-detection is not supported by this port (it needs the Python library chardet)".into(),
        )));
    }
    let globs = glob::Globs::new(&flatten(&options.skip)).map_err(|_| {
        End::Usage(
            "ERROR: --skip/-S has been fed an invalid glob, try escaping special characters".into(),
        )
    })?;
    let checker = Checker {
        colors: Colors::new(options.colors),
        misspellings,
        ignore_words_cased: ignore.cased,
        uri_ignore_words,
        exclude_lines,
        word_regex,
        ignore_regex,
        multiline_regex,
        uri_regex,
        context,
        summary: HashMap::new(),
        options,
    };
    Ok((checker, globs))
}

/// The table of `--summary`.
fn print_summary(summary: &HashMap<String, u64>, out: &mut Output) -> Result<(), Fatal> {
    let mut words: Vec<_> = summary.iter().collect();
    words.sort_by(|a, b| text::order(a.0, b.0));
    let rows: Vec<String> = words
        .into_iter()
        .map(|(word, count)| {
            // PARITY: the count is right-aligned to 15 less the word, and to the difference again
            // for longer words.
            let width = 15usize.abs_diff(word.chars().count());
            format!("{word}{count:>width$}")
        })
        .collect();
    out.line("\n-------8<-------\nSUMMARY:")?;
    out.line(&rows.join("\n"))
}

pub fn run(arguments: &[String], out: &mut Output) -> Result<u8, Fatal> {
    let (options, used) = match config::load(arguments, std::io::stdout().is_terminal()) {
        Ok(loaded) => loaded,
        Err(config::Error::Stop(stop)) => return stopped(out, stop),
        Err(config::Error::Missing(message)) => return usage_error(out, &message),
        Err(config::Error::Config(message)) => {
            warn(&format!("ERROR: ill-formed config file: {message}"));
            return Ok(EX_CONFIG);
        }
    };
    report_config_files(&options, &used, out)?;
    let (mut checker, globs) = match prepare(options) {
        Ok(prepared) => prepared,
        Err(End::Usage(message)) => return usage_error(out, &message),
        Err(End::Fatal(fatal)) => return Err(fatal),
    };
    let mut total = Total::default();
    walk::run(&mut checker, &globs, &mut total, out)?;
    if checker.options.summary {
        print_summary(&checker.summary, out)?;
    }
    if checker.options.count {
        out.flush()?;
        warn(&total.bad.to_string());
    }
    let failed = total.bad > 0 || (total.changed && checker.options.exit_non_zero_on_fix);
    Ok(if failed { EX_DATAERR } else { 0 })
}
