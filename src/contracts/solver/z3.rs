//! Runs the program `z3`.

use std::io::{ErrorKind, Write as _};
use std::process::{Command, Stdio};

use super::terms::{Answer, Query};

/// The version that the tests use. Another one can give other answers, and then
/// the same program is right on one machine and wrong on the next.
const VERSION: &str = "5.5.0";

/// Checks that `z3` is there and has the right version. The error is a message
/// for the user.
pub(super) fn find() -> Result<(), String> {
    let output = match Command::new("z3").arg("--version").output() {
        Ok(output) => String::from_utf8_lossy(&output.stdout).into_owned(),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err(format!(
                "no program `z3` in `PATH`; it must be z3 {VERSION}"
            ));
        }
        Err(error) => return Err(format!("`z3 --version` did not start: {error}")),
    };
    check_version(&output)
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

/// The answer to `query`. The error is a message for the user.
pub(super) fn answer(query: &Query) -> Result<Answer, String> {
    let output = run(&query.text).map_err(|error| format!("`z3` did not run: {error}"))?;
    let answer = query.read_answer(&output);
    answer.ok_or_else(|| {
        let line = output.lines().next().unwrap_or_default();
        format!("`z3` gave no answer, but `{line}`")
    })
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
