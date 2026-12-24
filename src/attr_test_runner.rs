use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use crate::codegen::{compile_with_clang, emit_llvm_with_resolution_and_options, CodegenOptions};
use crate::driver::{
    has_errors, run_frontend, run_frontend_with_options, FrontendOptions, FrontendOutput,
};
use crate::project_root::find_manifest_root;
use crate::test_harness::{HarnessCase, HarnessMode, HarnessReport};
use crate::work_dir::WorkDir;

const ATTRIBUTE_CATEGORY: &str = "attribute-test";

fn env_truthy(name: &str, default: bool) -> bool {
    let Some(raw) = std::env::var_os(name) else {
        return default;
    };
    let text = raw.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return default;
    }
    !matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

#[derive(Debug, Clone)]
struct AttributeTestCase {
    file: PathBuf,
    name: String,
    should_panic: bool,
}

pub fn run_attribute_tests(
    root: &Path,
    filter: Option<&str>,
    seed: u64,
) -> anyhow::Result<HarnessReport> {
    let mut files = Vec::new();
    collect_aic_files(root, &mut files)?;
    files.sort();

    let mut discovered = Vec::new();
    for file in files {
        if is_fixture_harness_path(&file) {
            continue;
        }
        let source = fs::read_to_string(&file)?;
        discovered.extend(discover_attribute_tests(&source, &file));
    }

    if let Some(raw_filter) = filter {
        let needle = raw_filter.trim().to_ascii_lowercase();
        if !needle.is_empty() {
            discovered.retain(|case| {
                case.name.to_ascii_lowercase().contains(&needle)
                    || case
                        .file
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .contains(&needle)
            });
        }
    }

    let mut report = HarnessReport {
        root: root.to_string_lossy().to_string(),
        mode: HarnessMode::All,
        total: 0,
        passed: 0,
        failed: 0,
        by_category: BTreeMap::new(),
        cases: Vec::new(),
        replay: None,
    };

    if discovered.is_empty() {
        return Ok(report);
    }

    let worker_count = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(1)
        .min(discovered.len())
        .max(1);

    let queue = Arc::new(Mutex::new(VecDeque::from(discovered)));
    let results = Arc::new(Mutex::new(Vec::<(AttributeTestCase, bool, String)>::new()));

    let mut handles = Vec::new();
    for _ in 0..worker_count {
        let queue = Arc::clone(&queue);
        let results = Arc::clone(&results);
        handles.push(std::thread::spawn(move || loop {
            let next = {
                let mut lock = queue.lock().expect("queue lock poisoned");
                lock.pop_front()
            };

            let Some(case) = next else {
                break;
            };

            let (passed, details) = match run_attribute_case(&case, seed) {
                Ok(details) => (true, details),
                Err(err) => (false, err.to_string()),
            };

            let mut lock = results.lock().expect("results lock poisoned");
            lock.push((case, passed, details));
        }));
    }

    for handle in handles {
        handle
            .join()
            .map_err(|_| anyhow::anyhow!("attribute test worker thread panicked"))?;
    }

    let mut finished = {
        let mut lock = results.lock().expect("results lock poisoned");
        std::mem::take(&mut *lock)
    };
    finished.sort_by(|lhs, rhs| {
        lhs.0
            .file
            .cmp(&rhs.0.file)
            .then(lhs.0.name.cmp(&rhs.0.name))
    });

    for (case, passed, details) in finished {
        report.total += 1;
        *report
            .by_category
            .entry(ATTRIBUTE_CATEGORY.to_string())
            .or_default() += 1;

        if passed {
            report.passed += 1;
        } else {
            report.failed += 1;
        }

        let assertion = if passed {
            None
        } else {
            crate::test_harness::parse_assertion_failure(&details)
        };
        report.cases.push(HarnessCase {
            category: ATTRIBUTE_CATEGORY.to_string(),
            file: format!("{}::{}", case.file.to_string_lossy(), case.name),
            passed,
            details,
            assertion,
        });
    }

    Ok(report)
}

fn discover_attribute_tests(source: &str, file: &Path) -> Vec<AttributeTestCase> {
    let mut out = Vec::new();
    let mut pending_test = false;
    let mut pending_should_panic = false;

    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("#[test]") {
            pending_test = true;
            continue;
        }

        if trimmed.starts_with("#[should_panic]") {
            if pending_test {
                pending_should_panic = true;
            }
            continue;
        }

        if pending_test {
            if let Some(name) = parse_fn_name(trimmed) {
                out.push(AttributeTestCase {
                    file: file.to_path_buf(),
                    name,
                    should_panic: pending_should_panic,
                });
                pending_test = false;
                pending_should_panic = false;
                continue;
            }

            // Attribute block must attach to a function declaration.
            if !trimmed.is_empty() && !trimmed.starts_with("//") {
                pending_test = false;
                pending_should_panic = false;
            }
        }
    }

    out
}

