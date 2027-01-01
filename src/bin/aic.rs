//! The old name of the command. It says the new name on standard error, and then starts
//! `liyana` from its own folder with the same arguments. Standard output and the exit code
//! are those of `liyana`.
//!
//! `docs/compatibility-migration-policy.md` says when it goes away.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const NOTICE: &str = "note: `aic` is now `liyana`; the old name works until version 1.0";
/// `EXIT_INTERNAL_ERROR` of `liyana`. This program does not use the library, so it stays small.
const FAILURE: u8 = 3;

fn main() -> ExitCode {
    eprintln!("{NOTICE}");
    let Some(liyana) = env::current_exe().ok().and_then(|it| liyana_next_to(&it)) else {
        eprintln!("aic: the program `liyana` is not in the folder of `aic`: install both again");
        return ExitCode::from(FAILURE);
    };
    let mut command = Command::new(&liyana);
    command.args(env::args_os().skip(1));
    become_command(command).unwrap_or_else(|error| {
        eprintln!("aic: cannot start `{}`: {error}", liyana.display());
        ExitCode::from(FAILURE)
    })
}

/// `aic` can be a link to the file next to `liyana`. Linux gives the path of that file and
/// macOS the one of the link, so this follows the link: each system starts the `liyana` of
/// the same installation.
fn liyana_next_to(program: &Path) -> Option<PathBuf> {
    let name = format!("liyana{}", env::consts::EXE_SUFFIX);
    let program = program.canonicalize();
    let file = program.ok()?.with_file_name(name);
    file.is_file().then_some(file)
}

/// The process stays the same, so a signal and the end of the parent reach `liyana`.
#[cfg(unix)]
fn become_command(mut command: Command) -> std::io::Result<ExitCode> {
    use std::os::unix::process::CommandExt;
    Err(command.exec())
}

#[cfg(not(unix))]
fn become_command(mut command: Command) -> std::io::Result<ExitCode> {
    let code = command.status()?.code();
    let code = code.and_then(|code| u8::try_from(code).ok());
    Ok(ExitCode::from(code.unwrap_or(FAILURE)))
}
