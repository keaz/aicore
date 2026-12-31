//! The text of `liyana.toml` and `liyana.workspace.toml`.
//!
//! Both are TOML with one value on each line; only a list can have several. A key or a section that `liyana` does
//! not know is a warning, because `liyana` works without it. Each other line that
//! `liyana` cannot use is an error: without its value the program can be another one.

use std::path::Path;

use super::{DependencyPlace, Manifest, ManifestDependency, NativeLinkConfig, WorkspaceManifest};
use crate::diagnostics::{Confidence, Diagnostic, SuggestedFix};
use crate::language;
use crate::metrics::MetricsThresholds;
use crate::package_git::address::{check_commit, check_tag, kind_of, FORMS};
use crate::package_git::{GitSource, Wanted};
use crate::package_registry::{SemVer, VersionReq};
use crate::panic_setting::PanicSetting;
use crate::span::Span;
use crate::suggest::closest_name;

/// The sections of a manifest with their keys. `[dependencies]` has the names of
/// packages as keys.
const SECTIONS: [(&str, &[&str]); 5] = [
    (
        "package",
        &[
            "name", "version", "main", "liyana", "aic", "language", "unstable",
        ],
    ),
    ("dependencies", &[]),
    ("checks", &["panic"]),
    ("native", &["libs", "search_paths", "objects"]),
    (
        "metrics",
        &[
            "max_cyclomatic",
            "max_cognitive",
            "max_lines",
            "max_params",
            "max_nesting_depth",
        ],
    ),
];

/// The keys for the version of `liyana` that a package needs, the present one first.
pub(crate) const TOOL_KEYS: [&str; 2] = ["liyana", "aic"];

const DEPENDENCY_KEYS: [&str; 6] = [
    "path",
    "git",
    "tag",
    "rev",
    "resolved_version",
    "source_provenance",
];

/// A part of a manifest without the white space around it.
#[derive(Clone, Copy)]
pub(crate) struct Text<'a> {
    pub text: &'a str,
    pub start: usize,
}

pub(crate) enum Line<'a> {
    /// `[name]`
    Section(Text<'a>),
    /// `key = value`
    Value(Text<'a>, Text<'a>),
    Other(Text<'a>),
}

impl<'a> Text<'a> {
    fn new(text: &'a str, start: usize) -> Self {
        let start = start + text.len() - text.trim_start().len();
        Self {
            text: text.trim(),
            start,
        }
    }

    pub fn end(self) -> usize {
        self.start + self.text.len()
    }

    fn span(self) -> Span {
        Span::new(self.start, self.end())
    }

    /// The two parts around the first `separator` that is in no string and no comment.
    fn split_once(self, separator: char) -> Option<(Self, Self)> {
        let (at, _) = code(self.text).find(|&(_, c)| c == separator)?;
        let after = at + separator.len_utf8();
        Some((
            Self::new(&self.text[..at], self.start),
            Self::new(&self.text[after..], self.start + after),
        ))
    }

    /// The parts between commas, without the empty ones.
    fn items(self) -> Vec<Self> {
        let mut items = Vec::new();
        let mut rest = Some(self);
        while let Some(text) = rest {
            let (item, after) = match text.split_once(',') {
                Some((item, after)) => (item, Some(after)),
                None => (text, None),
            };
            let item = item.without_comments();
            if !item.text.is_empty() {
                items.push(item);
            }
            rest = after;
        }
        items
    }

    /// An item of a list on several lines can have comments before it and after it.
    fn without_comments(mut self) -> Self {
        while self.text.starts_with('#') {
            let end = self.text.find('\n').unwrap_or(self.text.len());
            self = Self::new(&self.text[end..], self.start + end);
        }
        self.split_once('#').map_or(self, |(code, _)| code)
    }

    fn between(self, open: char, close: char) -> Option<Self> {
        let inner = self.text.strip_prefix(open)?.strip_suffix(close)?;
        Some(Self::new(inner, self.start + open.len_utf8()))
    }

    /// The name of a key, which can be in quotes.
    pub fn key(self) -> &'a str {
        self.between('"', '"').map_or(self.text, |name| name.text)
    }
}

