//! Doc code-block gate (REL-T2, #475).
//!
//! Every fenced code block whose info string starts with `liyana` in a Markdown
//! file that git tracks in this repository (untracked files are not checked)
//! is compiled with the real CLI, so the docs cannot
//! show code that the compiler rejects. The info string decides what happens:
//!
//! | Info string            | Meaning                                                        |
//! |------------------------|----------------------------------------------------------------|
//! | `liyana`               | A whole program or module: `liyana check` reports no error and `liyana build --artifact obj` succeeds. |
//! | `liyana fragment`      | Not a whole program (signature listings, statements, multi-file layouts): skipped on purpose. |
//! | `liyana error=E1202,E1230` | A deliberately wrong example: `liyana check` fails and reports every listed code. |
//!
//! `aic`, the name from before, works in the same way until version 1.0.
//!
//! Any other word after the name fails the test, so a typo cannot skip a block
//! silently. The rules are documented for authors in `docs/contributing.md`
//! ("Code blocks in docs").
//!
//! Set `LIYANA_DOC_TEST_FILTER=<substring>` to check only Markdown files whose
//! repository-relative path contains the substring.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

mod support;

/// Directories that never hold repository docs: VCS data, editor and agent
/// state (all hidden directories), build output and generated graphs. The files
/// in `benchmarks/agent-tasks` have programs with gaps and wrong answers on
/// purpose, and `make agent-tasks-check` compiles them.
const SKIPPED_DIRS: &[&str] = &["target", "graphify-out", "node_modules", "agent-tasks"];

/// The names of the language in an info string, the present one first.
const LANGUAGES: [&str; 2] = ["liyana", "aic"];

/// A smaller count means the walk or the fence parser broke.
const MIN_COMPILED_BLOCKS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
enum BlockMode {
    Compile,
    Fragment,
    Error(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CodeBlock {
    /// 1-based line of the opening fence.
    line: usize,
    info: String,
    source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BlockError {
    line: usize,
    message: String,
}

impl fmt::Display for BlockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

fn is_source(info: &str) -> bool {
    let name = info.split_whitespace().next();
    name.is_some_and(|name| LANGUAGES.contains(&name))
}

/// Parses the words after the name of the language in a fence info string.
fn parse_mode(info: &str) -> Result<BlockMode, String> {
    if !is_source(info) {
        return Err(format!(
            "info string must start with `liyana`, found `{info}`"
        ));
    }
    let words = info.split_whitespace().skip(1);
    let mut mode = BlockMode::Compile;
    for word in words {
        let next = if word == "fragment" {
            BlockMode::Fragment
        } else if let Some(list) = word.strip_prefix("error=") {
            let codes: Vec<String> = list.split(',').map(str::to_string).collect();
            if codes.iter().any(|code| !is_diagnostic_code(code)) {
                return Err(format!(
                    "`{word}` must list diagnostic codes such as `error=E1202` or `error=E1202,E1230`"
                ));
            }
            BlockMode::Error(codes)
        } else {
            return Err(format!(
                "unknown attribute `{word}` in info string `{info}`; use `liyana`, `liyana fragment` or `liyana error=E1202`"
            ));
        };
        if mode != BlockMode::Compile {
            return Err(format!(
                "info string `{info}` combines several modes; use exactly one of `fragment` or `error=..`"
            ));
        }
        mode = next;
    }
    Ok(mode)
}

fn is_diagnostic_code(code: &str) -> bool {
    code.len() == 5 && code.starts_with('E') && code[1..].chars().all(|c| c.is_ascii_digit())
}

/// Returns the fence characters (```` ``` ```` or `~~~`, at least three) that
/// open a fenced block on this line, with the indentation and the info string.
fn fence_open(line: &str) -> Option<(usize, char, usize, &str)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let fence_char = rest.chars().next()?;
    if fence_char != '`' && fence_char != '~' {
        return None;
    }
    let fence_len = rest.len() - rest.trim_start_matches(fence_char).len();
    if fence_len < 3 {
        return None;
    }
    let info = rest[fence_len..].trim();
    if fence_char == '`' && info.contains('`') {
        return None;
    }
    Some((indent, fence_char, fence_len, info))
}

fn is_fence_close(line: &str, fence_char: char, fence_len: usize) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let run = trimmed.len() - trimmed.trim_start_matches(fence_char).len();
    run >= fence_len && trimmed[run..].trim().is_empty()
}

/// Extracts every fenced block whose info string's first word is the name of the language.
/// Blocks in other languages are skipped. An unclosed fence with the name is an error.
fn extract_source_blocks(markdown: &str) -> Result<Vec<CodeBlock>, BlockError> {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut blocks = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let Some((indent, fence_char, fence_len, info)) = fence_open(lines[index]) else {
            index += 1;
            continue;
        };
        let open_line = index + 1;
        let is_source = is_source(info);
        let mut body = Vec::new();
        index += 1;
        let mut closed = false;
        while index < lines.len() {
            if is_fence_close(lines[index], fence_char, fence_len) {
                closed = true;
                index += 1;
                break;
            }
            let line = lines[index];
            let strip = indent.min(line.len() - line.trim_start_matches(' ').len());
            body.push(&line[strip..]);
            index += 1;
        }
        if !is_source {
            continue;
        }
        if !closed {
            return Err(BlockError {
                line: open_line,
                message: "`liyana` code block is never closed".to_string(),
            });
        }
        let mut source = body.join("\n");
        source.push('\n');
        blocks.push(CodeBlock {
            line: open_line,
            info: info.to_string(),
            source,
        });
    }
    Ok(blocks)
}

