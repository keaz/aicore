//! `aic fmt` for a file, or for each `.aic` file below a folder.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::diagnostics::Diagnostic;
use crate::formatter::{format_source, FormatError};
use crate::lexer::{self, TokenKind};

/// What [`format_path`] did with a file.
#[derive(Debug)]
pub enum Outcome {
    /// It has the canonical form.
    Formatted,
    /// It has another text now, or it would have with `is_check`.
    Changed,
    /// It has syntax errors, so it stays as it is.
    Diagnostics(Vec<Diagnostic>),
    /// The formatter did not verify its own result, so the file stays as it is.
    NotVerified(FormatError),
    /// The path cannot be read or written, or a folder has no `.aic` file.
    Unusable(io::Error),
}

/// Formats `input`, or each `.aic` file below it. With `is_check`, no file changes. A file
/// below a folder that has a `spec fn` is for `aic synthesize` and no program, so it is not
/// in the result.
pub fn format_path(input: &Path, is_check: bool) -> Vec<(PathBuf, Outcome)> {
    if !input.is_dir() {
        let outcome = format_file(input, is_check).unwrap_or_else(Outcome::Unusable);
        return vec![(input.to_path_buf(), outcome)];
    }
    let mut files = Vec::new();
    find_files(input, &mut files);
    if files.is_empty() {
        let error = io::Error::other("the folder has no `.aic` file");
        files.push((input.to_path_buf(), Some(error)));
    }
    let outcomes = files.into_iter().filter_map(|(file, error)| {
        let outcome = match error {
            Some(error) => Outcome::Unusable(error),
            None => format_file(&file, is_check).unwrap_or_else(Outcome::Unusable),
        };
        let is_spec = matches!(outcome, Outcome::Diagnostics(_)) && has_spec(&file);
        (!is_spec).then_some((file, outcome))
    });
    outcomes.collect()
}

fn has_spec(file: &Path) -> bool {
    let source = fs::read_to_string(file).unwrap_or_default();
    let (tokens, _) = lexer::lex(&source, &file.to_string_lossy());
    tokens.windows(2).any(|pair| {
        let is_spec = matches!(&pair[0].kind, TokenKind::Ident(word) if word == "spec");
        is_spec && matches!(pair[1].kind, TokenKind::KwFn)
    })
}

fn format_file(file: &Path, is_check: bool) -> io::Result<Outcome> {
    let source = fs::read_to_string(file)?;
    let result = format_source(&source, &file.to_string_lossy());
    write_result(file, &source, result, is_check)
}

/// What the user reads for [`Outcome::NotVerified`].
pub fn not_verified_message(file: &Path, error: &FormatError) -> String {
    let file = file.display();
    format!("internal error: `aic fmt` has a defect: {error}. {file} is unchanged")
}

/// Writes the `result` of the formatter for `file`, which has the text `source`.
fn write_result(
    file: &Path,
    source: &str,
    result: Result<String, FormatError>,
    is_check: bool,
) -> io::Result<Outcome> {
    match result {
        Ok(formatted) if formatted == source => Ok(Outcome::Formatted),
        Ok(formatted) => {
            if !is_check {
                fs::write(file, formatted)?;
            }
            Ok(Outcome::Changed)
        }
        Err(FormatError::Diagnostics(diagnostics)) => Ok(Outcome::Diagnostics(diagnostics)),
        Err(error @ FormatError::Verification(_)) => Ok(Outcome::NotVerified(error)),
    }
}

/// Adds the `.aic` files below `folder` in the order of their paths, and the folders that
/// cannot be read.
fn find_files(folder: &Path, files: &mut Vec<(PathBuf, Option<io::Error>)>) {
    let entries = fs::read_dir(folder).and_then(|it| it.collect::<io::Result<Vec<_>>>());
    let mut entries = match entries {
        Ok(entries) => entries,
        Err(error) => return files.push((folder.to_path_buf(), Some(error))),
    };
    entries.sort_by_key(|entry| entry.path());
    for entry in entries {
        let path = entry.path();
        // A link to a folder can lead back here.
        let is_folder = entry.file_type().is_ok_and(|it| it.is_dir());
        if is_folder {
            if !is_generated(&entry.file_name().to_string_lossy()) {
                find_files(&path, files);
            }
        } else if path.extension().is_some_and(|it| it == "aic") && path.is_file() {
            files.push((path, None));
        }
    }
}