/// The characters of `text` that are in no string and no comment. A string begins with its
/// first `"`, and a comment with its `#`.
fn code(text: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    let (mut in_string, mut in_comment) = (false, false);
    text.char_indices().filter(move |&(_, c)| {
        let is_code = !in_string && !in_comment;
        if c == '\n' {
            (in_string, in_comment) = (false, false);
        } else if !in_comment {
            in_string ^= c == '"';
            in_comment = c == '#' && !in_string;
        }
        is_code
    })
}

/// The lines of a manifest that are not empty, without their comments. A list is one line.
pub(crate) fn lines(text: &str) -> impl Iterator<Item = Line<'_>> {
    let mut start = 0;
    std::iter::from_fn(move || loop {
        let raw = text[start..].split_inclusive('\n').next()?;
        let line = Text::new(raw, start).without_comments();
        start += raw.len();
        if line.text.is_empty() {
            continue;
        }
        if let Some(name) = line.between('[', ']') {
            return Some(Line::Section(name));
        }
        let Some((key, mut value)) = line.split_once('=') else {
            return Some(Line::Other(line));
        };
        let end = end_of_list(&text[value.start..]).map_or(0, |end| value.start + end);
        if end > start {
            let last = text[end..].split_inclusive('\n').next().unwrap_or_default();
            start = end + last.len();
            let last = Text::new(last, end).without_comments();
            let end = if last.text.is_empty() {
                end
            } else {
                last.end()
            };
            value = Text::new(&text[value.start..end], value.start);
        }
        return Some(Line::Value(key, value));
    })
}