/// Extracts the codes of error diagnostics (`error[E1202]`) from CLI output.
fn error_codes(output: &str) -> Vec<String> {
    let mut codes = Vec::new();
    let mut rest = output;
    while let Some(pos) = rest.find("error[E") {
        let candidate = &rest[pos + 6..];
        if candidate.len() >= 6 && candidate.as_bytes()[5] == b']' {
            let code = &candidate[..5];
            if is_diagnostic_code(code) && !codes.iter().any(|c| c == code) {
                codes.push(code.to_string());
            }
        }
        rest = &rest[pos + 7..];
    }
    codes
}

/// The Markdown files the gate checks. In a git checkout these are the files
/// git tracks (staged new files included): untracked files, such as a
/// developer's local notes, are not repository docs and must not decide
/// whether `make ci` passes. Outside a git checkout (for example an unpacked
/// source archive) every Markdown file under `root` is checked.
fn markdown_files(root: &Path) -> Vec<PathBuf> {
    let mut files = tracked_markdown_files(root).unwrap_or_else(|| walked_markdown_files(root));
    files.sort();
    files
}

/// Markdown files that git tracks under `root`, without the skipped
/// directories. `None` when `root` is not inside a git work tree or `git`
/// cannot run.
fn tracked_markdown_files(root: &Path) -> Option<Vec<PathBuf>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "--", "*.md"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let files = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| String::from_utf8_lossy(entry).into_owned())
        .filter(|rel| {
            let mut dirs: Vec<&str> = rel.split('/').collect();
            dirs.pop();
            !dirs
                .iter()
                .any(|dir| dir.starts_with('.') || SKIPPED_DIRS.contains(dir))
        })
        .map(|rel| root.join(rel))
        // A tracked file deleted in the work tree is not checked.
        .filter(|path| path.is_file())
        .collect();
    Some(files)
}

fn walked_markdown_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir).unwrap_or_else(|err| panic!("read {dir:?}: {err}"));
        for entry in entries {
            let entry = entry.expect("read dir entry");
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let file_type = entry.file_type().expect("file type");
            if file_type.is_dir() {
                if !name.starts_with('.') && !SKIPPED_DIRS.contains(&name.as_str()) {
                    stack.push(path);
                }
            } else if file_type.is_file() && name.ends_with(".md") {
                files.push(path);
            }
        }
    }
    files
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n      ")
}

struct Job {
    doc: String,
    block: CodeBlock,
    mode: BlockMode,
}

enum Outcome {
    Pass,
    Fail(String),
}

fn run_aic(args: &[&str], cwd: &Path) -> (bool, String) {
    let output = Command::new(support::liyana())
        .args(args)
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .output()
        .expect("run aic");
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    (output.status.success(), text)
}

