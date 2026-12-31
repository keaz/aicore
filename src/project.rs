use std::fs;
use std::path::Path;

use crate::language;
use crate::lexer::{self, TokenKind};
use crate::project_files::ProjectFile;
use crate::source_files::MAIN_FILES;

/// The main file of a new project.
const MAIN: &str = MAIN_FILES[0];

/// The files that `liyana` writes into a project and can write again. The program goes
/// to the current directory when `liyana build` has no `-o`.
const INIT_GITIGNORE: &str = "\
# Files that `liyana` can make again
.liyana/
.liyana-cache/
.liyana-checkpoints/
.liyana-sessions/

# The program of `liyana build` without `-o`
/main
/main.wasm
/main.o
/libmain.a
";

const INIT_MAIN: &str = r#"import std.io;

fn maybe_even(x: Int) -> Option[Int] {
    if x % 2 == 0 {
        Some(x)
    } else {
        None
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let v = maybe_even(10);
    let out = match v {
        Some(n) => n,
        None => 0,
    };
    print_int(out);
    0
}
"#;

pub struct InitProject {
    pub package: String,
    /// The name of the directory, when it is not a valid name for a package.
    pub changed_from: Option<String>,
}

pub enum InitResult {
    Created(InitProject),
    /// `path` has these files of a project already. Nothing is changed.
    Exists(Vec<&'static str>),
}

/// Creates a project in `path`. The package has the name of the directory.
pub fn init_project(path: &Path) -> anyhow::Result<InitResult> {
    // A link to a file that does not exist counts too: a write would create that file.
    let manifests = ProjectFile::Manifest.names();
    let [manifest, _] = manifests;
    let existing: Vec<&str> = manifests
        .into_iter()
        .chain(MAIN_FILES)
        .filter(|file| fs::symlink_metadata(path.join(file)).is_ok())
        .collect();
    if !existing.is_empty() {
        return Ok(InitResult::Exists(existing));
    }

    for dir in ["src", "examples", "docs", "tests"] {
        fs::create_dir_all(path.join(dir))?;
    }

    let directory = fs::canonicalize(path)?
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let package = package_name(&directory);
    fs::write(
        path.join(manifest),
        language::new_manifest(&package, MAIN, language::AIC),
    )?;
    fs::write(
        path.join(MAIN),
        format!("module {package}.main;\n\n{INIT_MAIN}"),
    )?;
    let rules = path.join(".gitignore");
    if !rules.exists() {
        fs::write(rules, INIT_GITIGNORE)?;
    }

    Ok(InitResult::Created(InitProject {
        changed_from: (package != directory).then_some(directory),
        package,
    }))
}

/// A valid name for a package and the first part of its modules: `directory` itself
/// when it is one, else the nearest name that is.
fn package_name(directory: &str) -> String {
    if is_package_name(directory) {
        return directory.to_string();
    }
    let words: Vec<&str> = directory
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
        .collect();
    let name = words.join("_");
    if is_package_name(&name) {
        return name;
    }
    // Nothing is left, or a digit comes first, or the language uses the word.
    if name.trim_matches('_').is_empty() {
        "app".to_string()
    } else {
        format!("app_{name}")
    }
}

fn is_package_name(name: &str) -> bool {
    let (tokens, diagnostics) = lexer::lex(name, "");
    let is_one_name = matches!(
        tokens.first().map(|token| &token.kind),
        Some(TokenKind::Ident(ident)) if ident == name
    );
    is_one_name && diagnostics.is_empty() && name != "std" && !name.trim_matches('_').is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_name_is_a_valid_name_for_a_module() {
        for (directory, package) in [
            ("my_calc", "my_calc"),
            ("MyCalc2", "MyCalc2"),
            ("my-calc", "my_calc"),
            ("my calc (new).d", "my_calc_new_d"),
            ("caf\u{e9}", "caf"),
            ("2048", "app_2048"),
            ("match", "app_match"),
            ("std", "app_std"),
            ("-", "app"),
            ("__", "app"),
            ("", "app"),
            ("\u{65e5}\u{672c}", "app"),
        ] {
            assert_eq!(package_name(directory), package, "{directory:?}");
            assert!(is_package_name(package), "{package}");
        }
    }
}