/// The place after the list with which `text` begins.
fn end_of_list(text: &str) -> Option<usize> {
    let mut depth = 0;
    let brackets = code(text).take_while(|&(at, c)| at > 0 || c == '[');
    for (at, c) in brackets {
        match c {
            '[' => depth += 1,
            ']' if depth == 1 => return Some(at + 1),
            ']' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// The first value of `key` in `section`.
pub(crate) fn value_of<'a>(text: &'a str, section: &str, key: &str) -> Option<Text<'a>> {
    let mut is_in_section = false;
    lines(text).find_map(|line| match line {
        Line::Section(name) => {
            is_in_section = name.text == section;
            None
        }
        Line::Value(name, value) if is_in_section && name.key() == key => Some(value),
        _ => None,
    })
}

/// If `place` is an address and not a folder.
pub(crate) fn is_address(place: &str) -> bool {
    place.contains("://") || place.starts_with("git@")
}

fn in_repository(name: &str, address: &str) -> String {
    format!("write `{name} = {{ git = \"{address}\", tag = \"v0.1.0\" }}` for a package in a git repository")
}

/// Parses a manifest; diagnostics print `shown` for its path.
pub(super) fn parse_manifest(text: &str, path: &Path, shown: &str) -> Result<Manifest, Diagnostic> {
    parse_manifest_for(language::AIC, text, path, shown)
}

/// Parses a manifest with the rules of the version `aic` of the compiler for `language`.
fn parse_manifest_for(
    aic: &str,
    text: &str,
    path: &Path,
    shown: &str,
) -> Result<Manifest, Diagnostic> {
    let mut reader = Reader {
        file: shown,
        warnings: Vec::new(),
    };
    // A manifest for another version can have more that this one cannot read.
    let versions = TOOL_KEYS.map(|key| value_of(text, "package", key));
    if let [Some(_), Some(old)] = versions {
        return Err(reader.error(
            old,
            "`liyana` and `aic` in `[package]` are two names for one version",
            "remove the line with `aic`: `liyana` is the present name",
        ));
    }
    for (key, needed) in TOOL_KEYS.into_iter().zip(versions) {
        if let Some(needed) = needed {
            reader.check_version(key, needed)?;
        }
    }
    let folder = path.parent().and_then(|folder| folder.file_name());
    let folder = folder.and_then(|name| name.to_str()).unwrap_or("package");
    let language = match value_of(text, "package", "language") {
        Some(number) => {
            let name = value_of(text, "package", "name").map_or(folder, Text::key);
            Some(reader.language(number, name, aic)?)
        }
        None => {
            if language::is_promised(aic) {
                reader.warn_without_language(text);
            }
            None
        }
    };

    let mut section = "";
    let mut package_name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut main: Option<String> = None;
    let mut dependencies = Vec::new();
    let mut native = NativeLinkConfig::default();
    let mut metrics = MetricsThresholds::default();
    let mut unstable = Vec::new();
    let mut panic = None;

    for line in lines(text) {
        let (key, value) =
            match line {
                Line::Section(name) => {
                    section = name.text;
                    if keys_of(section).is_none() {
                        reader.unknown_section(name);
                    }
                    continue;
                }
                // The lines of an unknown section have the one warning of its name.
                _ if !section.is_empty() && keys_of(section).is_none() => continue,
                Line::Value(key, value) => (key, value),
                Line::Other(line) => return Err(reader.error(
                    line,
                    format!("`{}` is no line of a manifest", line.text),
                    "write a value as `key = value` on one line, or a list on several, and a section as `[package]`",
                )),
            };
        match (section, key.key()) {
            ("package", "name") => package_name = Some(reader.string(value)?),
            ("package", "main") => main = Some(reader.string(value)?),
            ("package", "version") => version = Some(reader.string(value)?),
            ("package", "liyana" | "aic" | "language") => {}
            ("package", "unstable") => unstable = reader.strings_with_places(value)?,
            ("dependencies", name) => dependencies.push(reader.dependency(name, value)?),
            ("checks", "panic") => panic = Some((reader.panic_setting(value)?, value.span())),
            ("native", "libs") => native.libs = reader.strings(value)?,
            ("native", "search" | "search_paths") => native.search_paths = reader.strings(value)?,
            ("native", "objects") => native.objects = reader.strings(value)?,
            ("metrics", "max_cyclomatic") => metrics.max_cyclomatic = Some(reader.number(value)?),
            ("metrics", "max_cognitive") => metrics.max_cognitive = Some(reader.number(value)?),
            ("metrics", "max_lines") => metrics.max_lines = Some(reader.number(value)?),
            ("metrics", "max_params") => metrics.max_params = Some(reader.number(value)?),
            ("metrics", "max_nesting_depth") => {
                metrics.max_nesting_depth = Some(reader.number(value)?)
            }
            _ => reader.unknown_key(section, key),
        }
    }

    dependencies.sort();
    native.libs.sort();
    native.libs.dedup();
    native.search_paths.sort();
    native.search_paths.dedup();
    native.objects.sort();
    native.objects.dedup();

    Ok(Manifest {
        package_name: package_name.unwrap_or_else(|| folder.to_string()),
        version,
        main,
        dependencies,
        native,
        metrics,
        language,
        unstable,
        panic,
        warnings: reader.warnings,
    })
}

/// Parses the file of a workspace; diagnostics print `shown` for its path.
pub(super) fn parse_workspace_manifest(
    text: &str,
    shown: &str,
) -> Result<WorkspaceManifest, Diagnostic> {
    let reader = Reader {
        file: shown,
        warnings: Vec::new(),
    };
    let mut members = match value_of(text, "workspace", "members") {
        Some(value) => reader.strings(value)?,
        None => Vec::new(),
    };
    members.sort();
    members.dedup();
    Ok(WorkspaceManifest { members })
}

fn keys_of(section: &str) -> Option<&'static [&'static str]> {
    SECTIONS
        .iter()
        .find(|(name, _)| *name == section)
        .map(|(_, keys)| *keys)
}

struct Reader<'f> {
    file: &'f str,
    warnings: Vec<Diagnostic>,
}

