use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::allocation_limit::Allocations;
use crate::codegen::{LinkOptions, OptimizationLevel};
use crate::cost::Settings;
use crate::diagnostics::Diagnostic;
use crate::driver::{has_errors, run_frontend, run_frontend_without_tests};
use crate::formatter::format_program;
use crate::ir_builder;
use crate::package_workflow::collect_project_sources;
use crate::parser;
use crate::settings;
use crate::test_jobs::run_all;
use crate::test_program::{RunError, RunSettings, TestProgram};
use crate::work_dir::WorkDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessMode {
    All,
    RunPass,
    CompileFail,
    Golden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoldenMode {
    Legacy,
    Update,
    Check,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessCase {
    pub category: String,
    pub file: String,
    pub passed: bool,
    pub details: String,
    /// The report of a failed `std.testing` assertion, read from the test's
    /// panic output (see `parse_assertion_failure`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assertion: Option<AssertionFailure>,
    /// What a test with `#[allocation_limit(N)]` requested, also when it passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allocations: Option<Allocations>,
    /// How the case ended, for `liyana review`.
    #[serde(skip)]
    pub end: CaseEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaseEnd {
    Passed,
    /// The test ran, and it failed.
    #[default]
    Failed,
    /// The test does not compile.
    NotBuilt,
    /// The time limit stopped the test.
    TooLong,
}

impl CaseEnd {
    /// How a case ended whose run has no result because of `error`.
    pub(crate) fn of_error(error: &anyhow::Error) -> Self {
        error
            .downcast_ref::<RunError>()
            .map_or(Self::Failed, Self::of_run_error)
    }

    pub(crate) fn of_run_error(error: &RunError) -> Self {
        match error {
            RunError::TooLong { .. } => Self::TooLong,
            RunError::Io(_) | RunError::TooMuch { .. } => Self::Failed,
        }
    }
}

/// A failed `std.testing` assertion. The module panics with
///
/// ```text
/// assertion failed: <assertion>
///   left: <value>
///   right: <value>
///   message: <text>
/// ```
///
/// where `left` and `right` are present for `assert_eq` and `assert_ne`, and
/// `message` when one was given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssertionFailure {
    /// `assert`, `assert_eq`, `assert_ne` or `fail`.
    pub assertion: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Reads the first `std.testing` assertion report in a test's output.
pub fn parse_assertion_failure(output: &str) -> Option<AssertionFailure> {
    const HEAD: &str = "assertion failed: ";
    let mut lines = output.lines();
    let assertion = lines.by_ref().find_map(|line| {
        let start = line.find(HEAD)?;
        let name = line[start + HEAD.len()..].trim();
        (!name.is_empty() && !name.contains(char::is_whitespace)).then(|| name.to_string())
    })?;
    let mut failure = AssertionFailure {
        assertion,
        left: None,
        right: None,
        message: None,
    };
    for line in lines {
        let Some(field) = line.strip_prefix("  ") else {
            break;
        };
        let Some((key, value)) = field.split_once(": ") else {
            break;
        };
        let slot = match key {
            "left" => &mut failure.left,
            "right" => &mut failure.right,
            "message" => &mut failure.message,
            _ => break,
        };
        *slot = Some(value.to_string());
    }
    Some(failure)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessReport {
    pub root: String,
    pub mode: HarnessMode,
    /// How much clang optimized the test programs.
    pub opt_level: OptimizationLevel,
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub by_category: BTreeMap<String, usize>,
    pub cases: Vec<HarnessCase>,
    /// Clauses, tests and assertions that say nothing. They do not make a test fail.
    #[serde(default)]
    pub warnings: Vec<Diagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replay: Option<ReplayMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayMetadata {
    pub replay_id: String,
    pub artifact_path: String,
    pub seed: u64,
    pub time_ms: String,
    pub mock_no_real_io: bool,
    pub mock_io_capture: bool,
    pub trace_id: Option<String>,
    pub generated_at_ms: u64,
}

pub fn run_harness(root: &Path, mode: HarnessMode) -> anyhow::Result<HarnessReport> {
    run_harness_with_settings(root, mode, GoldenMode::Legacy, &RunSettings::default())
}

pub fn run_harness_with_settings(
    root: &Path,
    mode: HarnessMode,
    golden_mode: GoldenMode,
    settings: &RunSettings,
) -> anyhow::Result<HarnessReport> {
    let root = root.to_path_buf();
    let mut files = Vec::new();
    collect_aic_files(&root, &mut files)?;
    files.sort();

    let mut report = HarnessReport {
        root: root.to_string_lossy().to_string(),
        mode,
        opt_level: settings.opt_level,
        total: 0,
        passed: 0,
        failed: 0,
        by_category: BTreeMap::new(),
        cases: Vec::new(),
        warnings: Vec::new(),
        replay: None,
    };

    let files = files.into_iter().filter_map(|file| {
        let category = classify(&file).filter(|category| mode_matches(mode, category))?;
        Some((file, category))
    });
    let files = files.collect::<Vec<_>>();
    let count = files.len();
    let results = Mutex::new(Vec::new());
    run_all(
        files.into_iter().enumerate(),
        settings.jobs,
        count,
        |(index, (file, category))| {
            let result = match category.as_str() {
                "run-pass" => run_pass_case(&file, settings),
                "compile-fail" => compile_fail_case(&file),
                _ => golden_case(&file, golden_mode),
            };
            let mut results = results.lock().expect("results of the fixtures");
            results.push((index, file, category, result));
            Vec::new()
        },
    )?;
    let mut results = results.into_inner().expect("results of the fixtures");
    results.sort_by_key(|(index, ..)| *index);

    for (_, file, category, result) in results {
        let (passed, details, end) = match result {
            Ok(msg) => (true, msg, CaseEnd::Passed),
            Err(err) => (false, err.to_string(), CaseEnd::of_error(&err)),
        };

        report.total += 1;
        *report.by_category.entry(category.clone()).or_default() += 1;
        if passed {
            report.passed += 1;
        } else {
            report.failed += 1;
        }
        report.cases.push(HarnessCase {
            category,
            file: file.to_string_lossy().to_string(),
            passed,
            details,
            assertion: None,
            allocations: None,
            end,
        });
    }

    Ok(report)
}

fn mode_matches(mode: HarnessMode, category: &str) -> bool {
    match mode {
        HarnessMode::All => true,
        HarnessMode::RunPass => category == "run-pass",
        HarnessMode::CompileFail => category == "compile-fail",
        HarnessMode::Golden => category == "golden",
    }
}

fn classify(path: &Path) -> Option<String> {
    for component in path.components() {
        let name = component.as_os_str().to_string_lossy();
        if name == "run-pass" || name == "compile-fail" || name == "golden" {
            return Some(name.to_string());
        }
    }
    None
}

fn run_pass_case(path: &Path, settings: &RunSettings) -> anyhow::Result<String> {
    let source = fs::read_to_string(path)?;
    let expected = parse_expect_line(&source, "// expect:")
        .ok_or_else(|| anyhow::anyhow!("missing `// expect:` in {}", path.display()))?;

    let front = run_frontend_without_tests(path, settings.frontend_options())?;
    let diagnostics = front.build_diagnostics(&Settings::of_program(&LinkOptions::default()));
    if has_errors(&diagnostics) {
        anyhow::bail!("expected run-pass but got diagnostics: {diagnostics:#?}")
    }

    let work = WorkDir::new("harness")?;
    let program = TestProgram::compile(
        &front,
        path,
        None,
        Vec::new(),
        work.path(),
        "run-pass-bin",
        settings,
    )?;

    let mut command = program.command();
    settings::give(&mut command, "LIYANA_TEST_MODE", "1");
    if settings::var_os("LIYANA_TEST_SEED").is_none() {
        settings::give(&mut command, "LIYANA_TEST_SEED", "0");
    }
    if settings::var_os("LIYANA_TEST_TIME_MS").is_none() {
        settings::give(&mut command, "LIYANA_TEST_TIME_MS", "1767225600000");
    }
    let output = program.output(&mut command)?;
    if !output.status.success() {
        anyhow::bail!(
            "program exited with status {:?}",
            output.status.code().unwrap_or_default()
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let got = stdout
        .trim_end()
        .lines()
        .last()
        .unwrap_or_default()
        .to_string();
    if got != expected {
        anyhow::bail!("expected output `{expected}`, got `{got}`")
    }

    Ok(format!("output={expected}"))
}

fn compile_fail_case(path: &Path) -> anyhow::Result<String> {
    let source = fs::read_to_string(path)?;
    let expected_codes = parse_expect_codes(&source);

    let front = run_frontend(path)?;
    if !has_errors(&front.diagnostics) {
        anyhow::bail!("expected compile-fail but file typechecked")
    }

    if expected_codes.is_empty() {
        return Ok("diagnostics observed".to_string());
    }

    let observed = front
        .diagnostics
        .iter()
        .map(|d| d.code.clone())
        .collect::<Vec<_>>();

    for code in &expected_codes {
        if !observed.iter().any(|d| d == code) {
            anyhow::bail!("missing expected diagnostic {code}; observed={observed:?}")
        }
    }

    Ok(format!("matched diagnostics={}", expected_codes.join(",")))
}

fn golden_case(path: &Path, mode: GoldenMode) -> anyhow::Result<String> {
    let source = fs::read_to_string(path)?;
    let (program, parse_diags) = parser::parse(&source, &path.to_string_lossy());
    if parse_diags.iter().any(|d| d.is_error()) {
        anyhow::bail!("golden parse failed: {:#?}", parse_diags)
    }

    let Some(program) = program else {
        anyhow::bail!("golden parse returned no AST")
    };

    let ir = ir_builder::build(&program);
    let formatted = format_program(&ir);

    let actual = normalize_source(&formatted);
    match mode {
        GoldenMode::Legacy => {
            if normalize_source(&source) != actual {
                anyhow::bail!("golden formatting mismatch")
            }
            Ok("format-stable".to_string())
        }
        GoldenMode::Update => {
            let snapshot_path = golden_snapshot_path(path);
            fs::write(&snapshot_path, &actual)?;
            Ok(format!("snapshot-updated={}", snapshot_path.display()))
        }
        GoldenMode::Check => {
            let snapshot_path = golden_snapshot_path(path);
            let expected = fs::read_to_string(&snapshot_path).map_err(|err| {
                anyhow::anyhow!(
                    "missing golden snapshot {} for {} (run `liyana test {} --mode golden --update-golden`) ({err})",
                    snapshot_path.display(),
                    path.display(),
                    path.parent().unwrap_or_else(|| Path::new(".")).display()
                )
            })?;
            let expected = normalize_source(&expected);
            if expected != actual {
                anyhow::bail!(
                    "golden snapshot mismatch for {}\n  snapshot: {}\n{}",
                    path.display(),
                    snapshot_path.display(),
                    render_golden_diff(&expected, &actual)
                );
            }
            Ok(format!("snapshot-match={}", snapshot_path.display()))
        }
    }
}

fn parse_expect_line(source: &str, marker: &str) -> Option<String> {
    source
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix(marker).map(|s| s.trim().to_string()))
}

fn parse_expect_codes(source: &str) -> Vec<String> {
    source
        .lines()
        .map(str::trim)
        .filter_map(|line| {
            line.strip_prefix("// expect-error:")
                .map(|s| s.trim().to_string())
        })
        .collect()
}

fn golden_snapshot_path(path: &Path) -> PathBuf {
    let mut snapshot_name = OsString::from(path.file_name().unwrap_or_default());
    snapshot_name.push(".golden");
    path.with_file_name(snapshot_name)
}

fn render_golden_diff(expected: &str, actual: &str) -> String {
    let expected_lines: Vec<&str> = expected.lines().collect();
    let actual_lines: Vec<&str> = actual.lines().collect();
    let total = expected_lines.len().max(actual_lines.len());

    let mut diff = String::from("--- expected\n+++ actual\n");
    for line_index in 0..total {
        let expected_line = expected_lines.get(line_index).copied().unwrap_or("<EOF>");
        let actual_line = actual_lines.get(line_index).copied().unwrap_or("<EOF>");
        if expected_line == actual_line {
            continue;
        }
        diff.push_str(&format!(
            "@@ line {} @@\n- {}\n+ {}\n",
            line_index + 1,
            expected_line,
            actual_line
        ));
    }
    diff
}

fn normalize_source(source: &str) -> String {
    let mut normalized = source.replace("\r\n", "\n");
    if !normalized.ends_with('\n') {
        normalized.push('\n');
    }
    normalized
}

/// Adds the `.aic` files of the folder `root`, or `root` when it is a file.
pub(crate) fn collect_aic_files(root: &Path, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    if root.is_file() {
        out.push(root.to_path_buf());
        return Ok(());
    }
    collect_project_sources(root, out)
}

#[cfg(test)]
mod tests {
    use super::{parse_assertion_failure, AssertionFailure};

    #[test]
    fn parses_assertion_reports_from_panic_output() {
        let output = "stdout:\n\nstderr:\nAICore panic: assertion failed: assert_eq\n  left: \"a\\nb\"\n  right: \"c\"\n  message: names differ\nstack backtrace:\n  0: frame\n";
        assert_eq!(
            parse_assertion_failure(output),
            Some(AssertionFailure {
                assertion: "assert_eq".to_string(),
                left: Some("\"a\\nb\"".to_string()),
                right: Some("\"c\"".to_string()),
                message: Some("names differ".to_string()),
            })
        );
        let located = "AICore panic at a_test.aic:4:5: assertion failed: assert\n";
        assert_eq!(
            parse_assertion_failure(located),
            Some(AssertionFailure {
                assertion: "assert".to_string(),
                left: None,
                right: None,
                message: None,
            })
        );
    }

    #[test]
    fn ignores_output_without_an_assertion_report() {
        assert_eq!(
            parse_assertion_failure("AICore panic: index out of bounds\n"),
            None
        );
        assert_eq!(
            parse_assertion_failure("assertion failed: two words\n"),
            None
        );
        assert_eq!(parse_assertion_failure(""), None);
    }
    use std::fs;

    use tempfile::tempdir;

    use super::{run_harness, HarnessMode};

    #[test]
    fn harness_discovers_and_runs_all_categories() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();

        fs::create_dir_all(root.join("run-pass")).expect("mkdir run-pass");
        fs::create_dir_all(root.join("compile-fail")).expect("mkdir compile-fail");
        fs::create_dir_all(root.join("golden")).expect("mkdir golden");

        fs::write(
            root.join("run-pass/ok.aic"),
            "// expect:\nfn main() -> Int {\n    0\n}\n",
        )
        .expect("write run pass");

        fs::write(
            root.join("compile-fail/bad.aic"),
            "// expect-error: E2001\nimport std.io;\n\nfn io_side_effect() -> Unit effects { io } {\n  print_int(1)\n}\n\nfn main() -> Int {\n  io_side_effect();\n  0\n}\n",
        )
        .expect("write compile fail");

        fs::write(
            root.join("golden/fmt.aic"),
            "fn main() -> Int {\n    1\n}\n",
        )
        .expect("write golden");

        let report = run_harness(root, HarnessMode::All).expect("run harness");
        assert_eq!(report.total, 3);
        assert_eq!(report.failed, 0, "report={:#?}", report);
    }

    #[test]
    fn harness_run_pass_uses_deterministic_test_mode_seed_and_time() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir_all(root.join("run-pass")).expect("mkdir run-pass");

        fs::write(
            root.join("run-pass/deterministic_time_rand.aic"),
            concat!(
                "// expect: 42\n",
                "import std.io;\n",
                "import std.time;\n",
                "import std.rand;\n",
                "\n",
                "fn main() -> Int effects { io, time, rand } capabilities { io, time, rand } {\n",
                "    let now = now_ms();\n",
                "    let first = random_int();\n",
                "    seed(0);\n",
                "    let replay = random_int();\n",
                "    if now == 1767225600000 && first == replay {\n",
                "        print_int(42);\n",
                "    } else {\n",
                "        print_int(0);\n",
                "    };\n",
                "    0\n",
                "}\n",
            ),
        )
        .expect("write deterministic run-pass case");

        let report = run_harness(root, HarnessMode::RunPass).expect("run harness");
        assert_eq!(report.total, 1);
        assert_eq!(report.failed, 0, "report={:#?}", report);
    }
}