fn run_job(job: &Job, work_dir: &Path) -> Outcome {
    fs::create_dir_all(work_dir).expect("create block dir");
    let file = work_dir.join("block.liy");
    fs::write(&file, &job.block.source).expect("write block");
    let file_arg = file.to_str().expect("utf-8 path");
    let (check_ok, check_out) = run_aic(&["check", file_arg], work_dir);
    match &job.mode {
        BlockMode::Fragment => Outcome::Pass,
        BlockMode::Compile => {
            if !check_ok {
                return Outcome::Fail(format!(
                    "`liyana check` failed:\n      {}",
                    tail(&check_out, 6)
                ));
            }
            let obj = work_dir.join("block.o");
            let obj_arg = obj.to_str().expect("utf-8 path");
            let (build_ok, build_out) = run_aic(
                &[
                    "build",
                    file_arg,
                    "--artifact",
                    "obj",
                    "--all-functions",
                    "-o",
                    obj_arg,
                ],
                work_dir,
            );
            if build_ok {
                Outcome::Pass
            } else {
                Outcome::Fail(format!(
                    "`liyana check` passed but `liyana build --artifact obj` failed:\n      {}",
                    tail(&build_out, 6)
                ))
            }
        }
        BlockMode::Error(expected) => {
            if check_ok {
                return Outcome::Fail(format!(
                    "marked `error={}` but `liyana check` passed",
                    expected.join(",")
                ));
            }
            let found = error_codes(&check_out);
            let missing: Vec<&String> = expected.iter().filter(|c| !found.contains(c)).collect();
            if missing.is_empty() {
                Outcome::Pass
            } else {
                Outcome::Fail(format!(
                    "expected error codes {missing:?} not reported; found {found:?}:\n      {}",
                    tail(&check_out, 6)
                ))
            }
        }
    }
}

#[test]
fn every_code_block_in_docs_compiles() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let filter = std::env::var("LIYANA_DOC_TEST_FILTER").ok();
    let mut jobs = Vec::new();
    let mut failures = Vec::new();
    for path in markdown_files(&root) {
        let rel = path
            .strip_prefix(&root)
            .expect("doc under root")
            .to_string_lossy()
            .replace('\\', "/");
        if let Some(filter) = &filter {
            if !rel.contains(filter.as_str()) {
                continue;
            }
        }
        let text = fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {rel}: {err}"));
        let blocks = match extract_source_blocks(&text) {
            Ok(blocks) => blocks,
            Err(err) => {
                failures.push(format!("{rel}: {err}"));
                continue;
            }
        };
        for block in blocks {
            match parse_mode(&block.info) {
                Ok(mode) => jobs.push(Job {
                    doc: rel.clone(),
                    block,
                    mode,
                }),
                Err(message) => failures.push(format!("{rel}:{}: {message}", block.line)),
            }
        }
    }

    let scratch = tempfile::tempdir().expect("temp dir");
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(8);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(support::corpus::in_new_thread(|| loop {
                let index = next.fetch_add(1, Ordering::SeqCst);
                let Some(job) = jobs.get(index) else { break };
                let outcome = run_job(job, &scratch.path().join(format!("block{index}")));
                results.lock().expect("results lock").push((index, outcome));
            }));
        }
    });

    let mut results = results.into_inner().expect("results");
    results.sort_by_key(|(index, _)| *index);
    let mut compiled = 0;
    let mut fragments = 0;
    let mut error_examples = 0;
    for (index, outcome) in results {
        let job = &jobs[index];
        match job.mode {
            BlockMode::Compile => compiled += 1,
            BlockMode::Fragment => fragments += 1,
            BlockMode::Error(_) => error_examples += 1,
        }
        if let Outcome::Fail(message) = outcome {
            failures.push(format!(
                "{}:{} (```{}): {message}",
                job.doc, job.block.line, job.block.info
            ));
        }
    }

    eprintln!(
        "doc code blocks: {compiled} compiled, {error_examples} expected-error, {fragments} fragment"
    );
    assert!(
        failures.is_empty(),
        "{} doc code block(s) failed (see tests/doc_code_blocks_tests.rs for the info-string rules):\n  {}",
        failures.len(),
        failures.join("\n  ")
    );
    if filter.is_none() {
        assert!(
            compiled >= MIN_COMPILED_BLOCKS,
            "only {compiled} compiled `liyana` blocks found; expected at least {MIN_COMPILED_BLOCKS}"
        );
    }
}

#[test]
fn info_string_modes_parse() {
    assert_eq!(parse_mode("liyana"), Ok(BlockMode::Compile));
    assert_eq!(parse_mode("aic"), Ok(BlockMode::Compile));
    assert_eq!(parse_mode("liyana fragment"), Ok(BlockMode::Fragment));
    assert_eq!(
        parse_mode("liyana error=E1202"),
        Ok(BlockMode::Error(vec!["E1202".to_string()]))
    );
    assert_eq!(
        parse_mode("liyana  error=E1202,E1230"),
        Ok(BlockMode::Error(vec![
            "E1202".to_string(),
            "E1230".to_string()
        ]))
    );
}