impl Reader<'_> {
    fn error(&self, at: Text, message: impl Into<String>, help: impl Into<String>) -> Diagnostic {
        Diagnostic::error("E2128", message, self.file, at.span()).with_help(help)
    }

    fn string(&self, value: Text) -> Result<String, Diagnostic> {
        let string = value.text.strip_prefix('"');
        match string.and_then(|string| string.strip_suffix('"')) {
            Some(string) if !string.contains('"') => Ok(string.to_string()),
            _ => Err(self.error(
                value,
                format!("expected a string in quotes, found `{}`", value.text),
                "write the value as `\"value\"`",
            )),
        }
    }

    fn panic_setting(&self, value: Text) -> Result<PanicSetting, Diagnostic> {
        let name = self.string(value)?;
        PanicSetting::of_name(&name).ok_or_else(|| {
            self.error(
                value,
                format!("`{name}` is no value of `panic`"),
                "write `\"deny\"` for an error at each place that can stop the program, or \
                 `\"warn\"` for a warning; without the key there is neither",
            )
        })
    }

    fn strings(&self, value: Text) -> Result<Vec<String>, Diagnostic> {
        let strings = self.strings_with_places(value)?;
        Ok(strings.into_iter().map(|(string, _)| string).collect())
    }

    fn strings_with_places(&self, value: Text) -> Result<Vec<(String, Span)>, Diagnostic> {
        let Some(list) = value.between('[', ']') else {
            return Err(self.error(
                value,
                format!("expected a list of strings, found `{}`", value.text),
                "a list is `[\"foo\", \"bar\"]`, on one line or on several",
            ));
        };
        list.items()
            .into_iter()
            .map(|item| Ok((self.string(item)?, item.span())))
            .collect()
    }

    fn number(&self, value: Text) -> Result<u32, Diagnostic> {
        value.text.parse::<u32>().map_err(|_| {
            self.error(
                value,
                format!("expected a number, found `{}`", value.text),
                format!("write a whole number from 0 to {}", u32::MAX),
            )
        })
    }

    fn check_version(&self, key: &str, value: Text) -> Result<(), Diagnostic> {
        let needed = self.string(value)?;
        let requirement = VersionReq::parse(&needed).map_err(|message| {
            self.error(
                value,
                message,
                format!("a version has three numbers: write `{key} = \">=0.1.0\"`, or `{key} = \">=0.1.0,<0.3.0\"`"),
            )
        })?;
        let this = env!("CARGO_PKG_VERSION");
        let fits = this
            .split(['-', '+'])
            .next()
            .and_then(|version| SemVer::parse(version).ok())
            .is_some_and(|version| requirement.matches(version));
        if fits {
            return Ok(());
        }
        Err(Diagnostic::error(
            "E2130",
            format!("this package needs `liyana` in version `{needed}`, and this is `liyana` {this}"),
            self.file,
            value.span(),
        )
        .with_help(format!(
            "use a `liyana` with this version, or change `{key}` in `[package]` when the package works with this one"
        )))
    }

    /// The number of `language = 1`. The language of a newer `liyana` is one clear error, before
    /// this `liyana` reads anything that it does not know.
    fn language(&self, value: Text, package: &str, aic: &str) -> Result<u32, Diagnostic> {
        let newest = language::NEWEST;
        match value.text.parse::<u32>() {
            Ok(number) if (1..=newest).contains(&number) => Ok(number),
            Ok(number) if number > newest => {
                let message = format!(
                    "the package `{package}` is written in language {number}, and this `liyana` {aic} \
                     knows only the languages up to {newest}"
                );
                Err(Diagnostic::error("E2135", message, self.file, value.span())
                    .with_help("use a newer version of `liyana`"))
            }
            _ => Err(self.error(
                value,
                format!(
                    "expected the version of the language, found `{}`",
                    value.text
                ),
                format!("write `language = {newest}`"),
            )),
        }
    }

    fn warn_without_language(&mut self, text: &str) {
        let line = format!("language = {}", language::NEWEST);
        let section = lines(text).find_map(|line| match line {
            Line::Section(name) if name.text == "package" => Some(name),
            _ => None,
        });
        // After the `]` of the section, or in a new section at the start of the file.
        let (at, insert, added) = match section {
            Some(name) => {
                let end = name.start + text[name.start..].find(']').map_or(0, |at| at + 1);
                (name.span(), end, format!("\n{line}"))
            }
            None => (Span::new(0, 0), 0, format!("[package]\n{line}\n\n")),
        };
        let message = "this package does not say in which language it is written";
        self.warnings.push(
            Diagnostic::warning("E2136", message, self.file, at)
                .with_help(format!("add `{line}` to `[package]`"))
                .with_fix(SuggestedFix {
                    message: format!("add `{line}`"),
                    replacement: Some(added),
                    start: Some(insert),
                    end: Some(insert),
                    confidence: Confidence::Certain,
                }),
        );
    }

    fn dependency(&mut self, name: &str, value: Text) -> Result<ManifestDependency, Diagnostic> {
        let mut dependency = ManifestDependency {
            name: name.to_string(),
            place: DependencyPlace::Folder(String::new()),
            resolved_version: None,
            source_provenance: None,
            span: value.span(),
        };
        let Some(table) = value.between('{', '}') else {
            dependency.place = DependencyPlace::Folder(self.dependency_path(name, value)?);
            return Ok(dependency);
        };
        let (mut path, mut git, mut tag, mut rev) = (None, None, None, None);
        let mut unknown = Vec::new();
        for field in table.items() {
            let Some((key, value)) = field.split_once('=') else {
                return Err(self.error(
                    field,
                    format!("`{}` is no field of a dependency", field.text),
                    format!("write `{name} = {{ path = \"deps/{name}\" }}`"),
                ));
            };
            match key.key() {
                "path" => path = Some((key, value)),
                "git" => git = Some((key, value)),
                "tag" => tag = Some((key, value)),
                "rev" => rev = Some((key, value)),
                "resolved_version" => dependency.resolved_version = Some(self.string(value)?),
                "source_provenance" => dependency.source_provenance = Some(self.string(value)?),
                _ => unknown.push(key),
            }
        }
        dependency.place = match (path, git) {
            (Some((key, _)), Some(_)) => {
                return Err(self.error(
                    key,
                    format!("the dependency `{name}` has a `path` and a `git`"),
                    "it can come only from one place: remove one of them",
                ))
            }
            (Some((_, path)), None) => {
                dependency.span = path.span();
                unknown.extend([tag, rev].into_iter().flatten().map(|(key, _)| key));
                DependencyPlace::Folder(self.dependency_path(name, path)?)
            }
            (None, Some((_, url))) => {
                dependency.span = url.span();
                let branch = unknown.iter().find(|key| key.key() == "branch");
                if let Some(branch) = branch {
                    return Err(self.error(
                        *branch,
                        format!("the dependency `{name}` names a branch, which moves"),
                        "write `tag = \"v0.1.0\"`, or the full commit as `rev`",
                    ));
                }
                let wanted = self.wanted(name, value, tag, rev)?;
                let url = self.address(url)?;
                DependencyPlace::Git(GitSource { url, wanted })
            }
            (None, None) => {
                return Err(match unknown.iter().find(|key| key.key() == "url") {
                    Some(key) => self.error(
                        *key,
                        format!("the dependency `{name}` has a `url`, and the key is `git`"),
                        in_repository(name, "https://host/name"),
                    ),
                    None => self.error(
                        value,
                        format!("the dependency `{name}` has no `path` and no `git`"),
                        format!(
                            "write `{name} = {{ path = \"deps/{name}\" }}` with its folder, `{name} = {{ git = \"...\", tag = \"v0.1.0\" }}` with its repository, or run `liyana pkg install {name}`, which gets it from a registry and writes this line"
                        ),
                    ),
                })
            }
        };
        for key in unknown {
            self.unknown_key_of(key, format!("the dependency `{name}`"), &DEPENDENCY_KEYS);
        }
        Ok(dependency)
    }

    /// What `tag` or `rev` says. Exactly one of them has to be there.
    fn wanted(
        &self,
        name: &str,
        dependency: Text,
        tag: Option<(Text, Text)>,
        rev: Option<(Text, Text)>,
    ) -> Result<Wanted, Diagnostic> {
        match (tag, rev) {
            (Some((_, tag)), None) => {
                let text = self.string(tag)?;
                self.usable(tag, &text, check_tag(&text), "write a tag of the repository, such as `tag = \"v0.1.0\"`")?;
                Ok(Wanted::Tag(text))
            }
            (None, Some((_, rev))) => {
                let text = self.string(rev)?.to_ascii_lowercase();
                self.usable(rev, &text, check_commit(&text), "`git rev-parse HEAD` in the repository prints it")?;
                Ok(Wanted::Commit(text))
            }
            (Some((key, _)), Some(_)) => Err(self.error(
                key,
                format!("the dependency `{name}` has a `tag` and a `rev`"),
                "one of them says which commit it is: remove the other",
            )),
            (None, None) => Err(self.error(
                dependency,
                format!("the dependency `{name}` does not say which version it needs"),
                "add a tag of the repository, such as `tag = \"v0.1.0\"`, or the full commit as `rev`",
            )),
        }
    }

    fn address(&self, value: Text) -> Result<String, Diagnostic> {
        let address = self.string(value)?;
        self.usable(value, &address, kind_of(&address).map(|_| ()), FORMS)?;
        Ok(address)
    }

    fn usable(
        &self,
        at: Text,
        value: &str,
        check: Result<(), String>,
        help: &str,
    ) -> Result<(), Diagnostic> {
        check.map_err(|problem| self.error(at, format!("`{value}` {problem}"), help))
    }

    fn dependency_path(&self, name: &str, value: Text) -> Result<String, Diagnostic> {
        let path = self.string(value)?;
        if is_address(&path) {
            Err(self.error(
                value,
                format!("the dependency `{name}` has an address in the place of a folder"),
                in_repository(name, &path),
            ))
        } else {
            Ok(path)
        }
    }

    fn unknown_section(&mut self, name: Text) {
        let help = match name.text.split_once('.') {
            _ if name.text == "workspace" => {
                "a workspace has its members in `liyana.workspace.toml`".to_string()
            }
            Some(("dependencies", dependency)) => {
                format!("write `{dependency} = {{ path = \"...\" }}` in `[dependencies]`")
            }
            _ => "the sections are `[package]`, `[dependencies]`, `[native]` and `[metrics]`"
                .to_string(),
        };
        let near = closest_name(name.text, SECTIONS.map(|(section, _)| section));
        let message = format!("unknown section `[{}]`: its lines do nothing", name.text);
        self.unknown(name, message, near, help);
    }

    fn unknown_key(&mut self, section: &str, key: Text) {
        match keys_of(section) {
            Some(keys) => self.unknown_key_of(key, format!("`[{section}]`"), keys),
            None => {
                let message = format!("the key `{}` is in no section: it does nothing", key.key());
                let help = "put it below `[package]` or another section".to_string();
                self.unknown(key, message, None, help);
            }
        }
    }

    fn unknown_key_of(&mut self, key: Text, place: String, keys: &[&str]) {
        let message = format!("unknown key `{}` in {place}: it does nothing", key.key());
        let known = keys
            .iter()
            .map(|key| format!("`{key}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let near = closest_name(key.key(), keys.iter().copied());
        self.unknown(key, message, near, format!("the keys are {known}"));
    }

    fn unknown(&mut self, at: Text, message: String, near: Option<String>, help: String) {
        let warning = Diagnostic::warning("E2129", message, self.file, at.span());
        self.warnings.push(match near {
            Some(near) => warning
                .with_help(format!("did you mean `{near}`?"))
                .with_fix(SuggestedFix {
                    message: format!("write `{near}`"),
                    replacement: Some(near),
                    start: Some(at.start),
                    end: Some(at.end()),
                    confidence: Confidence::Guess,
                }),
            None => warning.with_help(help),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_for(aic: &str, text: &str) -> Result<Manifest, Diagnostic> {
        parse_manifest_for(aic, text, Path::new("demo/liyana.toml"), "liyana.toml")
    }

    #[test]
    fn a_package_without_a_language_gets_the_line_from_1_0() {
        for (text, fixed) in [
            (
                "# mine\n[package] # x\nname = \"a\"\n",
                "# mine\n[package]\nlanguage = 1 # x\nname = \"a\"\n",
            ),
            (
                "[dependencies]\nb = \"../b\"\n",
                "[package]\nlanguage = 1\n\n[dependencies]\nb = \"../b\"\n",
            ),
            ("", "[package]\nlanguage = 1\n\n"),
        ] {
            assert_eq!(parse_for("0.9.0", text).expect("manifest").warnings, []);
            let manifest = parse_for("1.0.0", text).expect("manifest");
            assert_eq!(manifest.language, None);
            let [warning] = &manifest.warnings[..] else {
                panic!("{text}: {:?}", manifest.warnings);
            };
            assert_eq!(
                (warning.code.as_str(), warning.is_error()),
                ("E2136", false)
            );
            let fix = &warning.suggested_fixes[0];
            let mut result = text.to_string();
            let place = fix.start.expect("start")..fix.end.expect("end");
            result.replace_range(place, fix.replacement.as_deref().expect("text"));
            assert_eq!(result, fixed);
            let manifest = parse_for("1.0.0", &result).expect("manifest");
            assert_eq!((manifest.language, manifest.warnings), (Some(1), vec![]));
        }
    }

    #[test]
    fn a_newer_language_is_the_first_error() {
        let text = "[package]\nlanguage = 2\nname = \"tools\"\nmain = new form\n";
        let error = parse_for("1.4.0", text).expect_err("a newer language");
        assert_eq!(error.code, "E2135");
        assert_eq!(
            error.message,
            "the package `tools` is written in language 2, and this `liyana` 1.4.0 knows only the \
             languages up to 1"
        );
        let error = parse_for("1.4.0", "[package]\nlanguage = 9\n").expect_err("no name");
        assert!(error.message.contains("`demo`"), "{}", error.message);
        // `liyana` says more: which version has the language.
        let both = "[package]\nlanguage = 2\naic = \">=9.0.0\"\n";
        assert_eq!(parse_for("1.4.0", both).expect_err("newer").code, "E2130");
        for wrong in ["0", "-1", "\"1\"", "1.0", "new", ""] {
            let text = format!("[package]\nlanguage = {wrong}\n");
            let error = parse_for("1.4.0", &text).expect_err(wrong);
            assert_eq!(error.code, "E2128", "{wrong}");
        }
    }

    #[test]
    fn the_needed_version_has_two_names() {
        for key in TOOL_KEYS {
            let text = |needed: &str| format!("[package]\n{key} = \"{needed}\"\n");
            let manifest = parse_for("0.9.0", &text(">=0.1.0")).expect("manifest");
            assert_eq!(manifest.warnings, [], "{key}");
            let error = parse_for("0.9.0", &text(">=9.0.0")).expect_err("a newer version");
            assert_eq!(error.code, "E2130");
            let help = error.help.concat();
            assert!(help.contains(&format!("change `{key}`")), "{help}");
        }
        for text in [
            "[package]\nliyana = \"*\"\naic = \"*\"\n",
            "[package]\naic = \"*\"\nliyana = \"*\"\n",
        ] {
            let error = parse_for("0.9.0", text).expect_err("two names");
            assert_eq!(error.code, "E2128");
            assert!(error.message.contains("two names"), "{}", error.message);
            assert_eq!(error.spans[0].start, text.find("aic = ").expect("aic") + 6);
        }
    }

    #[test]
    fn the_names_of_unstable_parts_have_places() {
        let text = "[package]\nunstable = [\"std.a\", \"std.b.c\"]\n";
        let manifest = parse_for("0.9.0", text).expect("manifest");
        let found = manifest.unstable.iter();
        let found: Vec<_> = found
            .map(|(name, at)| (name.as_str(), &text[at.start..at.end]))
            .collect();
        assert_eq!(found, [("std.a", "\"std.a\""), ("std.b.c", "\"std.b.c\"")]);
    }

    #[test]
    fn a_string_keeps_the_signs_that_have_a_meaning_outside() {
        let text = "[package]\r\nname = \"a = #[1], b\" # c\r\n\r\n  \"main\"=\" x \"\n";
        let name = value_of(text, "package", "name").expect("name");
        assert_eq!(name.text, "\"a = #[1], b\"");
        assert_eq!(&text[name.start..name.end()], name.text);

        let manifest =
            parse_manifest(text, Path::new("liyana.toml"), "liyana.toml").expect("manifest");
        assert_eq!(manifest.package_name, "a = #[1], b");
        assert_eq!(manifest.main.as_deref(), Some(" x "));
        assert!(manifest.warnings.is_empty(), "{:?}", manifest.warnings);
        assert!(value_of(text, "native", "name").is_none());
    }

    #[test]
    fn a_list_and_a_dependency_can_have_commas_in_their_strings() {
        let text = "[native]\nlibs = [\"a,b\", \"c\",]\nobjects = []\n[dependencies]\n\
                    \"corp/x\" = { path = \"deps/a, b\", resolved_version = \"1.0.0\" }\n";
        let manifest =
            parse_manifest(text, Path::new("liyana.toml"), "liyana.toml").expect("manifest");
        assert_eq!(manifest.native.libs, ["a,b", "c"]);
        assert!(manifest.native.objects.is_empty());
        let dependency = &manifest.dependencies[0];
        assert_eq!(dependency.name, "corp/x");
        assert_eq!(
            dependency.place,
            DependencyPlace::Folder("deps/a, b".to_string())
        );
        assert_eq!(dependency.resolved_version.as_deref(), Some("1.0.0"));
    }

    #[test]
    fn a_list_can_have_several_lines() {
        let text = "[tool.x]\nmap = [\n  [\"]\", 1], # ]\n]\n[native]\nlibs = [ # first ]\n  \
                    # \"no\",\n  \"a#b\", # \"no\"\r\n\n  \"c]\"\n  # last\n]  # end\n\
                    objects = [\"o\",\n\"p\"]\n[package]\nname = \"app\"";
        let manifest =
            parse_manifest(text, Path::new("liyana.toml"), "liyana.toml").expect("manifest");
        assert_eq!(manifest.native.libs, ["a#b", "c]"]);
        assert_eq!(manifest.native.objects, ["o", "p"]);
        assert_eq!(manifest.package_name, "app");
        assert_eq!(manifest.warnings.len(), 1);

        let members = "[workspace]\nmembers = [\n  \"b\",\n  \"a\",\n]\n";
        let workspace =
            parse_workspace_manifest(members, "liyana.workspace.toml").expect("members");
        assert_eq!(workspace.members, ["a", "b"]);

        // No end, more after the end, no comma, and a value that is no list.
        for value in [
            "[\n\"a\",\n",
            "[\n\"a\"\n] \"b\"",
            "[\"a\"] x",
            "[\"a\"\n\"b\"]",
            "{\n}",
        ] {
            let text = format!("[native]\nlibs = {value}\n");
            let error =
                parse_manifest(&text, Path::new("liyana.toml"), "liyana.toml").expect_err(value);
            assert_eq!(error.code, "E2128", "{value}");
            assert_eq!(text[..error.spans[0].start].lines().count(), 2, "{value}");
        }
    }
}
