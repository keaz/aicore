//! Checks the links of the pages that a reader opens first (REL-T12, #560).
//!
//! Each link to a file or folder of this repository has to lead to one that git
//! tracks, and the part after `#` has to be a heading of that page. Addresses of
//! other sites are not checked, so the test needs no network. `make docs-check`
//! runs it.
//!
//! The last tests compare what the pages say about the license and about reports
//! of security problems.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The pages with checked links, from the root of the repository. The files in
/// `changes/` have checked links too, because they become a part of `CHANGELOG.md`.
const PAGES: &[&str] = &[
    "README.md",
    "CHANGELOG.md",
    "CODE_OF_CONDUCT.md",
    "CONTRIBUTING.md",
    "COPYRIGHT.md",
    "SECURITY.md",
    "docs/architecture.md",
    "docs/archive/AICore_Analysis.md",
    "docs/contributing.md",
    "docs/index.md",
    "docs/local-machine-setup.md",
    "docs/roadmap.md",
    "docs/release/lts-policy.md",
    "docs/release/verify-download.md",
];

/// A smaller count in `README.md` means that the search for links broke.
const MIN_README_LINKS: usize = 50;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &str) -> String {
    fs::read_to_string(repo_root().join(path)).unwrap_or_else(|err| panic!("read {path}: {err}"))
}

/// The lines outside of code blocks, with their numbers and without `code`.
fn prose(markdown: &str) -> Vec<(usize, String)> {
    let mut fence: Option<&str> = None;
    let mut lines = Vec::new();
    for (index, line) in markdown.lines().enumerate() {
        let start = line.trim_start();
        let marker = ["```", "~~~"]
            .into_iter()
            .find(|marker| start.starts_with(marker));
        match (fence, marker) {
            (None, Some(marker)) => fence = Some(marker),
            (Some(open), Some(marker)) if open == marker => fence = None,
            (None, None) => lines.push((index + 1, without_code(line))),
            _ => {}
        }
    }
    lines
}

/// Takes the text between backticks out of a line. A backtick without a partner stays.
fn without_code(line: &str) -> String {
    let parts: Vec<&str> = line.split('`').collect();
    if parts.len() % 2 == 0 {
        return line.to_string();
    }
    parts.into_iter().step_by(2).collect()
}

/// The targets of `[text](target)` with the line of each.
fn links(markdown: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for (number, line) in prose(markdown) {
        let mut rest = line.as_str();
        while let Some(start) = rest.find("](") {
            rest = &rest[start + 2..];
            let Some(end) = rest.find(')') else { break };
            // `[text](target "title")`
            let target = rest[..end].split_whitespace().next().unwrap_or("");
            found.push((number, target.to_string()));
            rest = &rest[end..];
        }
    }
    found
}

/// The names that GitHub gives to the headings of a page.
fn anchors(markdown: &str) -> BTreeSet<String> {
    let mut used = BTreeMap::<String, usize>::new();
    let mut names = BTreeSet::new();
    let mut fenced = false;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        let level = line.len() - line.trim_start_matches('#').len();
        if fenced || level == 0 || level > 6 || !line[level..].starts_with(' ') {
            continue;
        }
        // A link in a heading counts with its text only.
        let mut heading = line[level..].trim().to_string();
        while let Some(middle) = heading.find("](") {
            let Some(end) = heading[middle..].find(')') else {
                break;
            };
            heading.replace_range(middle..middle + end + 1, "");
        }
        let name: String = heading
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
            .map(|c| if c == ' ' { '-' } else { c })
            .collect();
        let count = used.entry(name.clone()).or_insert(0);
        names.insert(if *count == 0 {
            name
        } else {
            format!("{name}-{count}")
        });
        *count += 1;
    }
    names
}

/// The path of a link, from the root of the repository, or `None` when it leaves it.
fn resolve(page: &str, target: &str) -> Option<String> {
    let mut parts: Vec<&str> = page.split('/').collect();
    parts.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    Some(parts.join("/"))
}