#[test]
fn info_string_rejects_unknown_or_malformed_attributes() {
    assert!(parse_mode("liyana ignore")
        .unwrap_err()
        .contains("unknown attribute"));
    assert!(parse_mode("liyana fragmnet")
        .unwrap_err()
        .contains("unknown attribute"));
    assert!(parse_mode("liyana error=")
        .unwrap_err()
        .contains("diagnostic codes"));
    assert!(parse_mode("liyana error=E12")
        .unwrap_err()
        .contains("diagnostic codes"));
    assert!(parse_mode("liyana error=e1202")
        .unwrap_err()
        .contains("diagnostic codes"));
    assert!(parse_mode("liyana fragment error=E1202")
        .unwrap_err()
        .contains("several modes"));
    assert!(parse_mode("rust").is_err());
}

#[test]
fn extracts_only_source_blocks_with_lines_and_indentation() {
    let markdown = "\
# Title

```aic
fn main() -> Int { 0 }
```

```rust
fn ignored() {}
```

1. Step:

   ```liyana fragment
   let x = 1;
     nested();
   ```

~~~~liyana error=E1202
```
fn bad() -> Int { true }
~~~~
";
    let blocks = extract_source_blocks(markdown).expect("blocks");
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[0].line, 3);
    assert_eq!(blocks[0].info, "aic");
    assert_eq!(blocks[0].source, "fn main() -> Int { 0 }\n");
    assert_eq!(blocks[1].line, 13);
    assert_eq!(blocks[1].info, "liyana fragment");
    assert_eq!(blocks[1].source, "let x = 1;\n  nested();\n");
    assert_eq!(blocks[2].info, "liyana error=E1202");
    assert_eq!(blocks[2].source, "```\nfn bad() -> Int { true }\n");
}

#[test]
fn the_name_must_be_the_whole_first_word() {
    let markdown = "```aicore\nnot a source\n```\n```text liyana\nnot a source\n```\n";
    assert!(extract_source_blocks(markdown).expect("blocks").is_empty());
}

#[test]
fn an_unclosed_fence_is_reported() {
    let err = extract_source_blocks("intro\n```liyana\nfn main() -> Int { 0 }\n").unwrap_err();
    assert_eq!(err.line, 2);
    assert!(err.message.contains("never closed"));
}

#[test]
fn error_codes_are_collected_once_in_order() {
    let output = "error[E1202]: bad\n  --> x.liy:1:1\nnote[E4003]: kept\nerror[E1230]: worse\nerror[E1202]: again\nerror[E12]: short\n";
    assert_eq!(error_codes(output), vec!["E1202", "E1230"]);
}

#[test]
fn only_tracked_markdown_is_checked_in_a_git_checkout() {
    let repo = tempfile::tempdir().expect("temp dir");
    let root = repo.path();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    for dir in ["docs", ".github", "target", "notes"] {
        fs::create_dir_all(root.join(dir)).expect("create dir");
    }
    for file in [
        "README.md",
        "docs/guide.md",
        "docs/deleted.md",
        ".github/hidden.md",
        "target/built.md",
        "notes/untracked.md",
        "docs/untracked.md",
    ] {
        fs::write(root.join(file), "# doc\n").expect("write doc");
    }
    git(&[
        "add",
        "-f",
        "README.md",
        "docs/guide.md",
        "docs/deleted.md",
        ".github/hidden.md",
        "target/built.md",
    ]);
    fs::remove_file(root.join("docs/deleted.md")).expect("delete tracked doc");

    assert_eq!(
        markdown_files(root),
        vec![root.join("README.md"), root.join("docs/guide.md")]
    );
}

#[test]
fn every_markdown_file_is_walked_outside_a_git_checkout() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    assert!(tracked_markdown_files(root).is_none());
    for sub in ["docs", ".hidden", "node_modules"] {
        fs::create_dir_all(root.join(sub)).expect("create dir");
    }
    for file in [
        "README.md",
        "docs/guide.md",
        "docs/notes.txt",
        ".hidden/skip.md",
        "node_modules/skip.md",
    ] {
        fs::write(root.join(file), "# doc\n").expect("write doc");
    }

    assert_eq!(
        markdown_files(root),
        vec![root.join("README.md"), root.join("docs").join("guide.md")]
    );
}
