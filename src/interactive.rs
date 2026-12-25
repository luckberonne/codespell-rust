//! `-i`: asking before a fix.

use std::io::BufRead;

use crate::check::fix_case;
use crate::output::{Colors, Output};
use crate::{Fatal, text};

pub struct Question<'a> {
    pub line: &'a str,
    pub word: &'a str,
    /// Where the word is in `line`.
    pub span: (usize, usize),
    pub fix: bool,
    pub data: &'a str,
    pub has_reason: bool,
    pub interactive: u32,
    pub colors: &'a Colors,
    pub filename: &'a str,
    pub number: i64,
}

/// One line of standard input, or `None` at its end.
fn read_answer() -> Option<String> {
    let mut bytes = Vec::new();
    match std::io::stdin().lock().read_until(b'\n', &mut bytes) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(text::decode(&bytes)),
    }
}

impl Question<'_> {
    /// Returns whether to fix, with what (as the dictionary writes it), and whether that answer is for
    /// the rest of the file.
    pub fn ask(&self, out: &mut Output) -> Result<(bool, String, bool), Fatal> {
        let c = self.colors;
        let d = &c.disable;
        let head = format!(
            "{}{}{d}:{}{}{d}: ",
            c.file, self.filename, c.file, self.number
        );
        let (start, end) = self.span;
        let shown = format!(
            "{}{}{}{d}{}",
            &self.line[..start],
            c.wrong,
            self.word,
            &self.line[end..]
        );
        let unchanged = |remember| Ok((self.fix, self.data.to_string(), remember));
        let no_answer = |out: &mut Output| {
            out.line("\nNo answer: leaving the rest of this file alone")?;
            Ok((false, self.data.to_string(), true))
        };
        if self.fix && self.interactive & 1 != 0 {
            let fixed = fix_case(self.word, self.data);
            loop {
                out.text(&format!(
                    "{head}{shown}\t{} ==> {fixed} (Y/n/a/s) ",
                    self.word
                ))?;
                out.flush()?;
                let Some(answer) = read_answer() else {
                    return no_answer(out);
                };
                let mut answer = text::strip(&answer).to_uppercase();
                if answer.is_empty() {
                    answer = "Y".into();
                }
                match answer.as_str() {
                    "Y" | "N" | "A" | "S" => {
                        return Ok((
                            answer == "Y" || answer == "A",
                            self.data.to_string(),
                            answer == "A" || answer == "S",
                        ));
                    }
                    _ => out.line(
                        "Say 'y' or 'n' for this one, 'a' or 's' for all of them in this file",
                    )?,
                }
            }
        }
        if self.interactive & 2 == 0 || self.fix || self.has_reason {
            return unchanged(false);
        }
        let options: Vec<&str> = self.data.split(',').map(text::strip).collect();
        loop {
            out.text(&format!(
                "{head}{shown} Choose an option (blank for none, Na for whole file, s to skip): "
            ))?;
            for (number, option) in options.iter().enumerate() {
                out.text(&format!(" {number}) {}", fix_case(self.word, option)))?;
            }
            out.text(": ")?;
            out.flush()?;
            let Some(answer) = read_answer() else {
                return no_answer(out);
            };
            let answer = text::strip(&answer).to_lowercase();
            if answer.is_empty() {
                return unchanged(false);
            }
            if answer == "s" {
                return Ok((false, self.data.to_string(), true));
            }
            let remember = answer.ends_with('a');
            let number = if remember {
                &answer[..answer.len() - 1]
            } else {
                &answer
            };
            // Python's indexes may count from the end.
            let chosen = text::python_int(number).and_then(|n| {
                let n = if n < 0 {
                    n.checked_add(options.len() as i64)?
                } else {
                    n
                };
                usize::try_from(n).ok().and_then(|n| options.get(n))
            });
            match chosen {
                Some(option) if !option.is_empty() => {
                    return Ok((true, (*option).to_string(), remember));
                }
                Some(_) => {}
                None => out.line("Not a valid option\n")?,
            }
        }
    }
}
