//! Stops the programs of `liyana run` and `liyana test` when `liyana` ends first, for
//! example because a time limit stopped it.
//!
//! One shell for this process has a list of the programs that run. It reads the
//! changes of the list from its standard input. Only this process holds the other
//! end, so the system closes it whatever ends this process, also a signal that
//! nobody can catch. Then the shell stops the programs of the list.

use std::io;
use std::ops::{Deref, DerefMut};
use std::process::{Child, Command};

/// A program that ends when this process ends. Without a shell (not on Unix, or
/// when it cannot start) nothing stops it.
#[derive(Debug)]
pub(crate) struct Program {
    child: Child,
    #[cfg(unix)]
    guard: Option<&'static unix::Guard>,
}

impl Program {
    pub(crate) fn start(command: &mut Command) -> io::Result<Self> {
        #[cfg(unix)]
        let guard = unix::Guard::of_this_process();
        #[cfg(unix)]
        if let Some(guard) = guard {
            guard.add_program_of(command);
        }
        Ok(Self {
            child: command.spawn()?,
            #[cfg(unix)]
            guard,
        })
    }
}

impl Deref for Program {
    type Target = Child;

    fn deref(&self) -> &Child {
        &self.child
    }
}

impl DerefMut for Program {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

#[cfg(unix)]
impl Drop for Program {
    /// Another program can have the process id after the end of this one.
    fn drop(&mut self) {
        let Some(guard) = self.guard else { return };
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            // The shell has no other use for the list than this one.
            let _ = guard.tell('-', self.child.id());
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::io::{self, Write};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::sync::{Mutex, OnceLock};

    const SCRIPT: &str = "programs=' '
while read -r change program; do
  case $change in
    +) programs=\"$programs$program \" ;;
    -) programs=\"${programs%% $program *} ${programs#* $program }\" ;;
  esac
done
for program in $programs; do kill \"$program\"; done";

    #[derive(Debug)]
    pub(super) struct Guard {
        shell: Mutex<Child>,
        input: ChildStdin,
    }

    impl Guard {
        pub(super) fn of_this_process() -> Option<&'static Self> {
            static GUARD: OnceLock<Option<Guard>> = OnceLock::new();
            let guard = GUARD.get_or_init(Self::start).as_ref()?;
            let mut shell = guard.shell.lock().ok()?;
            // A program that tells it to a shell that is gone would end.
            matches!(shell.try_wait(), Ok(None)).then_some(guard)
        }

        fn start() -> Option<Self> {
            let mut shell = Command::new("/bin/sh")
                .args(["-c", SCRIPT])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            let input = shell.stdin.take()?;
            Some(Self {
                shell: Mutex::new(shell),
                input,
            })
        }

        /// The program of `command` tells the shell its process id before its first
        /// instruction. If this process told it, the program would go on when this
        /// process ends between the two.
        #[allow(unsafe_code)]
        pub(super) fn add_program_of(&'static self, command: &mut Command) {
            // SAFETY: between `fork` and `exec` the closure may only do what a signal
            // handler may do. It asks for the process id, writes digits into an array
            // on the stack and calls `write` once. It takes no memory and no lock.
            unsafe {
                command.pre_exec(move || self.tell('+', std::process::id()));
            }
        }

        /// The system does not mix the short lines of two processes in a pipe.
        pub(super) fn tell(&self, change: char, program: u32) -> io::Result<()> {
            let mut line = [0; 16];
            let mut rest = &mut line[..];
            writeln!(rest, "{change} {program}")?;
            let length = 16 - rest.len();
            (&self.input).write_all(&line[..length])
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    use std::process::Stdio;

    #[test]
    fn a_program_runs_as_without_a_guard() {
        for code in [0, 3] {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", &format!("read -r line; echo \"$line!\"; exit {code}")]);
            command.stdin(Stdio::piped()).stdout(Stdio::piped());
            let mut program = Program::start(&mut command).expect("start");
            use std::io::{Read, Write};
            let mut input = program.stdin.take().expect("input");
            input.write_all(b"text\n").expect("write");
            let mut output = String::new();
            let stdout = program.stdout.as_mut().expect("output");
            stdout.read_to_string(&mut output).expect("read");
            assert_eq!(output, "text!\n");
            assert_eq!(program.wait().expect("wait").code(), Some(code));
        }
        let missing = Program::start(&mut Command::new("/nothing/here"));
        assert_eq!(
            missing.expect_err("no program").kind(),
            io::ErrorKind::NotFound
        );
    }
}
