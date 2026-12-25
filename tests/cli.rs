//! The behaviour of the command. The expected values are what the original answers.

use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// An empty directory of one test.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("scratch directory");
        Self(path)
    }

    fn file(&self, name: &str, content: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(&path, content).expect("file");
        path
    }

    /// Exit status, standard output and standard error.
    fn run_with(&self, arguments: &[&str], stdin: &[u8]) -> (i32, String, String) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_codespell"))
            .args(arguments)
            .current_dir(&self.0)
            .env_clear()
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("codespell starts");
        // A run that stops early does not read its input.
        let _ = child.stdin.take().expect("stdin").write_all(stdin);
        let done = child.wait_with_output().expect("codespell ends");
        (
            done.status.code().expect("exit status"),
            String::from_utf8_lossy(&done.stdout).into_owned(),
            String::from_utf8_lossy(&done.stderr).into_owned(),
        )
    }

    fn run(&self, arguments: &[&str]) -> (i32, String, String) {
        self.run_with(arguments, b"")
    }
}

fn mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("permissions");
}

#[test]
fn unreadable_files_are_named_and_unreadable_folders_passed_over() {
    let dir = Scratch::new("unreadable");
    let file = dir.file("d/no", b"teh\n");
    dir.file("d/shut/x", b"teh\n");
    dir.file("d/sub/ok", b"teh\n");
    let folder = dir.0.join("d/shut");
    mode(&file, 0o000);
    mode(&folder, 0o000);
    // Permissions do not hold back the administrator.
    let held = std::fs::read(&file).is_err();
    let result = dir.run(&["d"]);
    mode(&folder, 0o700);
    if held {
        assert_eq!(
            result,
            (
                65,
                "d/sub/ok:1: teh ==> the\n".into(),
                "WARNING: Permission denied: d/no\n".into()
            )
        );
    }
}

#[test]
fn write_changes_keeps_encoding_line_ends_mode_and_link() {
    let dir = Scratch::new("write");
    let file = dir.file("l", b"caf\xe9 teh\r\nabandonned\r\n");
    mode(&file, 0o640);
    symlink("l", dir.0.join("link")).expect("link");
    let (status, out, err) = dir.run(&["-w", "link"]);
    assert_eq!((status, out.as_str()), (0, ""));
    assert_eq!(
        err,
        "WARNING: Cannot decode file using encoding \"utf-8\": link\n\
         WARNING: Trying next encoding \"iso-8859-1\"\n\
         FIXED: link\n  link:1: teh ==> the\n  link:2: abandonned ==> abandoned\n"
    );
    assert_eq!(
        std::fs::read(&file).expect("file"),
        b"caf\xe9 the\r\nabandoned\r\n"
    );
    let meta = std::fs::metadata(&file).expect("metadata");
    assert_eq!(meta.permissions().mode() & 0o777, 0o640);
    assert!(dir.0.join("link").is_symlink());
}

#[test]
fn a_word_may_follow_an_empty_match_at_the_same_place() {
    let dir = Scratch::new("empty-match");
    dir.file("f", b"teh abandonned\n");
    let (status, out, _) = dir.run(&[r"--regex=|\w+", "f"]);
    assert_eq!(status, 65);
    assert_eq!(out, "f:1: teh ==> the\nf:1: abandonned ==> abandoned\n");
}

#[test]
fn a_pattern_this_port_cannot_run_is_refused_by_name() {
    let dir = Scratch::new("unsupported");
    dir.file("f", b"teh\n");
    for (pattern, what) in [
        ("(a)(?(1)b)", "the conditional group (?(1)...)"),
        (r"\N{BULLET}", r"the named character \N{BULLET}"),
    ] {
        let (status, out, err) = dir.run(&[&format!("--ignore-regex={pattern}"), "f"]);
        assert_eq!(status, 64);
        assert!(out.starts_with("usage: codespell"), "{out}");
        assert_eq!(
            err,
            format!(
                "ERROR: invalid --ignore-regex \"{pattern}\" (not supported by this port: {what})\n"
            )
        );
    }
}

#[test]
fn a_bad_pattern_gets_the_message_of_python() {
    let dir = Scratch::new("bad-pattern");
    let (status, _, err) = dir.run(&["--ignore-regex=(a", "f"]);
    assert_eq!(status, 64);
    assert_eq!(
        err,
        "ERROR: invalid --ignore-regex \"(a\" (missing ), unterminated subpattern at position 0)\n"
    );
}

#[test]
fn hard_encoding_detection_is_refused() {
    let dir = Scratch::new("chardet");
    let (status, _, err) = dir.run(&["-e"]);
    assert_eq!(status, 1);
    assert!(err.contains("not supported by this port"), "{err}");
}

#[test]
fn skip_patterns_leave_files_out() {
    let dir = Scratch::new("skip");
    dir.file("a.py", b"teh\n");
    dir.file("b.txt", b"teh\n");
    let (status, out, _) = dir.run(&["-S", "*.txt", "."]);
    assert_eq!((status, out.as_str()), (65, "./a.py:1: teh ==> the\n"));
}

