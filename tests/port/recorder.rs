//! Stands in front of the compiler while the tests record: it writes down the sources of
//! the command, and then it becomes the compiler. `tests/support/recording.rs` builds it.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[path = "../support/corpus.rs"]
mod corpus;

fn main() {
    let program = std::env::current_exe().expect("the path of this program");
    let file = PathBuf::from(format!("{}.caller", program.display()));
    let bytes = std::fs::read(&file)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", file.display()));
    let fields = corpus::decode(&bytes);
    let caller = corpus::Caller::of_fields(&fields);
    let compiler = fields.iter().find(|(name, _)| name == "compiler");
    let compiler = compiler.map(|(_, path)| String::from_utf8_lossy(path).into_owned());
    let compiler = compiler.expect("the path of the compiler");

    let arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let mut command = Command::new(&compiler);
    command.args(std::env::args_os().skip(1));
    // Without a working folder the compiler says what is wrong.
    if let Ok(folder) = std::env::current_dir() {
        if arguments
            .iter()
            .any(|argument| argument == "daemon" || argument == "lsp")
        {
            serve(&mut command, move |messages| {
                caller.messages(&folder, &arguments, messages);
            });
        }
        caller.command(&folder, &arguments);
    }
    let error = command.exec();
    panic!("cannot start {compiler}: {error}");
}

/// Gives the messages to a compiler that goes on, and to `record` before that: a test can
/// change its files as soon as it has the answer.
fn serve(command: &mut Command, record: impl Fn(&str) + Send + 'static) -> ! {
    let mut server = command
        .stdin(Stdio::piped())
        .spawn()
        .expect("start the compiler");
    let mut input = server.stdin.take().expect("the input of the compiler");
    std::thread::spawn(move || {
        let mut part = vec![0; 1 << 20];
        let mut messages = Vec::new();
        loop {
            let length = std::io::stdin().read(&mut part).unwrap_or(0);
            if length == 0 {
                return;
            }
            messages.extend(&part[..length]);
            // A long message comes in parts, and the last one ends with `}`.
            if messages.trim_ascii_end().ends_with(b"}") {
                record(&String::from_utf8_lossy(&messages));
                messages.clear();
            }
            // The compiler can stop before the test does.
            if input.write_all(&part[..length]).is_err() {
                return;
            }
        }
    });
    let status = server.wait().expect("wait for the compiler");
    std::process::exit(status.code().unwrap_or(1));
}