fn parse_fn_name(trimmed_line: &str) -> Option<String> {
    let line = if let Some(rest) = trimmed_line.strip_prefix("pub ") {
        rest
    } else {
        trimmed_line
    };

    let rest = line.strip_prefix("fn ")?;
    let name = rest
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
        .collect::<String>();

    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

fn run_attribute_case(case: &AttributeTestCase, seed: u64) -> anyhow::Result<String> {
    let source = fs::read_to_string(&case.file)?;
    let transformed = transform_source_for_test(&source, &case.name)?;

    let mut work = create_harness_temp_dir(&case.file, "aicore-attr-test")?;

    if env_truthy("AIC_TEST_KEEP_HARNESS", false) {
        work.keep();
    }

    let test_file = work.path().join("test_case.aic");
    fs::write(&test_file, transformed)?;

    let front = run_frontend(&test_file)?;

    if has_errors(&front.diagnostics) {
        anyhow::bail!("attribute test typecheck failed: {:#?}", front.diagnostics);
    }

    let lowered = front.lowered();
    let llvm = emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &test_file.to_string_lossy(),
        CodegenOptions::default(),
    )
    .map_err(|diags| anyhow::anyhow!("llvm generation failed: {:#?}", diags))?;

    let exe = work.path().join("attr-test-bin");
    compile_with_clang(&llvm.llvm_ir, &exe, work.path())?;

    let mut command = Command::new(&exe);
    command.env("AIC_TEST_MODE", "1");
    command.env("AIC_TEST_SEED", seed.to_string());
    if std::env::var_os("AIC_TEST_TIME_MS").is_none() {
        command.env("AIC_TEST_TIME_MS", "1767225600000");
    }
    let no_real_io_enabled = env_truthy("AIC_TEST_NO_REAL_IO", true);
    if std::env::var_os("AIC_TEST_NO_REAL_IO").is_none() {
        command.env("AIC_TEST_NO_REAL_IO", "1");
    }
    if std::env::var_os("AIC_TEST_IO_CAPTURE").is_none() {
        command.env("AIC_TEST_IO_CAPTURE", "1");
    }
    if no_real_io_enabled {
        if std::env::var_os("AIC_SANDBOX_DIAGNOSTIC_JSON").is_none() {
            command.env("AIC_SANDBOX_DIAGNOSTIC_JSON", "1");
        }
        if std::env::var_os("AIC_SANDBOX_PROFILE").is_none() {
            command.env("AIC_SANDBOX_PROFILE", "mock-isolation");
        }
    }

    let output = command.output()?;

    if case.should_panic {
        if output.status.success() {
            anyhow::bail!(
                "expected panic but test exited successfully (status={:?})",
                output.status.code()
            );
        }
        return Ok("panic-observed".to_string());
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        anyhow::bail!(
            "test exited with status {:?}\nstdout:\n{}\nstderr:\n{}",
            output.status.code(),
            stdout,
            stderr
        );
    }

    Ok("passed".to_string())
}

fn create_harness_temp_dir(case_file: &Path, prefix: &str) -> anyhow::Result<WorkDir> {
    let base = package_cache_root(case_file).unwrap_or_else(std::env::temp_dir);
    let parent = base.join("harness").join(prefix);
    Ok(WorkDir::create_in(&parent, prefix)?)
}

fn package_cache_root(file: &Path) -> Option<PathBuf> {
    find_manifest_root(file).map(|root| root.join(".aic-cache"))
}

fn transform_source_for_test(source: &str, test_name: &str) -> anyhow::Result<String> {
    let test_names = discover_attribute_tests(source, Path::new("memory"))
        .into_iter()
        .map(|case| case.name)
        .collect::<Vec<_>>();
    if !test_names.iter().any(|name| name == test_name) {
        anyhow::bail!("did not find test function '{}' in source", test_name);
    }

    let stripped = strip_test_attributes(source);
    if stripped.contains("fn main(") {
        anyhow::bail!(
            "attribute tests must not define `main`; test runner injects its own entrypoint"
        );
    }

    let patched = add_io_effect_to_test_fns(&stripped, &test_names)?;

    Ok(format!(
        "{}\nfn main() -> Int effects {{ io, fs, net, time, rand, env, proc, concurrency, panic }} capabilities {{ io, fs, net, time, rand, env, proc, concurrency }} {{\n    {}();\n    0\n}}\n",
        with_assertions(&patched),
        test_name
    ))
}

