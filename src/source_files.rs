//! The names of source files.
//!
//! A source ends in `.liy`. The ending `.aic`, from before the language had the name Liyana,
//! works until version 1.0: see `docs/compatibility-migration-policy.md`. Each search for
//! sources asks here, so no command leaves out a file that another one uses. `src/build.rs` has
//! this file too, so it uses nothing else of the compiler.

use std::path::{Path, PathBuf};

/// The endings without the point, the present one first.
pub const ENDINGS: [&str; 2] = ["liy", "aic"];

/// The file of a program whose manifest has no `main`, the present name first.
pub const MAIN_FILES: [&str; 2] = ["src/main.liy", "src/main.aic"];

/// The name in [`MAIN_FILES`] for a folder that has none of them. A lock file from before the
/// new ending has it for a package without a program.
const MISSING_MAIN_FILE: &str = MAIN_FILES[1];

/// Whether the name says that the file is a source.
pub fn is_source(path: &Path) -> bool {
    let ending = path.extension();
    ending.is_some_and(|ending| ENDINGS.iter().any(|known| ending == *known))
}

/// The name of a file without its ending: `io` for `io.liy`.
pub fn without_ending(file: &str) -> &str {
    file.rsplit_once('.').map_or(file, |(name, _)| name)
}

/// The names of the file `stem` with each ending: `app/math.liy` and `app/math.aic` for
/// `app/math`.
pub fn names_of(stem: &str) -> [String; 2] {
    ENDINGS.map(|ending| format!("{stem}.{ending}"))
}

/// The file `stem` with the ending of the source `file`, or with the present one when `file` is
/// no source.
pub fn with_ending_of(file: &Path, stem: &str) -> String {
    let ending = file.extension().filter(|_| is_source(file));
    let ending = ending.and_then(|ending| ending.to_str());
    format!("{stem}.{}", ending.unwrap_or(ENDINGS[0]))
}

/// The name of `file` that its module gives it, with the ending that it has: `std/map.liy`
/// for `std.map`. It does not depend on the folder that the file is in.
pub fn name_of_module(module: &str, file: &Path) -> String {
    with_ending_of(file, &module.replace('.', "/"))
}

/// The path of the same file with the other ending. `None` when `path` is no source.
pub fn with_other_ending(path: &Path) -> Option<PathBuf> {
    let ending = path.extension()?;
    let place = ENDINGS.iter().position(|known| ending == *known)?;
    Some(path.with_extension(ENDINGS[1 - place]))
}

/// The path of the same source with the ending from before. For a number that is made from the
/// path and has to stay when the file gets its present name.
pub fn with_former_ending(path: &Path) -> PathBuf {
    match is_source(path) {
        true => path.with_extension(ENDINGS[1]),
        false => path.to_path_buf(),
    }
}

/// The name in [`MAIN_FILES`] of the file that `folder` has. A folder with both gets the
/// present one, and the load of the program reports an error.
pub fn main_file(folder: &Path, exists: impl Fn(&Path) -> bool) -> &'static str {
    let found = MAIN_FILES
        .into_iter()
        .find(|name| exists(&folder.join(name)));
    found.unwrap_or(MISSING_MAIN_FILE)
}

/// The file for a command that got no path: the main file of the working folder.
pub fn main_file_here() -> PathBuf {
    let found = MAIN_FILES.into_iter().find(|name| Path::new(name).exists());
    PathBuf::from(found.unwrap_or(MAIN_FILES[0]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_has_one_of_the_two_endings() {
        for name in [
            "a.liy",
            "a.aic",
            "src/app/math.liy",
            "a.b.aic",
            ".hidden.liy",
        ] {
            assert!(is_source(Path::new(name)), "{name}");
        }
        for name in [
            "a",
            "liy",
            ".liy",
            ".aic",
            "a.liyana",
            "a.LIY",
            "a.aic~",
            "a.liy.bak",
            "aic.toml",
            "a.rs",
        ] {
            assert!(!is_source(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn each_source_has_a_name_with_the_other_ending() {
        let other = |name: &str| with_other_ending(Path::new(name));
        assert_eq!(other("app/a.b.aic"), Some(PathBuf::from("app/a.b.liy")));
        assert_eq!(other("app/a.b.liy"), Some(PathBuf::from("app/a.b.aic")));
        assert_eq!(other("app/a.rs"), None);
        assert_eq!(other("app/.aic"), None);
        assert_eq!(names_of("app/a.b"), ["app/a.b.liy", "app/a.b.aic"]);
        for ending in ENDINGS {
            let file = format!("/home/x/std/map.{ending}");
            let name = name_of_module("std.map", Path::new(&file));
            assert_eq!(name, format!("std/map.{ending}"));
            let test = with_ending_of(Path::new(&file), "tests/a");
            assert_eq!(test, format!("tests/a.{ending}"));
        }
    }

    #[test]
    fn the_former_ending_is_only_for_sources() {
        for (path, expected) in [
            ("tests/math.liy", "tests/math.aic"),
            ("tests/math.aic", "tests/math.aic"),
            ("tests/math.txt", "tests/math.txt"),
            ("tests/liy", "tests/liy"),
        ] {
            assert_eq!(with_former_ending(Path::new(path)), Path::new(expected));
        }
    }

    #[test]
    fn the_main_file_is_the_one_that_is_there() {
        let folder = Path::new("shop");
        let with = |names: &'static [&'static str]| {
            main_file(folder, |path| {
                names.iter().any(|name| path == folder.join(name))
            })
        };
        assert_eq!(with(&["src/main.liy"]), "src/main.liy");
        assert_eq!(with(&["src/main.aic"]), "src/main.aic");
        assert_eq!(with(&["src/main.aic", "src/main.liy"]), "src/main.liy");
        assert_eq!(with(&[]), "src/main.aic");
    }
}
