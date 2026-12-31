use std::fs;
use std::path::{Path, PathBuf};

use liyana::ast::Attribute;
use liyana::attr_test_runner::run_attribute_tests_with_settings;
use liyana::driver::{diagnostics_pretty, has_errors};
use liyana::ir_builder;
use liyana::package_workflow::{is_hidden, is_part_of_package};
use liyana::parser;
use liyana::project_root::{find_manifest_root, project_dir};
use liyana::property_test_runner::run_property_tests_with_settings;
use liyana::spec_files::is_spec_file;
use liyana::test_harness::{run_harness_with_settings, GoldenMode, HarnessMode};
use liyana::test_program::{
    declared_functions, CallRecorder, FunctionId, FunctionIds, RunSettings,
};
use serde::{Deserialize, Serialize};

pub const COVERAGE_REPORT_SCHEMA_VERSION: &str = "2.0";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CoverageCheckResult {
    pub min_pct: f64,
    pub passed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CoverageSummary {
    pub files_total: usize,
    pub functions_total: usize,
    pub functions_covered: usize,
    pub coverage_pct: f64,
}

/// The test run that the numbers come from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CoverageTests {
    pub root: String,
    pub total: usize,
    pub passed: usize,
    /// The tests that failed. The functions that they called count as covered.
    pub failed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CoverageFileReport {
    pub path: String,
    pub functions_total: usize,
    pub functions_covered: usize,
    pub functions: Vec<CoverageFunction>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CoverageFunction {
    pub name: String,
    pub line: usize,
    /// Whether a test called the function.
    pub covered: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CoverageReport {
    pub phase: String,
    pub schema_version: String,
    pub input: String,
    pub tests: CoverageTests,
    pub summary: CoverageSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<CoverageCheckResult>,
    pub files: Vec<CoverageFileReport>,
}

/// Runs the tests of the package of `input`, or of `input` without a package,
/// and reports which functions of `input` they call.
pub fn build_report(
    input: &Path,
    seed: u64,
    offline: bool,
    timeout: u64,
) -> anyhow::Result<CoverageReport> {
    let mut sources = Vec::new();
    for file in collect_source_files(input)? {
        let functions = functions_of_file(&file)?;
        if !functions.is_empty() {
            sources.push((file, functions));
        }
    }

    let recorder = CallRecorder::new(offline);
    let root = find_manifest_root(input).unwrap_or_else(|| input.to_path_buf());
    let settings = RunSettings {
        recorder: Some(recorder.clone()),
        ..RunSettings::with_timeout(timeout)
    };
    let tests = run_tests(project_dir(&root), seed, &settings)?;
    let called = recorder.called();

    let mut files = Vec::with_capacity(sources.len());
    for (file, functions) in sources {
        let functions = functions.into_iter().map(|(id, line)| CoverageFunction {
            covered: called.contains(&id),
            name: id.name,
            line,
        });
        let functions = functions.collect::<Vec<_>>();
        files.push(CoverageFileReport {
            path: render_path(&file),
            functions_total: functions.len(),
            functions_covered: functions.iter().filter(|it| it.covered).count(),
            functions,
        });
    }

    let functions_total = files.iter().map(|file| file.functions_total).sum();
    let functions_covered = files.iter().map(|file| file.functions_covered).sum();
    Ok(CoverageReport {
        phase: "coverage".to_string(),
        schema_version: COVERAGE_REPORT_SCHEMA_VERSION.to_string(),
        input: render_path(input),
        tests,
        summary: CoverageSummary {
            files_total: files.len(),
            functions_total,
            functions_covered,
            coverage_pct: percentage(functions_covered, functions_total),
        },
        check: None,
        files,
    })
}

/// Runs what `liyana test` runs in `root`, except the fixtures that run nothing.
fn run_tests(root: &Path, seed: u64, settings: &RunSettings) -> anyhow::Result<CoverageTests> {
    let golden = GoldenMode::Legacy;
    let reports = [
        run_harness_with_settings(root, HarnessMode::RunPass, golden, settings)?,
        run_attribute_tests_with_settings(root, None, seed, settings)?,
        run_property_tests_with_settings(root, None, seed, settings)?,
    ];
    let cases = reports.iter().flat_map(|report| &report.cases);
    let failed = cases.clone().filter(|case| !case.passed);
    Ok(CoverageTests {
        root: render_path(root),
        total: cases.clone().count(),
        passed: cases.filter(|case| case.passed).count(),
        failed: failed.map(|case| case.file.replace('\\', "/")).collect(),
    })
}

/// The functions of a file except its tests, with their lines.
fn functions_of_file(path: &Path) -> anyhow::Result<Vec<(FunctionId, usize)>> {
    let source = fs::read_to_string(path)?;
    let (program, diagnostics) = parser::parse(&source, &path.to_string_lossy());
    let program = program.filter(|_| !has_errors(&diagnostics));
    let Some(program) = program else {
        anyhow::bail!(
            "cannot count the functions of a file that does not parse\n{}",
            diagnostics_pretty(&diagnostics)
        );
    };
    let mut ids = FunctionIds::default();
    let mut functions = Vec::new();
    for (name, function) in declared_functions(&ir_builder::build(&program).items) {
        let id = ids.next(path, &name);
        let is_test = |attr: &Attribute| matches!(attr.name.as_str(), "test" | "property");
        if !function.attrs.iter().any(is_test) {
            let before = &source[..function.span.start.min(source.len())];
            functions.push((id, before.matches('\n').count() + 1));
        }
    }
    Ok(functions)
}

pub fn apply_threshold(report: &mut CoverageReport, min_pct: f64) {
    let min_pct = round_two(min_pct);
    report.check = Some(CoverageCheckResult {
        min_pct,
        passed: report.summary.coverage_pct + f64::EPSILON >= min_pct,
    });
}

pub fn write_report(path: &Path, report: &CoverageReport) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let encoded = serde_json::to_string_pretty(report)?;
    fs::write(path, encoded)?;
    Ok(())
}

fn collect_source_files(input: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    if input.is_dir() {
        collect_aic_files_recursive(input, &mut files)?;
        files.retain(|file| !fs::read_to_string(file).is_ok_and(|text| is_spec_file(&text)));
    } else if input.is_file() && is_aic_file(input) {
        files.push(input.to_path_buf());
    } else {
        anyhow::bail!("'{}' is no .aic file and no folder", input.display());
    }
    Ok(files)
}

fn collect_aic_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|a| a.path());

    for entry in entries {
        let path = entry.path();
        if is_hidden(&path) || !is_part_of_package(&path) {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if is_test_dir(&path) {
                continue;
            }
            collect_aic_files_recursive(&path, out)?;
        } else if file_type.is_file() && is_aic_file(&path) {
            out.push(path);
        }
    }
    Ok(())
}

/// A folder of tests or of the fixtures of `liyana test`.
fn is_test_dir(path: &Path) -> bool {
    let name = path.file_name().and_then(|part| part.to_str());
    matches!(name, Some("tests" | "run-pass" | "compile-fail" | "golden"))
}

fn is_aic_file(path: &Path) -> bool {
    path.extension().and_then(|part| part.to_str()) == Some("aic")
}

fn render_path(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Ok(cwd) = std::env::current_dir() {
        if let Ok(relative) = canonical.strip_prefix(&cwd) {
            return relative.to_string_lossy().replace('\\', "/");
        }
    }
    canonical.to_string_lossy().replace('\\', "/")
}

fn percentage(covered: usize, total: usize) -> f64 {
    if total == 0 {
        return 100.0;
    }
    round_two(covered as f64 * 100.0 / total as f64)
}

fn round_two(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}
