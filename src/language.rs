//! The version of the language: `language = 1` in `[package]` of `liyana.toml`
//! (`docs/adr/0005-language-versions.md`).
//!
//! A new number comes only with a change that breaks programs, so today only 1 exists, and no
//! part of the compiler asks for the number of a package. The promise starts with version 1.0
//! of `liyana`. Until then, a package can have the key, and gets the rules of 1.0 for the
//! unstable parts of `std` (`crate::unstable`).

/// The newest version of the language that this compiler knows.
pub const NEWEST: u32 = 1;

/// This version of `liyana`.
pub(crate) const AIC: &str = env!("CARGO_PKG_VERSION");

/// Whether the version `aic` of the compiler gives the promise of version 1.0.
pub(crate) fn is_promised(aic: &str) -> bool {
    let major = aic.split('.').next().and_then(|major| major.parse().ok());
    major.is_some_and(|major: u32| major >= 1)
}

/// The text of the manifest that `liyana init` writes, in the version `aic` of the compiler.
pub(crate) fn new_manifest(package: &str, main: &str, aic: &str) -> String {
    let language = match is_promised(aic) {
        true => format!("language = {NEWEST}\n"),
        false => String::new(),
    };
    format!("[package]\nname = \"{package}\"\n{language}main = \"{main}\"\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_promise_starts_with_version_1_0() {
        for (aic, promised) in [
            ("0.1.0", false),
            ("0.12.3", false),
            ("1.0.0-rc.1", true),
            ("1.0.0", true),
            ("12.3.4", true),
        ] {
            assert_eq!(is_promised(aic), promised, "{aic}");
        }
    }

    #[test]
    fn a_new_package_has_the_newest_language_from_1_0() {
        let old = "[package]\nname = \"demo\"\nmain = \"src/main.liy\"\n";
        assert_eq!(new_manifest("demo", "src/main.liy", "0.9.0"), old);
        assert_eq!(
            new_manifest("demo", "src/main.liy", "1.0.0"),
            "[package]\nname = \"demo\"\nlanguage = 1\nmain = \"src/main.liy\"\n"
        );
    }
}