/// Adds the assertions that the test runner gives a test file.
fn with_assertions(source: &str) -> String {
    let with_import = ensure_std_io_import(source);
    if imports_std_testing(&with_import) {
        with_import + "\n"
    } else {
        rewrite_assert_calls(&with_import) + "\n" + ASSERT_HELPERS
    }
}

/// Whether `aic test` runs functions of a file with this text.
pub(crate) fn has_test_functions(source: &str) -> bool {
    source.contains("#[test]") || source.contains("#[property")
}

/// Checks a test file with the assertions of the test runner in place, so that
/// calls in their arguments are known. The attributes of the tests stay.
pub(crate) fn check_test_file(
    file: &Path,
    source: &str,
    options: FrontendOptions,
) -> anyhow::Result<FrontendOutput> {
    let work = create_harness_temp_dir(file, "aicore-test-check")?;
    let test_file = work.path().join("test_case.aic");
    fs::write(&test_file, with_assertions(source))?;
    run_frontend_with_options(&test_file, options)
}

/// Whether a test file imports `std.testing`. Its `assert`, `assert_eq` and
/// `assert_ne` then come from that module, which prints structured reports,
/// so the runner neither renames the calls nor injects its own helpers.
pub(crate) fn imports_std_testing(source: &str) -> bool {
    source.lines().any(|line| {
        let line = line.trim();
        line == "import std.testing;" || line.starts_with("import std.testing ")
    })
}

fn strip_test_attributes(source: &str) -> String {
    let mut out = String::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("#[test]") || trimmed.starts_with("#[should_panic]") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn add_io_effect_to_test_fns(source: &str, test_names: &[String]) -> anyhow::Result<String> {
    let mut out = String::new();
    let mut patched_count = 0usize;

    for line in source.lines() {
        let trimmed = line.trim_start();
        let indent_len = line.len() - trimmed.len();
        let indent = &line[..indent_len];
        if let Some(name) = parse_fn_name(trimmed) {
            if test_names.iter().any(|test_name| test_name == &name) {
                let brace_idx = trimmed.rfind('{').ok_or_else(|| {
                    anyhow::anyhow!(
                        "test function '{}' must keep '{{' on the same line as the signature",
                        name
                    )
                })?;

                let mut prefix = trimmed[..brace_idx].trim_end().to_string();
                if !prefix.contains("->") {
                    prefix.push_str(" -> ()");
                }
                // Assertions panic, so every test function has `panic`.
                if prefix.contains("effects {") {
                    prefix = crate::effects::add_effect_to_signature(&prefix, "panic");
                } else {
                    prefix.push_str(" effects { io, panic }");
                }
                if !prefix.contains("capabilities {") {
                    prefix.push_str(" capabilities { io }");
                }
                let suffix = &trimmed[brace_idx..];

                out.push_str(indent);
                out.push_str(&prefix);
                out.push_str(suffix);
                out.push('\n');
                patched_count += 1;
                continue;
            }
        }

        out.push_str(line);
        out.push('\n');
    }
    if patched_count == 0 {
        anyhow::bail!("did not find any discovered test functions in transformed source");
    }

    Ok(out)
}
fn ensure_std_io_import(source: &str) -> String {
    if source.lines().any(|line| line.trim() == "import std.io;") {
        return source.to_string();
    }

    let mut out = String::new();
    let mut inserted = false;
    for line in source.lines() {
        out.push_str(line);
        out.push('\n');
        if !inserted && line.trim_start().starts_with("module ") {
            out.push_str("import std.io;\n");
            inserted = true;
        }
    }

    if !inserted {
        format!("import std.io;\n{}", out)
    } else {
        out
    }
}

fn rewrite_assert_calls(source: &str) -> String {
    source
        .replace("assert_eq(", "test_assert_eq_internal(")
        .replace("assert_ne(", "test_assert_ne_internal(")
        .replace("assert(", "test_assert_internal(")
}

fn is_fixture_harness_path(path: &Path) -> bool {
    path.components().any(|component| {
        let name = component.as_os_str();
        name == OsStr::new("run-pass")
            || name == OsStr::new("compile-fail")
            || name == OsStr::new("golden")
    })
}

fn collect_aic_files(root: &Path, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    if !root.exists() {
        return Ok(());
    }

    let mut entries = fs::read_dir(root)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.path());

    for entry in entries {
        let path = entry.path();
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default();

        if path.is_dir() {
            if matches!(
                name,
                ".git"
                    | "target"
                    | ".aic"
                    | ".aic-cache"
                    | ".aic-checkpoints"
                    | ".aic-replay"
                    | ".aic-sessions"
            ) {
                continue;
            }
            collect_aic_files(&path, out)?;
            continue;
        }

        if path.extension().and_then(|ext| ext.to_str()) == Some("aic") {
            out.push(path);
        }
    }

    Ok(())
}

