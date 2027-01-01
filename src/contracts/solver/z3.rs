//! Runs the program `z3` and keeps its answers.

use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use super::terms::{Answer, Query};

/// The version that the tests use. Another one can give other answers, and then
/// the same program is right on one machine and wrong on the next.
const VERSION: &str = "5.5.0";

/// The program `z3` with the answers that it gave before.
pub(super) struct Solver {
    /// The folder with the answers, one file for each question. `None` when the
    /// program answers each time.
    answers: Option<PathBuf>,
}

impl Solver {
    /// Checks that `z3` is there and has the right version. The error is a message
    /// for the user.
    pub(super) fn find(answers: Option<PathBuf>) -> Result<Self, String> {
        let output = match Command::new("z3").arg("--version").output() {
            Ok(output) => String::from_utf8_lossy(&output.stdout).into_owned(),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Err(format!(
                    "no program `z3` in `PATH`; it must be z3 {VERSION}"
                ));
            }
            Err(error) => return Err(format!("`z3 --version` did not start: {error}")),
        };
        check_version(&output)?;
        Ok(Self { answers })
    }

    /// The answer to `query`. The error is a message for the user.
    pub(super) fn answer(&self, query: &Query) -> Result<Answer, String> {
        let file = self.answers.as_ref();
        let file = file.map(|answers| answers.join(file_name(&query.text)));
        let known = file.as_ref().and_then(|file| fs::read_to_string(file).ok());
        // A damaged file has no answer, so `z3` writes it again.
        if let Some(answer) = known.and_then(|output| query.read_answer(&output)) {
            return Ok(answer);
        }
        let output = run(&query.text).map_err(|error| format!("`z3` did not run: {error}"))?;
        let Some(answer) = query.read_answer(&output) else {
            let line = output.lines().next().unwrap_or_default();
            return Err(format!("`z3` gave no answer, but `{line}`"));
        };
        if let Some(file) = file {
            // Without the file, the program only runs again the next time.
            let _ = keep(&file, &output);
        }
        Ok(answer)
    }
}

/// The name of the file with the answer to the question `text`, which contains the
/// limits. Another version of `z3` can give another answer.
fn file_name(text: &str) -> String {
    let hash = Sha256::new()
        .chain_update(VERSION)
        .chain_update("\n")
        .chain_update(text)
        .finalize();
    format!("{hash:x}")
}

/// Writes the answer in one step, because another `liyana` can read the file now.
fn keep(file: &Path, output: &str) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    // Two threads can have the same question. Then only one of them writes.
    let new = file.with_extension(format!("{}.tmp", std::process::id()));
    let mut written = fs::File::create_new(&new)?;
    let written = written.write_all(output.as_bytes());
    let written = written.and_then(|()| fs::rename(&new, file));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

/// Checks the text that `z3 --version` prints: `Z3 version 5.5.0 - 64 bit`.
fn check_version(output: &str) -> Result<(), String> {
    match output.split_whitespace().nth(2) {
        Some(VERSION) => Ok(()),
        Some(other) => Err(format!(
            "`z3` has the version {other}; it must be {VERSION}"
        )),
        None => Err(format!(
            "`z3 --version` printed no version; it must be {VERSION}"
        )),
    }
}

fn run(text: &str) -> std::io::Result<String> {
    let mut child = Command::new("z3")
        .args(["-smt2", "-in"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    // `z3` answers only after `check-sat`, so it reads all before it writes. The
    // pipe closes at the end of this statement.
    let written = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(text.as_bytes()),
        None => Ok(()),
    };
    let output = child.wait_with_output()?;
    written?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tested_version_is_right() {
        assert_eq!(check_version("Z3 version 5.5.0 - 64 bit\n"), Ok(()));
        for (output, message) in [
            (
                "Z3 version 4.8.12 - 64 bit",
                "`z3` has the version 4.8.12; it must be 5.5.0",
            ),
            ("", "`z3 --version` printed no version; it must be 5.5.0"),
        ] {
            assert_eq!(check_version(output), Err(message.to_string()));
        }
    }
}
