//! The addresses, tags and commits that `liyana.toml` and `liyana.lock` can have.
//!
//! They come from other people: a package names the repositories of the packages that it
//! uses. So nothing that `git` could read as an option or as a command gets through here.

use std::path::Path;

/// What is wrong with a value, as the end of a sentence that begins with the value.
type Problem = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A folder of this computer.
    Folder,
    /// Over `https` or `ssh`.
    Network,
}

pub(crate) const FORMS: &str = "an address is `https://host/name`, `ssh://git@host/name`, `git@host:name` or the folder of a repository";

pub(crate) fn kind_of(address: &str) -> Result<Kind, Problem> {
    if address.is_empty() {
        return Err("is empty".into());
    }
    if address.contains(char::is_control) {
        return Err("has a control character".into());
    }
    if address.starts_with('-') {
        return Err("begins with `-`, so `git` would read it as an option".into());
    }
    let is_scheme = |text: &str| {
        let mut signs = text.chars();
        signs.all(|sign| sign.is_ascii_alphanumeric() || "+.-".contains(sign))
    };
    if let Some((transport, _)) = address.split_once("::") {
        if is_scheme(transport) {
            return Err(format!(
                "has the transport `{transport}::`, which can start another program"
            ));
        }
    }
    if let Some((scheme, rest)) = address.split_once("://") {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (user, host) = match authority.rsplit_once('@') {
            Some((user, host)) => (Some(user), host),
            None => (None, authority),
        };
        match (scheme, user) {
            ("https", Some(_)) => return Err(has_secret()),
            ("ssh", Some(user)) if user.contains(':') => return Err(has_secret()),
            ("https" | "ssh", _) => {}
            _ => {
                return Err(format!(
                "begins with `{scheme}://`, and `liyana` gets packages only over `https` and `ssh`"
            ))
            }
        }
        return check_server(user, host, path);
    }
    let before_path = address.split('/').next().unwrap_or_default();
    if let Some((server, _)) = before_path.split_once(':') {
        let (user, host) = match server.rsplit_once('@') {
            Some((user, host)) => (Some(user), host),
            None => (None, server),
        };
        return check_server(user, host, &address[server.len() + 1..]);
    }
    Ok(Kind::Folder)
}

fn has_secret() -> Problem {
    "has a user name or a password, which would be in the manifest and in the lockfile".into()
}

fn check_server(user: Option<&str>, host: &str, path: &str) -> Result<Kind, Problem> {
    let is_name = |name: &str| {
        let mut signs = name.chars();
        !name.starts_with('-')
            && signs.all(|sign| sign.is_alphanumeric() || "-._~%[]:".contains(sign))
    };
    if host.is_empty() || !is_name(host) || !user.is_none_or(is_name) {
        Err("has no valid name of a server".into())
    } else if path.is_empty() {
        Err("names a server and no repository".into())
    } else {
        Ok(Kind::Network)
    }
}

/// The rules of `git check-ref-format` for the name of a tag.
pub(crate) fn check_tag(tag: &str) -> Result<(), Problem> {
    let is_bad_part = |part: &str| {
        part.is_empty() || part.starts_with('.') || part.ends_with('.') || part.ends_with(".lock")
    };
    let is_bad_sign =
        |sign: char| sign.is_control() || sign.is_whitespace() || "~^:?*[\\{}\"'`$".contains(sign);
    if tag.starts_with('-')
        || tag.contains("..")
        || tag.contains(is_bad_sign)
        || tag.split('/').any(is_bad_part)
    {
        return Err("cannot be the name of a tag".into());
    }
    Ok(())
}

/// A commit has 40 digits, or 64 in a repository with SHA-256.
pub(crate) fn check_commit(commit: &str) -> Result<(), Problem> {
    let is_digit = |sign: char| matches!(sign, '0'..='9' | 'a'..='f');
    if matches!(commit.len(), 40 | 64) && commit.chars().all(is_digit) {
        Ok(())
    } else {
        Err("is no full commit, which has 40 digits".into())
    }
}

/// The folder `path` of the package in the folder `dir` of a repository, or `None` when it is
/// not in the repository. Both have `/`, and an empty one is the root.
pub(crate) fn folder_inside(dir: &str, path: &str) -> Option<String> {
    if Path::new(path).is_absolute() {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in dir.split('/').chain(path.split(['/', '\\'])) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_starts_no_command_and_is_no_option() {
        for address in [
            "https://example.com/http",
            "https://example.com:8443/a/http.git",
            "ssh://git@example.com:22/a/http",
            "git@example.com:a/http.git",
            "example.com:http",
        ] {
            assert_eq!(kind_of(address), Ok(Kind::Network), "{address}");
        }
        for address in ["../http", "/srv/git/http", "a b/c:d", "./a::b"] {
            assert_eq!(kind_of(address), Ok(Kind::Folder), "{address}");
        }
        for (address, reason) in [
            ("", "empty"),
            ("--upload-pack=touch x", "option"),
            ("-u", "option"),
            ("ext::sh -c touch% x", "`ext::`"),
            ("fd::3", "`fd::`"),
            ("a\nb", "control"),
            ("http://example.com/http", "`http://`"),
            ("git://example.com/http", "`git://`"),
            ("file:///srv/http", "`file://`"),
            ("https://name:secret@example.com/http", "password"),
            ("https://token@example.com/http", "password"),
            ("ssh://git:secret@example.com/http", "password"),
            ("ssh://-oProxyCommand=x/http", "server"),
            ("ssh://-oProxyCommand=x@example.com/http", "server"),
            ("git@-oProxyCommand=x:http", "server"),
            ("https:///http", "server"),
            ("https://example.com", "no repository"),
            ("git@example.com:", "no repository"),
        ] {
            let problem = kind_of(address).expect_err(address);
            assert!(problem.contains(reason), "{address}: {problem}");
        }
    }

    #[test]
    fn tags_and_commits_are_checked() {
        for tag in ["v0.1.0", "http/v1", "2026-12-26", "v1-rc+1"] {
            assert_eq!(check_tag(tag), Ok(()), "{tag}");
        }
        for tag in [
            "", "-d", "a b", "a..b", "a:b", "a^{}", "*", "a/", "/a", ".a", "a.lock", "$(x)",
        ] {
            assert!(check_tag(tag).is_err(), "{tag}");
        }
        assert_eq!(check_commit(&"a1".repeat(20)), Ok(()));
        assert_eq!(check_commit(&"0f".repeat(32)), Ok(()));
        for commit in ["", "a1b2c3d", "../../../../../../../../../../../../../x"] {
            assert!(check_commit(commit).is_err(), "{commit}");
        }
    }

    #[test]
    fn a_folder_stays_in_its_repository() {
        for (dir, path, folder) in [
            ("", "deps/util", Some("deps/util")),
            ("a/b", "../c", Some("a/c")),
            ("a", "./..", Some("")),
            ("", "..", None),
            ("a", "../../b", None),
            ("a", "/b", None),
        ] {
            assert_eq!(folder_inside(dir, path).as_deref(), folder, "{dir} {path}");
        }
    }
}
