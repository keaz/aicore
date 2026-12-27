//! What the tests of the candidate may do, and their run.
//!
//! The candidate never decides about its own rules. Without a policy its tests get no files,
//! no network and no other programs. A policy in the project is read from the base. C code
//! calls the system without the runtime of the language, so it goes around such rules: the
//! tests wait until a person accepts new C code.

use std::path::{Component, Path};

use serde::Serialize;
use serde_json::Value;

use super::assertions::is_snapshot;
use super::pairs::Pairs;
use super::version::Version;
use super::{Check, Found, Item, Options};
use crate::attr_test_runner::run_attribute_tests_with_settings;
use crate::package_workflow::{read_manifest, Manifest};
use crate::property_test_runner::run_property_tests_with_settings;
use crate::sandbox::{load_policy, SandboxPolicy};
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
    /// The C functions of the project, which these rules do not hold.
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

pub(super) fn check(
    old: &Version,
    new: &Version,
    pairs: &Pairs,
    options: &Options,
    found: &mut Found,
) -> (Rules, Vec<TestResult>) {
    let mut rules = Rules {
        source: "default",
        time_limit_seconds: options.timeout,
        seed: options.seed,
        ..Rules::default()
    };
    let is_known = foreign_code(old, new, pairs, &mut rules, found);
    let policy = policy(old, new, options, found);
    let sandbox = match policy {
        Err(()) => return (rules, Vec::new()),
        Ok(None) => TestSandbox::NoRealIo,
        Ok(Some(policy)) => {
            rules.source = "base";
            rules.real_io = true;
            rules.policy = Some(policy.clone());
            if !policy.can_limit() {
                let message = "the limits of the policy need Linux, so the tests did not run";
                found.unknown(Item::new(Check::Tests, "unsupported_rules", message));
                return (rules, Vec::new());
            }
            TestSandbox::Policy(policy)
        }
    };
    if !is_known {
        let message = "the tests did not run, because the rules for them do not hold new code \
                       from outside of the language; read that code, and accept its findings";
        found.unknown(Item::new(Check::Tests, "waits_for_decision", message));
        return (rules, Vec::new());
    }
    rules.ran = true;
    let root = new.root();
    // As `aic test`: a project without snapshots only needs a stable form.
    let mut files = old.files.checksums.keys();
    let golden_mode = match files.any(|path| old.is_in_project(path) && is_snapshot(path)) {
        true => GoldenMode::Check,
        false => GoldenMode::Legacy,
    };
    // `aic test` compares the output of a test program, so that program needs an output.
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
            (rules, results)
        }
        Err(error) => {
            let message = new.without_folder(&format!("{error:#}"));
            let message = format!("the tests did not run: {message}");
            found.unknown(Item::new(Check::Tests, "not_run", message));
            (rules, Vec::new())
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

/// C code, other packages and native libraries that the change brings. The answer says
/// whether a person has accepted all of it.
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
            rules.c_functions.push(format!("{path}::{}", function.name));
            let before = pairs.before(old, path, function);
            if before.is_some_and(|it| it.tokens == function.tokens) {
                continue;
            }
            let message = format!("`{}` is a new or changed C function", function.name);
            let item = Item::new(Check::Authority, "c_code_changed", message)
                .of(new.module(path), &function.name)
                .at(path, new.line_at(path, function.start))
                .values(
                    before.map(|it| it.tokens.trim_end().into()),
                    Some(function.tokens.trim_end().into()),
                );
            is_known &= found.proved(item);
        }
    }
    let is_manifest = |path: &&String| path.rsplit('/').next() == Some("aic.toml");
    let manifests = new.files.checksums.keys().filter(is_manifest);
    for path in manifests.filter(|path| new.is_in_project(path)) {
        let path = new.in_project(path);
        let folder = path.trim_end_matches("aic.toml").trim_end_matches('/');
        let read = |version: &Version| read_manifest(&version.path(folder)).ok().flatten();
        let Some(now) = read(new) else {
            // The check of the package reports what is wrong with it.
            continue;
        };
        let before = read(old);
        let native = |version: &Version, manifest: Option<&Manifest>| {
            let native = manifest.map(|it| it.native.clone()).unwrap_or_default();
            let objects = native.objects.iter().map(|object| {
                let file = match folder {
                    "" => object.clone(),
                    folder => format!("{folder}/{object}"),
                };
                (object.clone(), version.checksum(&file).cloned())
            });
            (
                objects.collect::<Vec<_>>(),
                native.libs,
                native.search_paths,
            )
        };
        let (was, is) = (native(old, before.as_ref()), native(new, Some(&now)));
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
        if before.is_some() && of(before.as_ref()) != of(Some(&now)) {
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
    }
    let outside = new.files.checksums.iter().filter(|(path, checksum)| {
        !new.is_in_project(path)
            && old.files.checksums.get(*path) != Some(*checksum)
            && (path.ends_with(".aic") || path.rsplit('/').next() == Some("aic.toml"))
    });
    for (path, _) in outside {
        // The programs of the project can use it as a package.
        let message = "a source file outside of the project changed; review its project too";
        let item = Item::new(Check::Authority, "changed_outside", message).at(path, 0);
        found.note(item);
    }
    is_known
}
