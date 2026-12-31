//! Runs a test program, and stops one that does not end.

use std::fmt;
use std::io::{ErrorKind, Read};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::program_guard::Program;

/// The most bytes that a program may write to one of its two outputs. A loop that
/// prints would fill the memory long before its time is over.
const MAX_OUTPUT: usize = 64 * 1024 * 1024;
/// How a program ends whose captured output (`LIYANA_TEST_IO_CAPTURE`) is longer than
/// [`MAX_OUTPUT`]: the exit code, and the end of its standard error. The text of a
/// panic can be the same, but not with this code. Both are from
/// `src/codegen/runtime/part01.c`.
const CAPTURE_LIMIT_EXIT: i32 = 72;
const CAPTURE_LIMIT_MESSAGE: &str =
    "\nLiyana runtime: more than 64 MiB of captured output (LIYANA_TEST_IO_CAPTURE)\n";
/// How much of the output an error shows.
const SHOWN_CHARS: usize = 2_000;

/// Why a run has no result.
#[derive(Debug)]
pub(crate) enum RunError {
    Io(std::io::Error),
    /// The program did not end before the limit.
    TooLong {
        limit: Duration,
        output: String,
    },
    /// The program wrote more than [`MAX_OUTPUT`], to an output or to its own copy
    /// of one.
    TooMuch {
        output: String,
    },
}

impl From<std::io::Error> for RunError {
    fn from(error: std::io::Error) -> Self {
        RunError::Io(error)
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::Io(error) => error.fmt(f),
            RunError::TooLong { limit, output } => write!(
                f,
                "the test did not end within {limit:?} and was stopped; `--timeout <SECONDS>` \
                 sets another limit{output}"
            ),
            RunError::TooMuch { output } => write!(
                f,
                "the test wrote more than {} MiB and was stopped{output}",
                MAX_OUTPUT / 1024 / 1024
            ),
        }
    }
}

impl std::error::Error for RunError {}

/// Runs `command` to its end, or for `limit`. It gets no input.
pub(super) fn run(command: &mut Command, limit: Option<Duration>) -> Result<Output, RunError> {
    // A limit that the clock cannot count is none.
    let deadline = limit.and_then(|limit| Instant::now().checked_add(limit));
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let mut child = Program::start(command)?;
    let stdout = Stream::new(child.stdout.take().expect("piped output"));
    let stderr = Stream::new(child.stderr.take().expect("piped output"));

    // The streams end with the program, unless it closes them. A process that the
    // program left behind can keep them open.
    let has_all = stdout.ends_before(deadline)
        && !stdout.is_too_long()
        && stderr.ends_before(deadline)
        && !stderr.is_too_long()
        && ends_before(&mut child, deadline)?;
    let is_in_time = has_all || child.try_wait()?.is_some();
    if !is_in_time {
        // An error says that the program has ended by now.
        let _ = child.kill();
    }
    let status = child.wait()?;
    let output = || {
        let outputs = [("stdout", stdout.start()), ("stderr", stderr.start())];
        let outputs = outputs.iter().filter(|(_, text)| !text.is_empty());
        let outputs = outputs.map(|(name, text)| format!("\n{name}:\n{text}"));
        outputs.collect::<String>()
    };
    let has_stopped_itself = status.code() == Some(CAPTURE_LIMIT_EXIT)
        && stderr.remove_end(CAPTURE_LIMIT_MESSAGE.as_bytes());
    match limit {
        _ if has_stopped_itself || stdout.is_too_long() || stderr.is_too_long() => {
            Err(RunError::TooMuch { output: output() })
        }
        Some(limit) if !is_in_time => Err(RunError::TooLong {
            limit,
            output: output(),
        }),
        _ => Ok(Output {
            status,
            stdout: stdout.take(),
            stderr: stderr.take(),
        }),
    }
}

/// Whether `child` ends before `deadline`.
fn ends_before(child: &mut Child, deadline: Option<Instant>) -> std::io::Result<bool> {
    let Some(deadline) = deadline else {
        return child.wait().map(|_| true);
    };
    let mut pause = Duration::from_millis(1);
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(pause);
        pause = Duration::from_millis(20).min(pause * 2);
    }
    Ok(true)
}

/// What a program writes to one of its outputs. A thread reads it, so that a program
/// that writes much does not wait.
struct Stream {
    bytes: Arc<Mutex<Vec<u8>>>,
    /// Gives an error as soon as the thread ends.
    end: Receiver<()>,
}

impl Stream {
    fn new(mut pipe: impl Read + Send + 'static) -> Self {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let (is_open, end) = channel::<()>();
        let all = Arc::clone(&bytes);
        thread::spawn(move || {
            let _is_open = is_open;
            let mut part = vec![0; 64 * 1024];
            loop {
                match pipe.read(&mut part) {
                    Ok(0) => break,
                    Ok(count) => {
                        let mut all = all.lock().expect("output of a test");
                        all.extend_from_slice(&part[..count]);
                        if all.len() > MAX_OUTPUT {
                            break;
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        });
        Self { bytes, end }
    }

    fn ends_before(&self, deadline: Option<Instant>) -> bool {
        let Some(deadline) = deadline else {
            return self.end.recv().is_err();
        };
        let rest = deadline.saturating_duration_since(Instant::now());
        self.end.recv_timeout(rest) != Err(RecvTimeoutError::Timeout)
    }

    fn is_too_long(&self) -> bool {
        self.bytes.lock().expect("output of a test").len() > MAX_OUTPUT
    }

    /// Removes `end` when the output has it.
    fn remove_end(&self, end: &[u8]) -> bool {
        let mut bytes = self.bytes.lock().expect("output of a test");
        let has_end = bytes.ends_with(end);
        if has_end {
            let len = bytes.len() - end.len();
            bytes.truncate(len);
        }
        has_end
    }

    /// The first characters, for an error.
    fn start(&self) -> String {
        let bytes = self.bytes.lock().expect("output of a test");
        // A character has at most four bytes.
        let end = bytes.len().min(4 * SHOWN_CHARS);
        let text = String::from_utf8_lossy(&bytes[..end]);
        let mut start = text.chars().take(SHOWN_CHARS).collect::<String>();
        if start.len() < bytes.len() {
            start.push_str("...");
        }
        start
    }

    fn take(&self) -> Vec<u8> {
        std::mem::take(&mut *self.bytes.lock().expect("output of a test"))
    }
}
