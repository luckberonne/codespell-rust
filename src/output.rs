//! Standard output and error, as bytes: what was not UTF-8 goes out as it came in.

use std::io::{IsTerminal, Write};

use crate::{Fatal, text};

pub struct Colors {
    pub file: &'static str,
    pub wrong: &'static str,
    pub right: &'static str,
    pub disable: &'static str,
}

impl Colors {
    pub fn new(enabled: bool) -> Self {
        let pick = |code| if enabled { code } else { "" };
        Self {
            file: pick("\x1b[33m"),
            wrong: pick("\x1b[31m"),
            right: pick("\x1b[32m"),
            disable: pick("\x1b[0m"),
        }
    }
}

pub struct Output {
    out: std::io::BufWriter<std::io::StdoutLock<'static>>,
    terminal: bool,
}

/// A reader that stopped reading: nothing more to say.
fn closed(_: std::io::Error) -> Fatal {
    Fatal(String::new())
}

impl Output {
    pub fn new() -> Self {
        let stdout = std::io::stdout();
        Self {
            terminal: stdout.is_terminal(),
            out: std::io::BufWriter::new(stdout.lock()),
        }
    }

    pub fn text(&mut self, text_value: &str) -> Result<(), Fatal> {
        self.bytes(&text::encode(text_value))
    }

    pub fn bytes(&mut self, bytes: &[u8]) -> Result<(), Fatal> {
        self.out.write_all(bytes).map_err(closed)
    }

    pub fn line(&mut self, line: &str) -> Result<(), Fatal> {
        self.text(line)?;
        self.bytes(b"\n")?;
        if self.terminal {
            self.flush()?;
        }
        Ok(())
    }

    pub fn flush(&mut self) -> Result<(), Fatal> {
        self.out.flush().map_err(closed)
    }
}

/// A line on standard error.
pub fn warn(message: &str) {
    let _ = writeln!(std::io::stderr(), "{}", text::for_stderr(message));
}
