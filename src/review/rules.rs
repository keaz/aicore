//! What the tests of the candidate may do, and their run.
//!
//! The candidate never decides about its own rules. Without a policy its tests get no files,
//! no network and no other programs. A policy in the project is read from the base. C code
//! calls the system without the runtime of the language, so it goes around such rules: the
//! tests wait until a person accepts new C code.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use serde::Serialize;
use serde_json::{json, Value};

use super::assertions::is_snapshot;
use super::pairs::Pairs;
use super::version::{Function, Source, Version};
use super::{Check, Found, Item, Options};
use crate::attr_test_runner::run_attribute_tests_with_settings;
use crate::diagnostics::Lines;
use crate::package_git::address::folder_inside;
use crate::package_workflow::{
    read_manifest, DependencyPlace, LockedPlace, Lockfile, Manifest, NativeLinkConfig,
};
use crate::project_files::ProjectFile;
use crate::property_test_runner::run_property_tests_with_settings;
use crate::sandbox::{load_policy, SandboxPolicy};
use crate::source_files::is_source;
use crate::test_harness::{
    run_harness_with_settings, CaseEnd, GoldenMode, HarnessCase, HarnessMode,
};
use crate::test_program::{RunSettings, TestSandbox};

#[derive(Debug, Clone, Default, Serialize)]
pub struct Rules {
    /// Where the rules come from: `default`, or `base` for the policy of the base.
    pub source: &'static str,
    pub time_limit_seconds: u64,
    pub seed: u64,
    /// Whether real files, the network and other programs are there, as far as `policy`
    /// allows them.
    pub real_io: bool,
    pub policy: Option<SandboxPolicy>,
    /// The C functions of the project and of the packages in the repository that it uses.
    /// These rules do not hold them.
    pub c_functions: Vec<String>,
    pub ran: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TestResult {
    /// `attribute`, `property`, `run-pass`, `compile-fail` or `golden`.
    pub kind: String,
    pub file: String,
    /// Empty for a program that is a test as a whole.
    pub name: String,
    pub result: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub details: String,
}

/// The answer also has the settings for the test functions, when the tests ran.
pub(super) fn check(
    old: &Version,
    new: &Version,
    pairs: &Pairs,
    options: &Options,
    found: &mut Found,
) -> (Rules, Vec<TestResult>, Option<RunSettings>) {
    let mut rules = Rules {
        source: "default",
        time_limit_seconds: options.timeout,
        seed: options.seed,
        ..Rules::default()
    };
    let is_known = foreign_code(old, new, pairs, &mut rules, found);
    let policy = policy(old, new, options, found);
    let sandbox = match policy {
        Err(()) => return (rules, Vec::new(), None),
        Ok(None) => TestSandbox::NoRealIo,
        Ok(Some(policy)) => {
            rules.source = "base";
            rules.real_io = true;
            rules.policy = Some(policy.clone());
            if !policy.can_limit() {
                let message = "the limits of the policy need Linux, so the tests did not run";
                found.unknown(Item::new(Check::Tests, "unsupported_rules", message));
                return (rules, Vec::new(), None);
            }
            TestSandbox::Policy(policy)
        }
    };
    if !is_known {
        let message = "the tests did not run, because the rules for them do not hold new code \
                       from outside of the language; read that code, and accept its findings";
        found.unknown(Item::new(Check::Tests, "waits_for_decision", message));
        return (rules, Vec::new(), None);
    }
    rules.ran = true;
    let root = new.root();
    // As `liyana test`: a project without snapshots only needs a stable form.
    let mut files = old.files.checksums.keys();
    let golden_mode = match files.any(|path| old.is_in_project(path) && is_snapshot(path)) {
        true => GoldenMode::Check,
        false => GoldenMode::Legacy,
    };
    // `liyana test` compares the output of a test program, so that program needs an output.
    let of_programs = RunSettings {
        sandbox: Some(match &sandbox {
            TestSandbox::NoRealIo => TestSandbox::Policy(SandboxPolicy::without_io()),
            policy => policy.clone(),
        }),
        ..RunSettings::with_timeout(options.timeout)
    };
    let settings = RunSettings {
        sandbox: Some(sandbox),
        ..RunSettings::with_timeout(options.timeout)
    };
    let run = || {
        let programs =
            run_harness_with_settings(&root, HarnessMode::All, golden_mode, &of_programs)?;
        let tests = run_attribute_tests_with_settings(&root, None, options.seed, &settings)?;
        let properties = run_property_tests_with_settings(&root, None, options.seed, &settings)?;
        let cases = [programs.cases, tests.cases, properties.cases];
        Ok::<_, anyhow::Error>(cases.concat())
    };
    match run() {
        Ok(cases) => {
            if cases.is_empty() {
                let message = "the project has no tests";
                found.note(Item::new(Check::Tests, "no_tests", message));
            }
            let cases = cases.into_iter();
            let results = cases.map(|case| report(new, case, found)).collect();
            (rules, results, Some(settings))
        }
        Err(error) => {
            let message = new.without_folder(&format!("{error:#}"));
            let message = format!("the tests did not run: {message}");
            found.unknown(Item::new(Check::Tests, "not_run", message));
            (rules, Vec::new(), None)
        }
    }
}

fn report(new: &Version, case: HarnessCase, found: &mut Found) -> TestResult {
    let path = new.short(&case.file);
    let (file, name) = path.split_once("::").unwrap_or((path.as_str(), ""));
    let source = new.sources.get(file);
    let functions = source.iter().flat_map(|it| &it.functions);
    let test = { functions }.find(|it| it.name == name);
    let line = test.map_or(0, |it| new.line_at(file, it.start));
    let details = new.without_folder(&case.details);
    let shown = match name {
        "" => format!("`{file}`"),
        name => format!("`{name}`"),
    };
    let item = |reason, message: String| {
        Item::new(Check::Tests, reason, message)
            .of(new.module(file), name)
            .at(file, line)
            .values(None, Some(Value::from(details.clone())))
    };
    let result = match case.end {
        CaseEnd::Passed => "passed",
        CaseEnd::Failed => {
            found.proved(item("test_failed", format!("the test {shown} failed")));
            "failed"
        }
        CaseEnd::NotBuilt => {
            let message = format!("the test {shown} does not compile");
            found.proved(item("test_does_not_compile", message));
            "does_not_compile"
        }
        CaseEnd::TooLong => {
            let message = format!("the test {shown} did not end in time");
            found.unknown(item("timeout", message));
            "timeout"
        }
    };
    TestResult {
        kind: case.category,
        file: file.to_string(),
        name: name.to_string(),
        result,
        details: match case.end {
            CaseEnd::Passed => String::new(),
            _ => details,
        },
    }
}

/// The policy of the base. `Err` when it is not there, or no policy.
fn policy(
    old: &Version,
    new: &Version,
    options: &Options,
    found: &mut Found,
) -> Result<Option<SandboxPolicy>, ()> {
    let Some(path) = &options.sandbox_config else {
        return Ok(None);
    };
    let path = path.replace('\\', "/");
    if old.checksum(&path) != new.checksum(&path) {
        let text = |version: &Version| {
            let text = std::fs::read_to_string(version.path(&path)).ok();
            text.map(Value::from)
        };
        let message = "the change has other rules for the tests; they ran with those of the base";
        let item = Item::new(Check::Authority, "test_rules_changed", message)
            .at(&path, 0)
            .values(text(old), text(new));
        found.review(item);
    }
    let problem = match old.checksum(&path) {
        None => "the base has no such file".to_string(),
        Some(_) => match load_policy(&old.path(&path)) {
            Ok(policy) => return Ok(Some(policy)),
            Err(error) => old.without_folder(&format!("{error:#}")),
        },
    };
    let message = format!("the rules for the tests cannot be read: {problem}");
    found.unknown(Item::new(Check::Tests, "missing_rules", message).at(&path, 0));
    Err(())
}

/// Whether `path` names a file in the project.
pub fn is_path_in_project(path: &str) -> bool {
    let mut parts = Path::new(path).components();
    !path.is_empty() && parts.all(|part| matches!(part, Component::Normal(_)))
}

/// C code, other packages and native libraries that the change brings, in the project and in
/// the packages of the repository that it uses. The answer says whether a person has
/// accepted all of it.
fn foreign_code(
    old: &Version,
    new: &Version,
    pairs: &Pairs,
    rules: &mut Rules,
    found: &mut Found,
) -> bool {
    let mut is_known = true;
    for (path, source) in &new.sources {
        for function in source.functions.iter().filter(|it| it.is_extern) {
            let before = pairs.before(old, path, function);
            is_known &= c_function(path, source, function, before, rules, found);
        }
    }
    let packages = packages(new);
    let is_used = |path: &str| {
        let mut folders = Path::new(path).ancestors().skip(1);
        folders.any(|it| packages.contains(&*it.to_string_lossy()))
    };
    let outside = new.files.checksums.iter().filter(|(path, checksum)| {
        !new.is_in_project(path)
            && (is_source(Path::new(path)) || is_manifest(path))
            && (is_used(path) || old.files.checksums.get(*path) != Some(*checksum))
    });
    for (path, checksum) in outside {
        if is_source(Path::new(path)) && is_used(path) {
            let (before, now) = (old.source_at(path), new.source_at(path));
            if let Some(source) = &now {
                for function in source.functions.iter().filter(|it| it.is_extern) {
                    let functions = before.iter().flat_map(|it| &it.functions);
                    let before = { functions }.find(|it| it.is_extern && it.name == function.name);
                    is_known &= c_function(path, source, function, before, rules, found);
                }
            }
        }
        if old.files.checksums.get(path) != Some(checksum) {
            let message = "a source file outside of the project changed; review its project too";
            let item = Item::new(Check::Authority, "changed_outside", message).at(path, 0);
            found.note(item);
        }
    }
    for folder in &packages {
        is_known &= package(old, new, folder, found);
    }
    is_known & lock_files(old, new, found)
}

/// `before` is the function in the base.
fn c_function(
    path: &str,
    source: &Source,
    function: &Function,
    before: Option<&Function>,
    rules: &mut Rules,
    found: &mut Found,
) -> bool {
    rules.c_functions.push(format!("{path}::{}", function.name));
    if before.is_some_and(|it| it.tokens == function.tokens) {
        return true;
    }
    let message = format!("`{}` is a new or changed C function", function.name);
    let item = Item::new(Check::Authority, "c_code_changed", message)
        .of(source.name(path), &function.name)
        .at(path, Lines::new(&source.text).position(function.start).0)
        .values(
            before.map(|it| it.tokens.trim_end().into()),
            Some(function.tokens.trim_end().into()),
        );
    found.proved(item)
}

/// The folders of the packages of the project, and of those in the repository that they use.
fn packages(version: &Version) -> BTreeSet<String> {
    let files = version.files.checksums.keys();
    let files = files.filter(|path| version.is_in_project(path));
    let manifests = files.filter(|path| is_manifest(path));
    let folders = manifests.map(|path| path.rsplit_once('/').map_or("", |(folder, _)| folder));
    let mut open: Vec<_> = folders.map(str::to_string).collect();
    let mut packages = BTreeSet::new();
    while let Some(folder) = open.pop() {
        if packages.contains(&folder) {
            continue;
        }
        for dependency in manifest(version, &folder)
            .into_iter()
            .flat_map(|it| it.dependencies)
        {
            if let DependencyPlace::Folder(path) = &dependency.place {
                open.extend(folder_inside(&folder, path));
            }
        }
        packages.insert(folder);
    }
    packages
}

fn is_manifest(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    ProjectFile::Manifest.has_name(name)
}

/// The check of the package reports what is wrong with a manifest.
fn manifest(version: &Version, folder: &str) -> Option<Manifest> {
    read_manifest(&version.in_repository(folder)).ok().flatten()
}

/// What a package links, with the checksums of the files.
#[derive(Debug, Default, PartialEq)]
struct Native {
    libs: Vec<String>,
    search_paths: Vec<String>,
    /// The objects, and the libraries in `search_paths`.
    files: BTreeMap<String, Option<String>>,
}

fn native(version: &Version, folder: &str, manifest: Option<&Manifest>) -> Native {
    let Some(NativeLinkConfig {
        libs,
        search_paths,
        objects,
    }) = manifest.map(|it| it.native.clone())
    else {
        return Native::default();
    };
    let checksums = &version.files.checksums;
    let mut files = BTreeMap::new();
    for object in objects {
        let file = folder_inside(folder, &object);
        let checksum = file.and_then(|it| checksums.get(&it).cloned());
        files.insert(object, checksum);
    }
    for path in &search_paths {
        let Some(place) = folder_inside(folder, path) else {
            continue;
        };
        for (file, checksum) in checksums {
            let (of_file, name) = file.rsplit_once('/').unwrap_or(("", file));
            if of_file == place && name.starts_with("lib") {
                files.insert(format!("{path}/{name}"), Some(checksum.clone()));
            }
        }
    }
    Native {
        libs,
        search_paths,
        files,
    }
}

fn package(old: &Version, new: &Version, folder: &str, found: &mut Found) -> bool {
    let Some(now) = manifest(new, folder) else {
        return true;
    };
    let before = manifest(old, folder);
    let name = ProjectFile::Manifest.name_in(&new.in_repository(folder));
    let path = match folder {
        "" => name.to_string(),
        folder => format!("{folder}/{name}"),
    };
    let path = new.in_project(&path);
    let mut is_known = true;
    let (was, is) = (
        native(old, folder, before.as_ref()),
        native(new, folder, Some(&now)),
    );
    if was != is {
        let text = |it| Some(Value::from(format!("{it:?}")));
        let message = "the package links other C code";
        let item = Item::new(Check::Authority, "native_code_changed", message)
            .at(path, 0)
            .values(text(&was), text(&is));
        is_known &= found.proved(item);
    }
    let of = |manifest: Option<&Manifest>| {
        let dependencies = manifest.map(|it| it.dependencies.clone());
        let mut dependencies = dependencies.unwrap_or_default();
        dependencies.sort();
        dependencies
    };
    if of(before.as_ref()) != of(Some(&now)) {
        let shown = |manifest: Option<&Manifest>| {
            let names = of(manifest).into_iter();
            let names = names.map(|it| format!("{it:?}"));
            Some(Value::from(names.collect::<Vec<_>>()))
        };
        let message = "the package uses other packages, whose code this review does not read";
        let item = Item::new(Check::Authority, "dependencies_changed", message)
            .at(path, 0)
            .values(shown(before.as_ref()), shown(Some(&now)));
        is_known &= found.review(item);
    }
    is_known
}

/// The commits of the packages from git. The same `liyana.toml` can get other code, also for a
/// package of a package.
fn lock_files(old: &Version, new: &Version, found: &mut Found) -> bool {
    let locked = |version: &Version, path: &str| {
        let text = std::fs::read_to_string(version.in_repository(path)).ok();
        let lock = text.and_then(|it| serde_json::from_str::<Lockfile>(&it).ok());
        let packages = lock.into_iter().flat_map(|it| it.dependencies);
        let packages = packages.filter_map(|it| match it.place {
            LockedPlace::Git(git) => Some(format!("{} {git:?} {}", it.name, it.checksum)),
            LockedPlace::Path(_) => None,
        });
        packages.collect::<BTreeSet<_>>()
    };
    let paths = [old, new]
        .into_iter()
        .flat_map(|it| it.files.checksums.keys());
    let paths = paths.filter(|path| {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        ProjectFile::Lock.has_name(name)
            && (new.is_in_project(path) || new.is_around_project(folder))
    });
    let mut is_known = true;
    for path in paths.collect::<BTreeSet<_>>() {
        let (was, is) = (locked(old, path), locked(new, path));
        if was != is {
            let message = "the project gets other commits of packages from git, whose code this \
                           review does not read";
            let item = Item::new(Check::Authority, "dependencies_changed", message)
                .at(new.in_project(path), 0)
                .values(Some(json!(was)), Some(json!(is)));
            is_known &= found.review(item);
        }
    }
    is_known
}
