//! One file: whether it is text, its encoding, its lines, and writing them back.

use std::io::{Read, Write};

use crate::check::{Changes, Checker, Fragment};
use crate::output::{Output, warn};
use crate::{Fatal, text};

#[derive(Clone, Copy)]
pub enum Encoding {
    Utf8,
    Latin1,
}

/// Splits the text where `--ignore-multiline-regex` matches, so that those parts are not checked.
pub fn fragments(
    checker: &Checker,
    content: &str,
    lines: impl Fn(&str) -> Vec<&str>,
) -> Result<Vec<Fragment>, Fatal> {
    let owned = |parts: Vec<&str>| parts.into_iter().map(str::to_string).collect::<Vec<_>>();
    let Some(regex) = &checker.multiline_regex else {
        return Ok(vec![Fragment {
            ignored: false,
            first_line: 0,
            lines: owned(lines(content)),
        }]);
    };
    let mut out = Vec::new();
    let mut at = 0;
    let mut number = 0i64;
    let mut push = |ignored: bool, number: i64, part: &str| {
        let lines = owned(text::split_lines(part));
        let count = lines.len() as i64;
        out.push(Fragment {
            ignored,
            first_line: number,
            lines,
        });
        count
    };
    for m in regex.find_all(content)? {
        number += push(false, number, &content[at..m.start]);
        // PARITY: the match's last line also counts as the next fragment's first.
        number += push(true, number, &content[m.start..m.end]) - 1;
        at = m.end;
    }
    push(false, number, &content[at..]);
    Ok(out)
}

/// The text of a file: UTF-8, or else ISO-8859-1.
fn decode(checker: &Checker, path: &str, bytes: Vec<u8>) -> (String, Encoding) {
    match String::from_utf8(bytes) {
        Ok(content) => (text::decode(content.as_bytes()), Encoding::Utf8),
        Err(error) => {
            if checker.warns_encoding() {
                warn(&format!(
                    "WARNING: Cannot decode file using encoding \"utf-8\": {path}"
                ));
                warn("WARNING: Trying next encoding \"iso-8859-1\"");
            }
            let content = error.into_bytes().into_iter().map(char::from).collect();
            (content, Encoding::Latin1)
        }
    }
}

/// Reads a file to check, or `None` when there is nothing in it to check.
fn read(checker: &Checker, path: &str) -> Option<Vec<u8>> {
    let denied = |error: std::io::Error| {
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            warn(&format!("WARNING: Permission denied: {path}"));
        }
    };
    let mut file = std::fs::File::open(text::to_os(path))
        .map_err(denied)
        .ok()?;
    let mut start = Vec::with_capacity(1024);
    (&mut file)
        .take(1024)
        .read_to_end(&mut start)
        .map_err(denied)
        .ok()?;
    if start.contains(&0) {
        if checker.warns_binary() {
            warn(&format!("WARNING: Binary file: {path}"));
        }
        return None;
    }
    file.read_to_end(&mut start).map_err(denied).ok()?;
    Some(start)
}

/// Checks the fragments of one file. Returns how many words are wrong and what was changed.
fn check(
    checker: &mut Checker,
    name: &str,
    fragments: &mut [Fragment],
    out: &mut Output,
) -> Result<(u64, Changes), Fatal> {
    let mut bad = 0;
    let mut changes = Changes::default();
    let mut asked = std::collections::HashMap::new();
    for fragment in fragments.iter_mut().filter(|f| !f.ignored) {
        bad += checker.check_lines(name, fragment, &mut changes, &mut asked, out)?;
    }
    Ok((bad, changes))
}

/// `-`: what is on standard input; with `-w` it comes out again, fixed.
fn check_stdin(checker: &mut Checker, out: &mut Output) -> Result<(u64, bool), Fatal> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .read_to_end(&mut bytes)
        .map_err(|e| Fatal(crate::os_error_line(&e, "-")))?;
    let content = text::decode(&bytes);
    let mut parts = fragments(checker, &content, |c| c.split_inclusive('\n').collect())?;
    let (bad, changes) = check(checker, "-", &mut parts, out)?;
    if changes.any {
        out.line("---")?;
        for line in parts.iter().flat_map(|f| &f.lines) {
            out.text(line)?;
        }
    }
    Ok((bad, changes.any))
}