/// One message for each link of `markdown` that leads nowhere. `files` has the
/// tracked files, and `text_of` gives the text of one of them.
fn broken_links(
    page: &str,
    markdown: &str,
    files: &BTreeSet<String>,
    text_of: impl Fn(&str) -> String,
) -> Vec<String> {
    let mut broken = Vec::new();
    for (line, target) in links(markdown) {
        if ["https://", "http://", "mailto:"]
            .iter()
            .any(|scheme| target.starts_with(scheme))
        {
            continue;
        }
        let (path, anchor) = match target.split_once('#') {
            Some((path, anchor)) => (path, Some(anchor)),
            None => (target.as_str(), None),
        };
        let path = if path.is_empty() {
            Some(page.to_string())
        } else {
            resolve(page, path)
        };
        let known = path.as_ref().is_some_and(|path| {
            files.contains(path)
                || files
                    .iter()
                    .any(|file| file.starts_with(&format!("{path}/")))
        });
        if target.is_empty() || !known {
            broken.push(format!("{page}:{line}: `{target}` is no file of git"));
            continue;
        }
        let path = path.unwrap_or_default();
        if let Some(anchor) = anchor {
            if !path.ends_with(".md") || !anchors(&text_of(&path)).contains(anchor) {
                broken.push(format!("{page}:{line}: `{target}` has no such heading"));
            }
        }
    }
    broken
}

/// The files that git tracks. Outside of a git checkout there is nothing to check.
fn tracked_files() -> Option<BTreeSet<String>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root())
        .args(["ls-files", "-z"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let names = String::from_utf8(output.stdout).expect("names of files are UTF-8");
    Some(names.split_terminator('\0').map(str::to_string).collect())
}

#[test]
fn links_of_the_first_pages_lead_to_files_and_headings() {
    let Some(files) = tracked_files() else {
        return;
    };
    let mut broken = Vec::new();
    let changes = files
        .iter()
        .map(String::as_str)
        .filter(|file| file.starts_with("changes/") && repo_root().join(file).is_file());
    for page in PAGES.iter().copied().chain(changes) {
        broken.extend(broken_links(page, &read(page), &files, read));
    }
    assert!(broken.is_empty(), "broken links:\n{}", broken.join("\n"));

    let count = links(&read("README.md")).len();
    assert!(
        count >= MIN_README_LINKS,
        "found only {count} links in README.md"
    );
}

#[test]
fn a_broken_link_is_reported_with_its_line() {
    let files = ["docs/a.md", "docs/b/c.md", "LICENSE-MIT"].map(str::to_string);
    let files = BTreeSet::from(files);
    let text_of = |path: &str| {
        assert_eq!(path, "docs/a.md");
        "# One `two`: three\n## Same\n## Same\n```\n# no heading\n```\n".to_string()
    };
    let page = "\
[good](a.md) [folder](b) [up](../LICENSE-MIT) [web](https://example.com/x)
[heading](a.md#one-two-three) [second](a.md#same-1)
[license](../LICENSE) [heading](a.md#four)
```text
[code](nowhere.md)
```
`[code](nowhere.md)` [outside](../../x.md) [comment](a.md#no-heading)
";
    assert_eq!(
        broken_links("docs/page.md", page, &files, text_of),
        [
            "docs/page.md:3: `../LICENSE` is no file of git",
            "docs/page.md:3: `a.md#four` has no such heading",
            "docs/page.md:7: `../../x.md` is no file of git",
            "docs/page.md:7: `a.md#no-heading` has no such heading",
        ]
    );
}

#[test]
fn all_places_name_the_same_license() {
    const LICENSE: &str = "MIT OR Apache-2.0";
    assert!(
        read("Cargo.toml").contains(&format!("license = \"{LICENSE}\"")),
        "Cargo.toml"
    );
    for package in [
        "tools/vscode-aic/package.json",
        "tools/vscode-aic/package-lock.json",
    ] {
        let json: serde_json::Value = serde_json::from_str(&read(package)).expect("package JSON");
        let own = json.pointer("/packages/").unwrap_or(&json);
        assert_eq!(own["license"], LICENSE, "{package}");
    }
    for page in ["README.md", "COPYRIGHT.md"] {
        let text = read(page);
        assert!(text.contains(LICENSE), "{page} does not name the license");
        for file in ["(LICENSE-MIT)", "(LICENSE-APACHE)"] {
            assert!(text.contains(file), "{page} has no link to {file}");
        }
    }
    assert!(read("LICENSE-MIT").starts_with("MIT License\n"));
    let apache = read("LICENSE-APACHE");
    assert!(apache.contains("Apache License") && apache.contains("Version 2.0, January 2004"));
}

#[test]
fn a_security_problem_is_reported_in_private_and_without_an_address() {
    let page = read("SECURITY.md");
    assert!(page.contains("https://github.com/keaz/aicore/security/advisories/new"));
    assert!(
        !page.contains('@') && !page.contains("mailto:"),
        "SECURITY.md has a private address"
    );
    assert!(Path::new(&repo_root().join("docs/security-threat-model.md")).is_file());
}
