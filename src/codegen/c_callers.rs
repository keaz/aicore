//! Which functions of a program its own C code calls.
//!
//! The `[native]` table of a project adds C code to an executable. When that code calls
//! a function of the program, only the linker sees it. So the compiler looks for the
//! names of the functions in the files that it gives to the linker.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

use super::reach::exported;
use super::{mangle, LinkOptions};

impl LinkOptions {
    /// The object files, C files and libraries of the program.
    fn files_with_c_code(&self) -> impl Iterator<Item = PathBuf> + '_ {
        let libraries = libraries(self, &["a", "so", "dylib"]);
        self.objects.iter().cloned().chain(libraries)
    }

    /// Another text when a file with C code of the program has changed.
    pub(crate) fn checksum_of_c_code(&self) -> String {
        let mut hasher = Sha256::new();
        for path in self.files_with_c_code() {
            let content = fs::read(&path).map(Sha256::digest);
            hasher.update(format!("{}={:?}\n", path.display(), content.ok()));
        }
        format!("{:x}", hasher.finalize())
    }
}

/// The names in the C code of a program that start like those of its functions.
/// Something else can follow a name without a gap.
pub(crate) struct CCode {
    names: BTreeSet<Vec<u8>>,
}

impl CCode {
    pub(crate) fn of(link: &LinkOptions) -> Self {
        Self::in_files(link.files_with_c_code())
    }

    fn in_files(paths: impl Iterator<Item = PathBuf>) -> Self {
        let prefix = mangle("").into_bytes();
        let mut names = BTreeSet::new();
        // The linker reports a file that is missing.
        for file in paths.filter_map(|path| fs::read(path).ok()) {
            for (start, bytes) in file.windows(prefix.len()).enumerate() {
                if bytes == prefix {
                    let is_in_name = |byte: &&u8| byte.is_ascii_alphanumeric() || **byte == b'_';
                    let name = file[start..].iter().take_while(is_in_name);
                    names.insert(name.copied().collect());
                }
            }
        }
        Self { names }
    }

    /// Whether the code can call `function`. The name can be a part of a longer one,
    /// which costs the program a function and breaks nothing.
    pub(crate) fn calls(&self, function: &str) -> bool {
        self.has(&mangle(function))
    }

    /// Whether the code can call a function of the C runtime.
    pub(super) fn calls_runtime(&self) -> bool {
        self.has("aic_rt_")
    }

    fn has(&self, name: &str) -> bool {
        let mut names = self.names.iter();
        names.any(|found| found.starts_with(name.as_bytes()))
    }
}

/// The libraries in the folders of the project. The others come with the system and
/// know no function of the program.
fn libraries<'a>(
    link: &'a LinkOptions,
    extensions: &'a [&str],
) -> impl Iterator<Item = PathBuf> + 'a {
    link.search_paths.iter().flat_map(move |folder| {
        link.libs.iter().flat_map(move |name| {
            let files = extensions.iter();
            files.map(move |extension| folder.join(format!("lib{name}.{extension}")))
        })
    })
}

/// The linker for macOS leaves out a function that only a shared library calls. These
/// flags keep it.
pub(super) fn flags_for_shared_libraries(llvm_ir: &str, link: &LinkOptions) -> Vec<String> {
    let code = CCode::in_files(libraries(link, &["dylib"]));
    if code.names.is_empty() {
        return Vec::new();
    }
    let mut names = exported(llvm_ir);
    names.retain(|name| code.has(name));
    let flags = names.iter().map(|name| format!("-Wl,-u,_{name}"));
    flags.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_in_objects_and_libraries_of_the_project_count() {
        let folder = tempfile::tempdir().expect("folder");
        let object = folder.path().join("events.o");
        fs::write(&object, b"\0_aic_on_event\0_printf\0").expect("write object");
        fs::write(folder.path().join("libshapes.so"), b"\0aic_area\0").expect("write library");
        fs::write(folder.path().join("libother.a"), b"\0aic_other\0").expect("write library");
        let code = CCode::of(&LinkOptions {
            search_paths: vec![folder.path().to_path_buf()],
            libs: vec!["shapes".to_string(), "m".to_string()],
            objects: vec![object, folder.path().join("missing.o")],
        });
        for (function, expected) in [
            ("on_event", true),
            ("area", true),
            ("other", false),
            ("printf", false),
        ] {
            assert_eq!(code.calls(function), expected, "{function}");
        }
        assert!(!CCode::of(&LinkOptions::default()).calls("area"));
        assert!(!code.calls_runtime());
        fs::write(folder.path().join("libshapes.a"), b"\0_aic_rt_heap_alloc\0").expect("write");
        assert!(CCode::of(&LinkOptions {
            search_paths: vec![folder.path().to_path_buf()],
            libs: vec!["shapes".to_string()],
            objects: Vec::new(),
        })
        .calls_runtime());
    }

    #[test]
    fn a_flag_keeps_each_function_that_a_shared_library_calls() {
        let folder = tempfile::tempdir().expect("folder");
        fs::write(folder.path().join("libevents.dylib"), b"\0_aic_on_event\0").expect("write");
        let link = LinkOptions {
            search_paths: vec![folder.path().to_path_buf()],
            libs: vec!["events".to_string()],
            ..LinkOptions::default()
        };
        let text = "; exported\ndefine i64 @aic_on_event() {\n}\n; exported\ndefine i64 @aic_area() {\n}\ndefine internal i64 @aic_main() {\n}\n";
        let flags = flags_for_shared_libraries(text, &link);
        assert_eq!(flags, ["-Wl,-u,_aic_on_event"]);
        assert!(flags_for_shared_libraries(text, &LinkOptions::default()).is_empty());
    }
}