/// Checks one path given or found. Returns how many words are wrong and whether it was changed.
pub fn check_path(
    checker: &mut Checker,
    path: &str,
    out: &mut Output,
) -> Result<(u64, bool), Fatal> {
    if path == "-" {
        return check_stdin(checker, out);
    }
    let mut bad = 0;
    if checker.options.check_filenames {
        bad += checker.check_name(path, out)?;
    }
    if !std::fs::metadata(text::to_os(path)).is_ok_and(|m| m.is_file()) {
        return Ok((bad, false));
    }
    let Some(bytes) = read(checker, path) else {
        return Ok((bad, false));
    };
    let (content, encoding) = decode(checker, path, bytes);
    let mut parts = fragments(checker, &content, text::file_lines)?;
    let (wrong, changes) = check(checker, path, &mut parts, out)?;
    bad += wrong;
    if changes.any {
        if checker.lists_fixes() {
            report_fixes(checker, path, &changes, out)?;
        }
        write_atomically(path, encoding, &parts)?;
    }
    Ok((bad, changes.any))
}

fn report_fixes(
    checker: &Checker,
    path: &str,
    changes: &Changes,
    out: &mut Output,
) -> Result<(), Fatal> {
    out.flush()?;
    let c = &checker.colors;
    let d = c.disable;
    warn(&format!("{}FIXED:{d} {}{path}{d}", c.right, c.file));
    for (number, wrong, right) in &changes.made {
        warn(&format!(
            "  {}{path}{d}:{}{number}{d}: {}{wrong}{d} ==> {}{right}{d}",
            c.file, c.file, c.wrong, c.right
        ));
    }
    Ok(())
}

fn encode_line(line: &str, encoding: Encoding) -> Result<Vec<u8>, Fatal> {
    match encoding {
        Encoding::Utf8 => Ok(text::encode(line)),
        Encoding::Latin1 => line
            .chars()
            .enumerate()
            .map(|(position, c)| {
                u8::try_from(c).map_err(|_| {
                    let code = text::python_code(c);
                    let shown = if code <= 0xFFFF { format!("\\u{code:04x}") } else { format!("\\U{code:08x}") };
                    Fatal(format!(
                        "UnicodeEncodeError: 'latin-1' codec can't encode character '{shown}' in position {position}: ordinal not in range(256)"
                    ))
                })
            })
            .collect(),
    }
}

/// A new file in `directory` that no one else has, readable by its owner only.
fn temporary(directory: &std::path::Path) -> Result<(std::path::PathBuf, std::fs::File), Fatal> {
    use std::hash::{BuildHasher, Hasher, RandomState};
    const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";
    for _ in 0..100 {
        // The standard library's per-process random keys are enough to name a file.
        let mut number = RandomState::new().build_hasher().finish();
        let mut name = String::from(".codespell-");
        for _ in 0..8 {
            name.push(char::from(
                LETTERS[(number % LETTERS.len() as u64) as usize],
            ));
            number /= LETTERS.len() as u64;
        }
        name.push_str(".tmp");
        let path = directory.join(name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(Fatal(crate::os_error_line(
                    &error,
                    &text::from_os(path.as_os_str()),
                )));
            }
        }
    }
    Err(Fatal(
        "FileExistsError: no usable temporary file name".into(),
    ))
}

/// Replaces the file (the target of a link) with a new one beside it, so that a failed write cannot
/// leave it half written.
fn write_atomically(path: &str, encoding: Encoding, parts: &[Fragment]) -> Result<(), Fatal> {
    let failed = |error: std::io::Error| Fatal(crate::os_error_line(&error, path));
    let target = std::fs::canonicalize(text::to_os(path)).map_err(failed)?;
    let directory = target.parent().unwrap_or(std::path::Path::new("/"));
    let permissions = std::fs::metadata(&target).map(|m| m.permissions()).ok();
    let (temporary_path, file) = temporary(directory)?;
    let write = || -> Result<(), Fatal> {
        let mut writer = std::io::BufWriter::new(file);
        for line in parts.iter().flat_map(|f| &f.lines) {
            writer
                .write_all(&encode_line(line, encoding)?)
                .map_err(failed)?;
        }
        writer.flush().map_err(failed)?;
        if let Some(permissions) = permissions {
            std::fs::set_permissions(&temporary_path, permissions).map_err(failed)?;
        }
        std::fs::rename(&temporary_path, &target).map_err(failed)
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary_path);
    })
}
