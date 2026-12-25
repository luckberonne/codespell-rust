//! Folders, in the order `os.walk` visits them: the files of a folder sorted by name, then its
//! subfolders in the order the file system lists them.

use crate::check::Checker;
use crate::file::check_path;
use crate::glob::{Globs, is_hidden, name_text};
use crate::output::Output;
use crate::{Fatal, text};

/// What was found over all the files.
#[derive(Default)]
pub struct Total {
    pub bad: u64,
    pub changed: bool,
}

impl Total {
    fn add(&mut self, (bad, changed): (u64, bool)) {
        self.bad += bad;
        self.changed |= changed;
    }
}

/// `os.path.join`
fn join(folder: &str, name: &str) -> String {
    if folder.ends_with('/') {
        format!("{folder}{name}")
    } else {
        format!("{folder}/{name}")
    }
}

/// The subfolders (links to folders too) and the files of a folder, as `os.scandir` lists them.
fn list(folder: &str) -> Option<(Vec<String>, Vec<String>)> {
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(text::to_os(folder)).ok()? {
        let entry = entry.ok()?;
        let is_folder = match entry.file_type() {
            Ok(kind) if kind.is_symlink() => entry.path().is_dir(),
            Ok(kind) => kind.is_dir(),
            Err(_) => false,
        };
        let name = name_text(&entry.file_name());
        if is_folder { &mut folders } else { &mut files }.push(name);
    }
    Some((folders, files))
}

fn walk(
    checker: &mut Checker,
    globs: &Globs,
    top: &str,
    total: &mut Total,
    out: &mut Output,
) -> Result<(), Fatal> {
    let hidden = |path: &str, checker: &Checker| is_hidden(path, checker.options.check_hidden);
    // Folders still to visit, the next one last.
    let mut pending = vec![top.to_string()];
    while let Some(folder) = pending.pop() {
        let Some((folders, mut files)) = list(&folder) else {
            continue;
        };
        if globs.matches(&folder)? {
            continue;
        }
        let mut below = folders;
        // PARITY: a hidden folder's files are skipped, its subfolders are still visited.
        if !hidden(&folder, checker) {
            files.sort_by(|a, b| text::order(a, b));
            for name in &files {
                if hidden(name, checker) || (!globs.is_empty() && globs.matches(name)?) {
                    continue;
                }
                let path = join(&folder, name);
                if !globs.is_empty() && globs.matches(&path)? {
                    continue;
                }
                total.add(check_path(checker, &path, out)?);
            }
            let mut kept = Vec::new();
            for name in below {
                if !globs.matches(&name)? && !hidden(&name, checker) {
                    kept.push(name);
                }
            }
            below = kept;
        }
        for name in below.iter().rev() {
            let path = join(&folder, name);
            if !std::fs::symlink_metadata(text::to_os(&path)).is_ok_and(|m| m.is_symlink()) {
                pending.push(path);
            }
        }
    }
    Ok(())
}

/// Checks every path of the command line, sorted.
pub fn run(
    checker: &mut Checker,
    globs: &Globs,
    total: &mut Total,
    out: &mut Output,
) -> Result<(), Fatal> {
    let mut paths = checker.options.files.clone();
    paths.sort_by(|a, b| text::order(a, b));
    for path in paths {
        if is_hidden(&path, checker.options.check_hidden) {
            continue;
        }
        if std::fs::metadata(text::to_os(&path)).is_ok_and(|m| m.is_dir()) {
            walk(checker, globs, &path, total, out)?;
        } else if !globs.matches(&path)? {
            total.add(check_path(checker, &path, out)?);
        }
    }
    Ok(())
}