const ASSERT_HELPERS: &str = r#"
fn test_assert_internal(cond: Bool) -> () effects { panic } {
    if cond {
        ()
    } else {
        panic("assert failed")
    }
}

fn test_assert_eq_internal[T](left: T, right: T) -> () effects { panic } {
    if left == right {
        ()
    } else {
        panic("assert_eq failed: left != right")
    }
}

fn test_assert_ne_internal[T](left: T, right: T) -> () effects { panic } {
    if left != right {
        ()
    } else {
        panic("assert_ne failed: left == right")
    }
}
"#;

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::{discover_attribute_tests, run_attribute_tests, transform_source_for_test};

    #[test]
    fn discovers_test_and_should_panic_attributes() {
        let source = r#"
#[test]
fn test_addition() -> () { assert_eq(1 + 1, 2); }

#[test]
#[should_panic]
fn test_fails() -> () { assert_eq(1, 2); }
"#;
        let discovered = discover_attribute_tests(source, std::path::Path::new("tests.aic"));
        assert_eq!(discovered.len(), 2);
        assert_eq!(discovered[0].name, "test_addition");
        assert!(!discovered[0].should_panic);
        assert_eq!(discovered[1].name, "test_fails");
        assert!(discovered[1].should_panic);
    }

    #[test]
    fn transform_rewrites_assert_calls_and_injects_main() {
        let source = r#"
#[test]
fn test_addition() -> () {
    assert_eq(1 + 1, 2);
    assert_ne(1, 2);
    assert(true);
}
"#;

        let transformed = transform_source_for_test(source, "test_addition").expect("transform");
        assert!(!transformed.contains("#[test]"));
        assert!(transformed.contains("test_assert_eq_internal("));
        assert!(transformed.contains("test_assert_ne_internal("));
        assert!(transformed.contains("test_assert_internal(true)"));
        assert!(transformed.contains(
            "fn main() -> Int effects { io, fs, net, time, rand, env, proc, concurrency, panic }"
        ));
        // Assertions panic, so the test function gets the `panic` effect.
        assert!(transformed.contains("fn test_addition() -> () effects { io, panic }"));
    }

    #[test]
    fn runs_attribute_tests_with_filter_and_should_panic() {
        let dir = tempdir().expect("tempdir");
        let test_file = dir.path().join("tests.aic");
        fs::write(
            &test_file,
            r#"
#[test]
fn test_addition() -> () {
    assert_eq(1 + 1, 2);
    assert(true);
    assert_ne(1, 2);
}

#[test]
#[should_panic]
fn test_division_by_zero() -> () {
    assert_eq(1, 2);
}
"#,
        )
        .expect("write tests");

        let all = run_attribute_tests(dir.path(), None, 0).expect("run all");
        assert_eq!(all.total, 2, "report={all:#?}");
        assert_eq!(all.failed, 0, "report={all:#?}");

        let filtered = run_attribute_tests(dir.path(), Some("addition"), 0).expect("run filtered");
        assert_eq!(filtered.total, 1, "report={filtered:#?}");
        assert_eq!(filtered.failed, 0, "report={filtered:#?}");
    }

    #[test]
    fn runs_attribute_tests_with_package_local_imports() {
        let dir = tempdir().expect("tempdir");
        fs::write(
            dir.path().join("aic.toml"),
            "[package]\nname = \"sample\"\nmain = \"src/main.aic\"\n",
        )
        .expect("write manifest");
        fs::create_dir_all(dir.path().join("src/pg")).expect("mkdir src");
        fs::create_dir_all(dir.path().join("tests")).expect("mkdir tests");
        fs::write(
            dir.path().join("src/pg/util.aic"),
            "module pg.util;\npub fn answer() -> Int { 42 }\n",
        )
        .expect("write module");
        fs::write(
            dir.path().join("tests/core_tests.aic"),
            r#"
import pg.util;

#[test]
fn test_imported_package_module() -> () {
    assert_eq(answer(), 42);
}
"#,
        )
        .expect("write tests");

        let report = run_attribute_tests(&dir.path().join("tests"), None, 11).expect("run tests");
        assert_eq!(report.total, 1, "report={report:#?}");
        assert_eq!(report.failed, 0, "report={report:#?}");
    }
}
