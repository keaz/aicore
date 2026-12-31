//! The settings in the environment, such as `LIYANA_STD_ROOT`.
//!
//! Each one also has its name from before the language was called Liyana, `AIC_STD_ROOT`,
//! which works until version 1.0: see `docs/compatibility-migration-policy.md`. When both are
//! set, the new name counts, also when its value is empty. The C runtime has the same rule in
//! `aic_rt_setting`.

use std::env::{self, VarError};
use std::ffi::{OsStr, OsString};
use std::process::Command;

const PREFIX: &str = "LIYANA_";
const OLD_PREFIX: &str = "AIC_";

/// The two names of the setting `name`, which can be each of them. The present one is first.
pub fn names_of(name: &str) -> [String; 2] {
    let rest = name.strip_prefix(PREFIX);
    let rest = rest.or_else(|| name.strip_prefix(OLD_PREFIX));
    let rest = rest.unwrap_or(name);
    [PREFIX, OLD_PREFIX].map(|prefix| format!("{prefix}{rest}"))
}

/// The value of the setting `name`, `LIYANA_STD_ROOT`.
pub fn var_os(name: &str) -> Option<OsString> {
    names_of(name).into_iter().find_map(env::var_os)
}

/// The same for a value that has to be UTF-8.
pub fn var(name: &str) -> Result<String, VarError> {
    let value = var_os(name).ok_or(VarError::NotPresent)?;
    value.into_string().map_err(VarError::NotUnicode)
}

/// The value of a variable whose name is in a file of the user. The name of a setting stands for
/// both of its names, and the one that the file has counts first.
pub fn var_named_in_file(name: &str) -> Result<String, VarError> {
    let is_setting = name.starts_with(PREFIX) || name.starts_with(OLD_PREFIX);
    match env::var(name) {
        Err(VarError::NotPresent) if is_setting => var(name),
        value => value,
    }
}

/// The name for a message about the value: the one that the user has set, or the present one.
pub fn name_in_use(name: &str) -> String {
    let [present, old] = names_of(name);
    if env::var_os(&present).is_none() && env::var_os(&old).is_some() {
        old
    } else {
        present
    }
}

/// Sets both names for the program that `command` starts. It can be one that reads only the
/// old name.
pub fn give(command: &mut Command, name: &str, value: impl AsRef<OsStr>) {
    for name in names_of(name) {
        command.env(name, &value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_setting_has_a_name_from_before() {
        let names = names_of("LIYANA_RT_LIMIT_FS_FILES");
        assert_eq!(names, ["LIYANA_RT_LIMIT_FS_FILES", "AIC_RT_LIMIT_FS_FILES"]);
        assert_eq!(names_of("AIC_RT_LIMIT_FS_FILES"), names);
    }

    #[test]
    fn a_program_gets_both_names() {
        let mut command = Command::new("program");
        give(&mut command, "LIYANA_TEST_SEED", "7");
        let given: Vec<_> = command.get_envs().collect();
        let seven = Some(OsStr::new("7"));
        assert_eq!(
            given,
            [
                (OsStr::new("AIC_TEST_SEED"), seven),
                (OsStr::new("LIYANA_TEST_SEED"), seven)
            ]
        );
    }
}
