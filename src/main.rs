//! codespell: finds common misspellings in source code. A port of the Python program of the same name.

mod args;
mod check;
mod config;
mod dictionary;
mod file;
mod glob;
mod help;
mod ini;
mod interactive;
mod options;
mod output;
mod pyre;
mod run;
mod text;
mod walk;

use std::process::ExitCode;

/// An error that ends the run, as the line the original's traceback ends with.
#[derive(Debug)]
pub struct Fatal(pub String);

fn errno_name(error: &std::io::Error) -> (&'static str, &'static str) {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::NotFound => ("FileNotFoundError", "No such file or directory"),
        ErrorKind::PermissionDenied => ("PermissionError", "Permission denied"),
        ErrorKind::IsADirectory => ("IsADirectoryError", "Is a directory"),
        ErrorKind::NotADirectory => ("NotADirectoryError", "Not a directory"),
        _ => ("OSError", "Input/output error"),
    }
}

/// `str(OSError)`
fn os_error(error: &std::io::Error, path: &str) -> String {
    let (_, message) = errno_name(error);
    format!(
        "[Errno {}] {message}: {}",
        error.raw_os_error().unwrap_or(0),
        text::repr(path)
    )
}

fn os_error_line(error: &std::io::Error, path: &str) -> String {
    format!("{}: {}", errno_name(error).0, os_error(error, path))
}

fn unicode_error(bytes: &[u8], error: std::str::Utf8Error) -> String {
    let at = error.valid_up_to();
    let byte = bytes.get(at).copied().unwrap_or(0);
    let (position, reason) = match error.error_len() {
        None => (
            format!("{at}-{}", bytes.len() - 1),
            "unexpected end of data",
        ),
        Some(1) if !(0xC2..=0xF4).contains(&byte) => (at.to_string(), "invalid start byte"),
        Some(_) => (at.to_string(), "invalid continuation byte"),
    };
    let what = if position.contains('-') {
        format!("bytes in position {position}")
    } else {
        format!("byte 0x{byte:02x} in position {position}")
    };
    format!("UnicodeDecodeError: 'utf-8' codec can't decode {what}: {reason}")
}

/// A whole file that has to be UTF-8, with its line ends as `\n`.
fn read_text(path: &str) -> Result<String, Fatal> {
    let bytes = std::fs::read(text::to_os(path)).map_err(|e| Fatal(os_error_line(&e, path)))?;
    let content =
        String::from_utf8(bytes).map_err(|e| Fatal(unicode_error(e.as_bytes(), e.utf8_error())))?;
    Ok(if content.contains('\r') {
        content.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        content
    })
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| text::from_os(&a))
        .collect();
    let mut out = output::Output::new();
    let result = run::run(&arguments, &mut out).and_then(|status| out.flush().map(|()| status));
    match result {
        Ok(status) => ExitCode::from(status),
        Err(Fatal(message)) => {
            let _ = out.flush();
            if !message.is_empty() {
                output::warn(&message);
            }
            ExitCode::from(1)
        }
    }
}