/// `.aic`, `.aic-cache`, `.git` and other folders that a tool writes.
fn is_generated(folder: &str) -> bool {
    folder.starts_with('.') || matches!(folder, "target" | "node_modules")
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    const RIGHT: &str = "fn f() -> Int {\n    1\n}\n";
    const WRONG: &str = "fn f() -> Int { 1 }\n";

    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let folder = tempdir().expect("tempdir");
        for (path, text) in files {
            let path = folder.path().join(path);
            fs::create_dir_all(path.parent().expect("a folder")).expect("create folder");
            fs::write(path, text).expect("write file");
        }
        folder
    }

    fn outcomes(folder: &Path, input: &Path, is_check: bool) -> Vec<(String, String)> {
        let found = format_path(input, is_check).into_iter();
        let found = found.map(|(path, outcome)| {
            let path = path.strip_prefix(folder).unwrap_or(&path);
            let outcome = format!("{outcome:?}");
            let kind = outcome.split('(').next().unwrap_or_default();
            (path.to_string_lossy().replace('\\', "/"), kind.to_string())
        });
        found.collect()
    }

    #[test]
    fn a_result_that_is_not_verified_leaves_the_file_as_it_is() {
        let folder = folder(&[("a.aic", WRONG)]);
        let file = folder.path().join("a.aic");
        let error = FormatError::Verification("changes `Int`".to_string());
        let outcome = write_result(&file, WRONG, Err(error), false).expect("an outcome");
        let Outcome::NotVerified(error) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(fs::read_to_string(&file).expect("read"), WRONG);
        let message = not_verified_message(Path::new("a.aic"), &error);
        let expected = "internal error: `aic fmt` has a defect: formatter self-check failed: changes `Int`. a.aic is unchanged";
        assert_eq!(message, expected);
    }

    #[test]
    fn a_folder_has_each_file_but_not_the_generated_ones() {
        let folder = folder(&[
            ("src/main.aic", WRONG),
            ("src/a/deep.aic", WRONG),
            ("src/broken.aic", "fn f( { }"),
            ("tests/right.aic", RIGHT),
            (
                "specs/f.aic",
                "spec fn f() -> Int {\n    ensures result > 0\n}\n",
            ),
            ("notes.txt", WRONG),
            (".aic/session.aic", WRONG),
            (".aic-cache/harness/x.aic", WRONG),
            ("target/x.aic", WRONG),
        ]);
        let root = folder.path();
        let expected = |changed: &str| {
            [
                ("src/a/deep.aic", changed),
                ("src/broken.aic", "Diagnostics"),
                ("src/main.aic", changed),
                ("tests/right.aic", "Formatted"),
            ]
            .map(|(path, outcome)| (path.to_string(), outcome.to_string()))
        };
        let read = |path: &str| fs::read_to_string(root.join(path)).expect("read file");
        assert_eq!(outcomes(root, root, true), expected("Changed"));
        assert_eq!(read("src/main.aic"), WRONG);
        assert_eq!(outcomes(root, root, false), expected("Changed"));
        assert_eq!(read("src/main.aic"), RIGHT);
        assert_eq!(read("target/x.aic"), WRONG);
        assert_eq!(outcomes(root, root, true), expected("Formatted"));
        // A spec that the user names has the errors of the parser.
        let found = outcomes(root, &root.join("specs/f.aic"), true);
        assert_eq!(found[0].1, "Diagnostics");
    }

    #[test]
    fn a_path_that_cannot_be_used_has_an_error() {
        let folder = folder(&[("empty/notes.txt", ""), ("one.txt", RIGHT)]);
        let root = folder.path();
        fs::write(root.join("bytes.aic"), [0xff, 0xfe]).expect("write file");
        for input in ["missing.aic", "empty", "bytes.aic"] {
            let found = outcomes(root, &root.join(input), true);
            assert_eq!(found, [(input.to_string(), "Unusable".to_string())]);
        }
        // The name of a file does not matter when the user names it.
        let found = outcomes(root, &root.join("one.txt"), true);
        assert_eq!(found, [("one.txt".to_string(), "Formatted".to_string())]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_around_it_ends() {
        let folder = folder(&[("src/main.aic", RIGHT)]);
        let root = folder.path();
        std::os::unix::fs::symlink(root, root.join("src/again")).expect("link");
        assert_eq!(outcomes(root, root, true).len(), 1);
    }
}