#[test]
fn a_config_file_gives_options() {
    let dir = Scratch::new("config");
    dir.file("f", b"teh abandonned\n");
    dir.file(".codespellrc", b"[codespell]\nignore-words-list = teh\n");
    let (status, out, _) = dir.run(&["f"]);
    assert_eq!(status, 65);
    assert_eq!(out, "f:1: abandonned ==> abandoned\n");
}

#[test]
fn comments_silence_their_line() {
    let dir = Scratch::new("inline");
    let input = b"teh # codespell:ignore\nteh abandonned # codespell:ignore teh\n";
    let (status, out, _) = dir.run_with(&["-"], input);
    assert_eq!(status, 65);
    assert_eq!(
        out,
        "2: teh abandonned # codespell:ignore teh\n\tabandonned ==> abandoned\n"
    );
}

#[test]
fn what_the_multiline_pattern_matches_is_not_checked() {
    let dir = Scratch::new("multiline");
    let input = b"teh\nx-off\nteh\nx-on\nteh\n";
    let (status, out, _) = dir.run_with(&["--ignore-multiline-regex", "x-off.*x-on", "-"], input);
    assert_eq!(status, 65);
    assert_eq!(out, "1: teh\n\tteh ==> the\n5: teh\n\tteh ==> the\n");
}

#[test]
fn a_question_without_an_answer_changes_nothing() {
    let dir = Scratch::new("no-answer");
    let file = dir.file("g", b"abandonned\n");
    let (status, out, _) = dir.run(&["-w", "-i", "3", "g"]);
    assert_eq!(status, 0);
    assert_eq!(
        out,
        "g:1: abandonned\n\tabandonned ==> abandoned (Y/n/a/s) \n\
         No answer: leaving the rest of this file alone\n"
    );
    assert_eq!(std::fs::read(file).expect("file"), b"abandonned\n");
}

/// Lines no backtracking engine gets through: the built-in patterns have to take any length.
#[test]
fn long_lines_are_checked() {
    let dir = Scratch::new("long-lines");
    for (name, unit, count) in [
        ("dotted", "foo.", 2500),
        ("letter-dots", "a.", 5000),
        ("word", "a", 1_100_000),
        ("marks", "!", 3_000_000),
    ] {
        dir.file(name, format!("{} teh\n", unit.repeat(count)).as_bytes());
        for options in [
            &[][..],
            &["--uri-ignore-words-list", "*"],
            &["--uri-ignore-words-list", "teh"],
        ] {
            let (status, out, err) = dir.run(&[options, &[name]].concat());
            assert_eq!(
                (status, out, err),
                (65, format!("{name}:1: teh ==> the\n"), String::new())
            );
        }
    }
    let comment = format!("{} # codespell:ignore\nteh\n", "!".repeat(3_000_000));
    dir.file("comment", comment.as_bytes());
    let (status, out, _) = dir.run(&["comment"]);
    assert_eq!((status, out.as_str()), (65, "comment:2: teh ==> the\n"));
}

#[test]
fn uris_and_mail_addresses_are_found_as_the_pattern_finds_them() {
    let dir = Scratch::new("uris");
    dir.file("f", b"http://teh.org/teh me@teh.org. xhttp://teh teh\n");
    let (status, out, _) = dir.run(&["--uri-ignore-words-list", "*", "f"]);
    assert_eq!(
        (status, out.as_str()),
        (65, "f:1: teh ==> the\nf:1: teh ==> the\n")
    );
}

#[test]
fn a_correction_takes_the_case_of_the_word() {
    let dir = Scratch::new("case");
    dir.file("f", b"TEH Teh teh tEH TEh\nACN Acn aCN\n");
    let (status, out, _) = dir.run(&["f"]);
    assert_eq!(status, 65);
    assert_eq!(
        out,
        "f:1: TEH ==> THE\nf:1: Teh ==> The\nf:1: teh ==> the\nf:1: tEH ==> the\nf:1: TEh ==> the\n\
         f:2: ACN ==> CAN, ACNE\nf:2: Acn ==> Can, Acne\nf:2: aCN ==> can, acne\n"
    );
}

#[test]
fn codespellrc_comes_after_setup_cfg() {
    let dir = Scratch::new("config-order");
    dir.file("f", b"teh abandonned\n");
    dir.file("setup.cfg", b"[codespell]\nignore-words-list = teh\n");
    dir.file(
        ".codespellrc",
        b"[codespell]\nignore-words-list = abandonned\n",
    );
    let (status, out, _) = dir.run(&["f"]);
    assert_eq!((status, out.as_str()), (65, "f:1: teh ==> the\n"));
}

#[test]
fn write_changes_keeps_the_execute_bits() {
    let dir = Scratch::new("write-mode");
    let file = dir.file("f", b"teh\n");
    mode(&file, 0o751);
    assert_eq!(dir.run(&["-w", "f"]).0, 0);
    let meta = std::fs::metadata(&file).expect("metadata");
    assert_eq!(meta.permissions().mode() & 0o7777, 0o751);
}

#[test]
fn a_toml_file_with_a_byte_order_mark_is_refused() {
    let dir = Scratch::new("toml-bom");
    dir.file("pyproject.toml", b"\xef\xbb\xbf[tool.codespell]\n");
    let (status, out, err) = dir.run(&["."]);
    assert_eq!((status, out.as_str()), (1, ""));
    assert!(err.contains("TOMLDecodeError"), "{err}");
}
