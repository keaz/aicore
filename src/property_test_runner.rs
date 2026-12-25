//! `aic test` for functions with `#[property]`.
//!
//! The program makes the values of its parameters: `Arbitrary` of `std.testing` turns
//! choices, which are numbers, into a value of any type. This file only chooses a seed for
//! each run. When the property fails, the program prints the choices of that run, and
//! [`Shrinker`] looks for a shorter list with smaller numbers that still fails. So it needs
//! to know nothing about the types, and a smaller value keeps what its generator promises.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};

use crate::codegen::EditedSource;
use crate::diagnostics::{Diagnostic, Severity};
use crate::driver::{has_errors, run_frontend_with_options};
use crate::effects::every_effect_clause;
use crate::project_root::{package_cache_root, path_in_project};
use crate::test_functions::{TestFile, TestKind};
use crate::test_harness::{collect_aic_files, HarnessCase, HarnessMode, HarnessReport};
use crate::test_program::{RunError, RunSettings, TestProgram};
use crate::work_dir::WorkDir;

const PROPERTY_CATEGORY: &str = "property-test";
const DEFAULT_ITERATIONS: usize = 100;
/// How often a failing property runs again to find a smaller counterexample. Most need
/// about 100 runs, and lists of structs with texts up to 800.
const MAX_SHRINK_RUNS: usize = 2000;
/// How much the report of a failure shows of a value, and of the message of a panic.
const MAX_SHOWN_CHARS: usize = 2000;
/// The line before each text that `testing.property_choices` and `property_value` print.
const REPORT_MARKER: &str = "aic-property\n";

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
struct PropertyCase {
    file: PathBuf,
    name: String,
    iterations: usize,
    params: Vec<PropertyParam>,
    discovery_error: Option<String>,
}

#[derive(Debug, Clone)]
struct PropertyParam {
    name: String,
    /// The type as the program writes it.
    ty: String,
}

/// The values of one run.
#[derive(Debug, Clone)]
struct PropertyValues {
    /// The choices that make them.
    choices: Vec<u64>,
    texts: Vec<String>,
}

#[derive(Debug)]
struct PropertyBinary {
    // The folder of `program` goes away with this value.
    work: WorkDir,
    program: TestProgram,
}

/// A property that failed or that cannot run.
struct CaseFailure {
    details: String,
    /// What the failing run wrote to the standard error.
    stderr: String,
}

impl From<anyhow::Error> for CaseFailure {
    fn from(error: anyhow::Error) -> Self {
        Self {
            details: error.to_string(),
            stderr: String::new(),
        }
    }
}

impl From<std::io::Error> for CaseFailure {
    fn from(error: std::io::Error) -> Self {
        anyhow::Error::from(error).into()
    }
}

#[derive(Debug)]
enum PropertyRunFailure {
    Exited(Output),
    /// The program did not run, or it was stopped.
    NoResult(RunError),
}

pub fn run_property_tests(
    root: &Path,
    filter: Option<&str>,
    seed: u64,
) -> anyhow::Result<HarnessReport> {
    run_property_tests_with_settings(root, filter, seed, &RunSettings::default())
}

pub fn run_property_tests_with_settings(
    root: &Path,
    filter: Option<&str>,
    seed: u64,
    settings: &RunSettings,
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
        discovered.extend(discover_property_tests(&source, &file));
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
    let results = Arc::new(Mutex::new(
        Vec::<(PropertyCase, Result<String, CaseFailure>)>::new(),
    ));

    let mut handles = Vec::new();
    for _ in 0..worker_count {
        let queue = Arc::clone(&queue);
        let results = Arc::clone(&results);
        let settings = settings.clone();
        handles.push(std::thread::spawn(move || loop {
            let next = {
                let mut lock = queue.lock().expect("queue lock poisoned");
                lock.pop_front()
            };

            let Some(case) = next else {
                break;
            };

            let result = run_property_case(&case, seed, &settings);

            let mut lock = results.lock().expect("results lock poisoned");
            lock.push((case, result));
        }));
    }

    for handle in handles {
        handle
            .join()
            .map_err(|_| anyhow::anyhow!("property test worker thread panicked"))?;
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

    for (case, result) in finished {
        report.total += 1;
        *report
            .by_category
            .entry(PROPERTY_CATEGORY.to_string())
            .or_default() += 1;

        let passed = result.is_ok();
        let (details, assertion) = match result {
            Ok(details) => {
                report.passed += 1;
                (details, None)
            }
            Err(CaseFailure { details, stderr }) => {
                report.failed += 1;
                let assertion = crate::test_harness::parse_assertion_failure(&stderr);
                (details, assertion)
            }
        };
        report.cases.push(HarnessCase {
            category: PROPERTY_CATEGORY.to_string(),
            file: format!("{}::{}", case.file.to_string_lossy(), case.name),
            passed,
            details,
            assertion,
        });
    }

    Ok(report)
}

fn run_property_case(
    case: &PropertyCase,
    seed: u64,
    settings: &RunSettings,
) -> Result<String, CaseFailure> {
    if let Some(message) = &case.discovery_error {
        return Err(anyhow::anyhow!("property discovery failed: {message}").into());
    }

    let source = fs::read_to_string(&case.file)?;
    let transformed = transform_source_for_property_case(&source, case);
    let binary = compile_property_case(&case.file, &transformed, settings)?;

    let case_seed = compute_case_seed(seed, &case.file, &case.name);

    for iteration in 0..case.iterations {
        let run = PropertyRun {
            program: &binary.program,
            seed: case_seed.wrapping_add(iteration as u64),
            arguments: case.params.len(),
        };
        let from_seed = run.seed_text();
        let Err(failure) = run.check(&from_seed) else {
            continue;
        };
        let found = run.values(&from_seed);
        let shrunk = match failure {
            PropertyRunFailure::Exited(_) => found.as_ref().map(|found| run.shrink(found)),
            // Each smaller value could take as long again.
            PropertyRunFailure::NoResult(_) => found.clone(),
        };
        let failure = match (&failure, &shrunk) {
            // The report has to belong to the values that it stands next to.
            (PropertyRunFailure::Exited(_), Some(shrunk)) => {
                let of_shrunk = run.check(&choices_text(&shrunk.choices)).err();
                let of_shrunk = of_shrunk.filter(|it| matches!(it, PropertyRunFailure::Exited(_)));
                of_shrunk.unwrap_or(failure)
            }
            _ => failure,
        };
        let hint = shrunk.as_ref().and_then(|values| {
            let hint = binary.debug_hint(&transformed.text, &case.params, values, settings)?;
            Some(format!(" hint={hint}"))
        });
        return Err(CaseFailure {
            details: format!(
                "iteration={iteration} seed={} counterexample={} shrunk={} failure={}{}",
                run.seed,
                render_values(&case.params, found.as_ref()),
                render_values(&case.params, shrunk.as_ref()),
                format_failure(&failure),
                hint.unwrap_or_default()
            ),
            stderr: match failure {
                PropertyRunFailure::Exited(output) => {
                    String::from_utf8_lossy(&output.stderr).into_owned()
                }
                PropertyRunFailure::NoResult(_) => String::new(),
            },
        });
    }

    Ok(format!(
        "passed iterations={} seed={}",
        case.iterations, case_seed
    ))
}

fn compile_property_case(
    file: &Path,
    transformed: &EditedSource,
    settings: &RunSettings,
) -> anyhow::Result<PropertyBinary> {
    let work = create_harness_temp_dir(file, "aicore-property-test")?;

    let test_file = work.path().join("property_case.aic");
    fs::write(&test_file, &transformed.text)?;

    let front = run_frontend_with_options(&test_file, settings.frontend_options())?;
    if has_errors(&front.diagnostics) {
        anyhow::bail!(
            "property test typecheck failed: {}",
            render_errors(&front.diagnostics)
        );
    }

    let program = TestProgram::compile(
        &front,
        file,
        Some(transformed),
        work.path(),
        "property-test-bin",
        settings,
    )?;

    Ok(PropertyBinary { work, program })
}

impl PropertyBinary {
    /// How the first value that shows only its type gets a text. The compiler knows which
    /// part of the type has no `Debug`, and what to write there.
    fn debug_hint(
        &self,
        transformed: &str,
        params: &[PropertyParam],
        values: &PropertyValues,
        settings: &RunSettings,
    ) -> Option<String> {
        let shown = params.iter().zip(&values.texts);
        let is_hidden = |text: &str| text.starts_with('<') && text.ends_with('>');
        let hidden = { shown }.filter(|(_, text)| is_hidden(text));
        let functions: String = hidden
            .enumerate()
            .map(|(index, (PropertyParam { ty, .. }, _))| {
                format!("fn property_shown_{index}(it: {ty}) -> String {{ it.debug() }}\n")
            })
            .collect();
        if functions.is_empty() {
            return None;
        }
        let file = self.work.path().join("property_hint.aic");
        fs::write(&file, format!("{transformed}{functions}")).ok()?;
        let front = run_frontend_with_options(&file, settings.frontend_options()).ok()?;
        let mut errors = { front.diagnostics.iter() }.filter(|it| it.severity == Severity::Error);
        let reason = errors.find_map(|it| it.help.first())?;
        Some(format!("no `Debug` shows a value: {reason}"))
    }
}

fn create_harness_temp_dir(case_file: &Path, prefix: &str) -> anyhow::Result<WorkDir> {
    let base = package_cache_root(case_file).unwrap_or_else(std::env::temp_dir);
    let parent = base.join("harness").join(prefix);
    Ok(WorkDir::create_in(&parent, prefix)?)
}

/// The runs of the program with one seed.
struct PropertyRun<'a> {
    program: &'a TestProgram,
    seed: u64,
    /// The number of parameters of the property.
    arguments: usize,
}

impl PropertyRun<'_> {
    /// What `testing.gen_from_text` reads as the seed.
    fn seed_text(&self) -> String {
        format!("seed {}", self.seed as i64)
    }

    /// Runs the property with the choices that `source` stands for.
    fn check(&self, source: &str) -> Result<(), PropertyRunFailure> {
        self.output(source, false).map(|_| ())
    }

    /// The values that the property gets for `source`. `None` when the generators fail.
    fn values(&self, source: &str) -> Option<PropertyValues> {
        read_values(&self.output(source, true).ok()?, self.arguments)
    }

    fn shrink(&self, found: &PropertyValues) -> PropertyValues {
        let mut best = found.clone();
        let mut is_stopped = false;
        let shrinker = Shrinker::new(&found.choices, |choices: &[u64]| {
            if is_stopped {
                return None;
            }
            let source = choices_text(choices);
            if let PropertyRunFailure::NoResult(_) = self.check(&source).err()? {
                // This is another failure, and the next one could take as long.
                is_stopped = true;
                return None;
            }
            best = self.values(&source)?;
            Some(best.choices.clone())
        });
        let choices = shrinker.run();
        // The last failing list was not always a simpler one.
        self.values(&choices_text(&choices)).unwrap_or(best)
    }

    /// The bytes on the standard output of a run without a failure.
    fn output(&self, source: &str, only_values: bool) -> Result<Vec<u8>, PropertyRunFailure> {
        let mut command = self.program.command();
        command.env("AIC_PROP_SOURCE", source);
        if only_values {
            command.env("AIC_PROP_VALUES", "1");
        }
        command.env("AIC_TEST_MODE", "1");
        command.env("AIC_TEST_SEED", self.seed.to_string());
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

        match self.program.output(&mut command) {
            Ok(output) if output.status.success() => Ok(output.stdout),
            Ok(output) => Err(PropertyRunFailure::Exited(output)),
            Err(error) => Err(PropertyRunFailure::NoResult(error)),
        }
    }
}

/// The choices as `testing.gen_from_text` reads them: an `Int` has the same 64 bits.
fn choices_text(choices: &[u64]) -> String {
    let numbers: Vec<_> = choices.iter().map(|it| (*it as i64).to_string()).collect();
    numbers.join(" ")
}

/// Reads what `testing.property_choices` and then `count` calls of `testing.property_value`
/// print. A `drop` method can print more before and after each of them.
fn read_values(stdout: &[u8], count: usize) -> Option<PropertyValues> {
    let mut rest = stdout;
    let choices = std::str::from_utf8(next_report(&mut rest)?).ok()?;
    let choices = choices.split_whitespace().map(|it| it.parse::<i64>().ok());
    let choices = choices
        .map(|it| it.map(|it| it as u64))
        .collect::<Option<_>>()?;
    let mut texts = Vec::new();
    for _ in 0..count {
        let size = std::str::from_utf8(next_report(&mut rest)?).ok()?;
        let (text, after) = rest.split_at_checked(size.parse().ok()?)?;
        texts.push(String::from_utf8_lossy(text).into_owned());
        rest = after;
    }
    Some(PropertyValues { choices, texts })
}

/// The line after the next [`REPORT_MARKER`]. `rest` goes to the line after it.
fn next_report<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let marker = REPORT_MARKER.as_bytes();
    let start = rest.windows(marker.len()).position(|it| it == marker)?;
    let after = &rest[start + marker.len()..];
    let end = after.iter().position(|byte| *byte == b'\n')?;
    *rest = &after[end + 1..];
    Some(&after[..end])
}

/// `{count: 3, name: "a"}`.
fn render_values(params: &[PropertyParam], values: Option<&PropertyValues>) -> String {
    let Some(values) = values else {
        return "<no values: a generator fails>".to_string();
    };
    let shown = params.iter().zip(&values.texts);
    let shown: Vec<_> = shown
        .map(|(param, text)| format!("{}: {}", param.name, truncate_text(text, MAX_SHOWN_CHARS)))
        .collect();
    format!("{{{}}}", shown.join(", "))
}

fn render_errors(diagnostics: &[Diagnostic]) -> String {
    let errors = diagnostics
        .iter()
        .filter(|it| it.severity == Severity::Error);
    let errors: Vec<_> = errors
        .map(|error| {
            let help = error.help.iter().map(|help| format!("; help: {help}"));
            let help: String = help.collect();
            format!("error[{}]: {}{help}", error.code, error.message)
        })
        .collect();
    errors.join("\n")
}

fn format_failure(failure: &PropertyRunFailure) -> String {
    let output = match failure {
        PropertyRunFailure::Exited(output) => output,
        PropertyRunFailure::NoResult(error) => return error.to_string(),
    };
    let status = output
        .status
        .code()
        .map(|code| code.to_string())
        .unwrap_or_else(|| "signal".to_string());
    let stdout = truncate_text(&String::from_utf8_lossy(&output.stdout), 256);
    let stderr = without_backtrace(&String::from_utf8_lossy(&output.stderr));
    let stderr = truncate_text(&stderr, MAX_SHOWN_CHARS);
    format!("status={status} stdout={stdout:?} stderr={stderr:?}")
}

/// `stderr` without the lines that `aic_rt_print_backtrace` writes after the message of a
/// panic: they hold addresses of the program that `aic test` made, and no place in the file.
fn without_backtrace(stderr: &str) -> String {
    let mut is_frame = false;
    let kept = stderr.split_inclusive('\n').filter(|line| {
        let number = line.trim_start().split(':').next().unwrap_or_default();
        is_frame = line.starts_with("stack backtrace:")
            || is_frame && line.starts_with("  ") && number.parse::<usize>().is_ok();
        !is_frame
    });
    kept.collect()
}

fn truncate_text(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let mut out = String::new();
    for _ in 0..max_chars {
        let Some(ch) = chars.next() else {
            return out;
        };
        out.push(ch);
    }
    if chars.next().is_some() {
        out.push_str("...");
    }
    out
}

/// Looks for the simplest list of choices that `still_fails`, which returns the choices
/// that a run really used, or `None` when the property holds. A shorter list is simpler,
/// and so is a smaller number at the first place where two lists differ.
struct Shrinker<F> {
    best: Vec<u64>,
    tried: BTreeSet<Vec<u64>>,
    runs_left: usize,
    still_fails: F,
}

impl<F: FnMut(&[u64]) -> Option<Vec<u64>>> Shrinker<F> {
    fn new(choices: &[u64], still_fails: F) -> Self {
        Self {
            best: without_end_zeros(choices.to_vec()),
            tried: BTreeSet::new(),
            runs_left: MAX_SHRINK_RUNS,
            still_fails,
        }
    }

    fn run(mut self) -> Vec<u64> {
        loop {
            let before = self.best.clone();
            self.change_blocks(|list, block| {
                list.drain(block);
            });
            self.lower_numbers();
            if self.best == before {
                // Only numbers that have to change together are left. Before, this pass
                // would take many runs and find little.
                self.change_blocks(|list, block| list[block].fill(0));
            }
            if self.best == before || self.runs_left == 0 {
                return self.best;
            }
        }
    }

    /// Whether the property still fails with `list`, which is the best one then.
    fn try_list(&mut self, list: Vec<u64>) -> bool {
        let list = without_end_zeros(list);
        if self.runs_left == 0 || !self.is_simpler(&list) || !self.tried.insert(list.clone()) {
            return false;
        }
        self.runs_left -= 1;
        let used = (self.still_fails)(&list).map(without_end_zeros);
        // A shorter list can lead to other parts, which need more numbers.
        let Some(used) = used.filter(|used| self.is_simpler(used)) else {
            return false;
        };
        self.best = used;
        true
    }

    fn is_simpler(&self, list: &[u64]) -> bool {
        (list.len(), list) < (self.best.len(), &self.best)
    }

    /// Tries `change` with the big blocks first, and from the end of the list, because the
    /// first numbers say what the later ones mean. An item of a list can have any number of
    /// choices, so the small sizes that are no power of two come last.
    fn change_blocks(&mut self, change: impl Fn(&mut Vec<u64>, std::ops::Range<usize>)) {
        let biggest = self.best.len().next_power_of_two();
        let halves = std::iter::successors(Some(biggest), |size| Some(size / 2));
        for size in halves.take_while(|size| *size > 0).chain([3, 5, 6, 7]) {
            let step = if size <= 8 { 1 } else { size };
            let mut end = self.best.len();
            while end >= size {
                let mut list = self.best.clone();
                change(&mut list, end - size..end);
                end = match self.try_list(list) {
                    true => end.min(self.best.len()),
                    false => end - step.min(end),
                };
                if end == 0 {
                    break;
                }
            }
        }
    }

    /// Looks for the smallest number at each place: 0, or the end of a binary search.
    fn lower_numbers(&mut self) {
        let mut at = 0;
        while at < self.best.len() {
            let mut holds_with = None;
            while let Some(fails_with) = self.best.get(at).copied() {
                let next = match holds_with {
                    None => 0,
                    Some(low) => low + (fails_with - low) / 2,
                };
                if next >= fails_with || holds_with == Some(next) {
                    break;
                }
                let mut list = self.best.clone();
                list[at] = next;
                if !self.try_list(list) {
                    holds_with = Some(next);
                }
            }
            at += 1;
        }
    }
}

/// After the end of the list all choices are 0.
fn without_end_zeros(mut choices: Vec<u64>) -> Vec<u64> {
    while choices.last() == Some(&0) {
        choices.pop();
    }
    choices
}

fn discover_property_tests(source: &str, file: &Path) -> Vec<PropertyCase> {
    let tests = TestFile::new(source);
    let mut out = Vec::new();
    for test in tests.functions() {
        let TestKind::Property { iterations } = test.kind else {
            continue;
        };
        let typed_params = parse_property_parameters(&test.signature).map(|params| {
            let params = params.into_iter();
            params
                .map(|(name, ty)| PropertyParam { name, ty })
                .collect()
        });
        let (params, discovery_error) = match typed_params {
            Ok(params) => (params, None),
            Err(err) => (Vec::new(), Some(err)),
        };
        out.push(PropertyCase {
            file: file.to_path_buf(),
            name: test.name.clone(),
            iterations: iterations.unwrap_or(DEFAULT_ITERATIONS),
            params,
            discovery_error,
        });
    }
    out
}

/// The names and types of the parameters in the signature of a function.
fn parse_property_parameters(signature: &str) -> Result<Vec<(String, String)>, String> {
    let open_index = signature
        .find('(')
        .ok_or_else(|| "property function signature missing '('".to_string())?;
    let params_start = open_index + 1;

    let mut depth = 1i32;
    let mut params_end = None;
    for (offset, ch) in signature[params_start..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    params_end = Some(params_start + offset);
                    break;
                }
            }
            _ => {}
        }
    }

    let params_end =
        params_end.ok_or_else(|| "property function signature missing ')'".to_string())?;
    let params_raw = &signature[params_start..params_end];

    let mut params = Vec::new();
    for part in split_top_level(params_raw, ',') {
        let segment = part.trim();
        if segment.is_empty() {
            continue;
        }
        let Some(colon_index) = segment.find(':') else {
            return Err(format!(
                "parameter `{segment}` is missing a type annotation"
            ));
        };

        let raw_name = segment[..colon_index].trim();
        let param_name = raw_name
            .strip_prefix("mut ")
            .map(str::trim)
            .unwrap_or(raw_name)
            .to_string();
        if param_name.is_empty() {
            return Err("parameter name must not be empty".to_string());
        }

        let raw_ty = segment[colon_index + 1..].trim().to_string();
        if raw_ty.is_empty() {
            return Err(format!("parameter `{param_name}` is missing a type"));
        }

        params.push((param_name, raw_ty));
    }

    Ok(params)
}

fn split_top_level(raw: &str, delimiter: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut square_depth = 0i32;
    let mut round_depth = 0i32;
    let mut brace_depth = 0i32;

    for ch in raw.chars() {
        match ch {
            '[' => square_depth += 1,
            ']' => square_depth -= 1,
            '(' => round_depth += 1,
            ')' => round_depth -= 1,
            '{' => brace_depth += 1,
            '}' => brace_depth -= 1,
            _ => {}
        }

        if ch == delimiter && square_depth == 0 && round_depth == 0 && brace_depth == 0 {
            parts.push(current.trim().to_string());
            current.clear();
            continue;
        }

        current.push(ch);
    }

    if !current.trim().is_empty() {
        parts.push(current.trim().to_string());
    }

    parts
}

fn transform_source_for_property_case(source: &str, case: &PropertyCase) -> EditedSource {
    let tests = TestFile::new(source);
    let mut program = tests.runnable(&["std.io", "std.env", "std.testing"]);
    let test = tests.functions().iter().find(|it| it.name == case.name);
    let every_effect = every_effect_clause(test.map_or("", |it| it.signature.as_str()));
    let mut values = String::new();
    for (index, PropertyParam { ty, .. }) in case.params.iter().enumerate() {
        values.push_str(&format!(
            "    let property_value_{index}: {ty} = testing.Arbitrary::arbitrary::[{ty}](&mut property_gen);\n"
        ));
    }
    let count = case.params.len();
    let shown = |index| format!("        testing.property_value(property_value_{index});\n");
    let shown: String = (0..count).map(shown).collect();
    let args: Vec<_> = (0..count)
        .map(|it| format!("property_value_{it}"))
        .collect();
    let args = args.join(", ");
    program.text.push_str(&format!(
        r#"
fn main() -> Int {every_effect} {{
    let property_source = match env.get("AIC_PROP_SOURCE") {{
        Ok(text) => text,
        Err(_) => "",
    }};
    let property_is_shown = match env.get("AIC_PROP_VALUES") {{
        Ok(_) => true,
        Err(_) => false,
    }};
    let mut property_gen = testing.gen_from_text(property_source);
{values}
    if property_is_shown {{
        testing.property_choices(&property_gen);
{shown}        return 0;
    }};
    {}({args});
    0
}}
"#,
        case.name
    ));
    program
}

/// A failure must come back on another machine, and when the path is written in
/// another way, so the seed depends on the path in the project.
fn compute_case_seed(seed: u64, file: &Path, name: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    seed.hash(&mut hasher);
    path_in_project(file)
        .unwrap_or_else(|_| file.to_string_lossy().into_owned())
        .hash(&mut hasher);
    name.hash(&mut hasher);
    hasher.finish()
}

fn is_fixture_harness_path(path: &Path) -> bool {
    path.components().any(|component| {
        let name = component.as_os_str();
        name == OsStr::new("run-pass")
            || name == OsStr::new("compile-fail")
            || name == OsStr::new("golden")
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::{
        discover_property_tests, parse_property_parameters, read_values, run_property_tests,
        without_backtrace, Shrinker, MAX_SHRINK_RUNS,
    };
    use crate::test_harness::HarnessReport;

    fn run_file(source: &str) -> HarnessReport {
        let dir = tempdir().expect("tempdir");
        fs::write(dir.path().join("properties.aic"), source).expect("write property tests");
        run_property_tests(dir.path(), None, 7).expect("run property tests")
    }

    /// The details of the property `name`, which fails.
    fn failure<'a>(report: &'a HarnessReport, name: &str) -> &'a str {
        let ending = format!("::{name}");
        let case = report.cases.iter().find(|it| it.file.ends_with(&ending));
        let case = case.unwrap_or_else(|| panic!("no case {name}: {report:#?}"));
        assert!(!case.passed, "{case:#?}");
        &case.details
    }

    /// The items of a list that choices describe: 1 for one more item, then its value.
    fn items_of(choices: &[u64]) -> (Vec<u64>, Vec<u64>) {
        let mut left = choices.iter().copied();
        let (mut used, mut items) = (Vec::new(), Vec::new());
        loop {
            let has_more = left.next().unwrap_or(0).min(1);
            used.push(has_more);
            if has_more == 0 {
                return (used, items);
            }
            let item = left.next().unwrap_or(0).min(200);
            used.push(item);
            items.push(item);
        }
    }

    #[test]
    fn shrinking_finds_the_shortest_list_with_the_smallest_numbers() {
        let shrink = |choices: &[u64], fails: fn(&[u64]) -> bool| {
            let shrinker = Shrinker::new(choices, |choices: &[u64]| {
                let (used, items) = items_of(choices);
                fails(&items).then_some(used)
            });
            items_of(&shrinker.run()).1
        };
        let start = [1, 7, 1, 150, 1, 0, 1, 90, 1, 3, 0];
        assert_eq!(
            shrink(&start, |items| items.iter().any(|it| *it > 41)),
            [42]
        );
        assert_eq!(shrink(&start, |items| items.len() > 2), [0, 0, 0]);
        assert_eq!(
            shrink(&start, |items| items.iter().sum::<u64>() > 200),
            [111, 90]
        );
        assert_eq!(shrink(&start, |items| !items.is_sorted()), [1, 0]);
        // It ends with the start when nothing simpler fails.
        assert_eq!(
            shrink(&start, |items| items == [7, 150, 0, 90, 3]),
            [7, 150, 0, 90, 3]
        );
    }

    /// A list of lines, each with a text, a size and a count, as `Arbitrary` makes them.
    fn lines_of(choices: &[u64]) -> (Vec<u64>, Vec<(usize, u64, u64)>) {
        let mut left = choices.iter().copied();
        let mut used = Vec::new();
        let mut next = |last: u64| {
            let choice = left.next().unwrap_or(0).min(last);
            used.push(choice);
            choice
        };
        let mut lines = Vec::new();
        while lines.len() < 8 && next(1) == 1 {
            let mut letters = 0;
            while letters < 12 && next(1) == 1 {
                next(94);
                letters += 1;
            }
            lines.push((letters, next(1), next(100)));
        }
        (used, lines)
    }

    #[test]
    fn shrinking_ends_with_the_same_lines_for_each_start() {
        let mut random = 1u64;
        for start in 0..300 {
            // Eight lines with up to 12 letters each, and two or more large ones.
            let mut choices = Vec::new();
            for line in 0..8 {
                choices.push(1);
                let mut below = |count: u64| {
                    random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
                    (random >> 33) % count
                };
                let letters = below(13);
                for _ in 0..letters {
                    choices.extend([1, below(95)]);
                }
                if letters < 12 {
                    choices.push(0);
                }
                let size = if line % 4 == 1 { 1 } else { below(2) };
                choices.extend([size, 5 + below(96)]);
            }
            let mut runs = 0;
            let shrinker = Shrinker::new(&choices, |choices: &[u64]| {
                runs += 1;
                let (used, lines) = lines_of(choices);
                let large = lines.iter().filter(|it| it.1 == 1 && it.2 > 4);
                (large.count() > 1).then_some(used)
            });
            let lines = lines_of(&shrinker.run()).1;
            assert_eq!(lines, [(0, 1, 5), (0, 1, 5)], "start {start}: {choices:?}");
            assert!(runs < MAX_SHRINK_RUNS, "start {start}: {runs}");
        }
    }

    #[test]
    fn shrinking_changes_numbers_together() {
        let shrinker = Shrinker::new(&[93, 93], |choices: &[u64]| {
            let mut both = choices.to_vec();
            both.resize(2, 0);
            (both[0] == both[1]).then_some(both)
        });
        assert_eq!(shrinker.run(), Vec::<u64>::new());
    }

    #[test]
    fn shrinking_ends_after_a_number_of_runs() {
        let mut runs = 0;
        let start: Vec<u64> = (1..2000).collect();
        let shrinker = Shrinker::new(&start, |choices: &[u64]| {
            runs += 1;
            (choices.len() % 7 == 3).then(|| choices.to_vec())
        });
        shrinker.run();
        assert!(runs <= MAX_SHRINK_RUNS, "{runs}");
    }

    #[test]
    fn values_can_have_any_text_and_output_around_them() {
        let text = "a\naic-property\n9";
        let output = "made a value\naic-property\n3 -1 0 \ndropped\naic-property\n16\n";
        let output = format!("{output}{text}\ndropped\naic-property\n0\n\n");
        let read = |count| read_values(output.as_bytes(), count);
        let values = read(2).expect("values");
        assert_eq!(values.choices, [3, u64::MAX, 0]);
        assert_eq!(values.texts, [text, ""]);
        assert!(read(3).is_none());
        assert!(read_values(b"", 0).is_none());
        assert!(read_values(b"aic-property\n1 \naic-property\n9\nab\n", 1).is_none());
    }

    #[test]
    fn properties_get_values_of_all_types_with_arbitrary() {
        let report = run_file(
            r#"
import std.iterator;
import std.string;
import std.vec;

#[derive(Debug, Arbitrary)]
enum Size { Small, Large }

#[derive(Debug, Arbitrary)]
struct Line { name: String, size: Size, count: UInt8 }

#[property(iterations = 20)]
fn prop_lists_and_options(all: Vec[Int], one: Option[String], pair: (Vec[Bool], Char)) -> () {
    assert(all.len() <= 8 && pair.0.len() <= 8);
}

#[property(iterations = 20)]
fn prop_derived(line: Line, lines: Vec[Line], result: Result[Line, Size]) -> () {
    assert(string.char_count(line.name) <= 12);
}

#[property]
fn prop_two_large(lines: Vec[Line]) -> () {
    let mut large = 0;
    for line in lines { if line.size == Large() && line.count > 4u8 { large += 1; }; };
    assert(large < 2);
}

#[property(iterations = 400)]
fn prop_below(a: Int, b: Option[Int]) -> () {
    assert(a > -20 || b.unwrap_or(0) < 7);
}
"#,
        );
        assert_eq!((report.total, report.failed), (4, 2), "{report:#?}");
        let line = "Line { name: \"\", size: Large, count: 5 }";
        let shrunk = format!("shrunk={{lines: [{line}, {line}]}} failure=status=");
        let details = failure(&report, "prop_two_large");
        assert!(details.contains(&shrunk), "{details}");
        assert!(
            details.contains("counterexample={lines: [Line { name: "),
            "{details}"
        );
        let details = failure(&report, "prop_below");
        assert!(details.contains("shrunk={a: -20, b: Some(7)}"), "{details}");
    }

    #[test]
    fn values_at_the_edges_shrink_to_small_ones() {
        // Each run of this test has other seeds, because they depend on the path.
        let report = run_file(
            r#"
import std.string;
#[property(iterations = 1000)] fn prop_below(a: Int) -> () { assert(a < 100000); }
#[property(iterations = 1000)] fn prop_above(a: Int) -> () { assert(a > -100000); }
#[property(iterations = 1000)] fn prop_wide(a: Int128) -> () { assert(a > -100000i128); }
#[property(iterations = 1000)] fn prop_float(a: Float) -> () { assert(a < 100000.0); }
#[property(iterations = 1000)] fn prop_text(s: String) -> () { assert_eq(string.byte_length(s), string.char_count(s)); }
#[property(iterations = 1000)]
fn prop_sum(a: Int, b: Int) -> () {
    assert_eq(a + b, b + a);
}
/// The large numbers hold, so -3 must not become one of them.
#[property(iterations = 1000)] fn prop_small(a: Int) -> () { assert(a > -3 || a < -200); }
"#,
        );
        assert_eq!((report.total, report.failed), (7, 7), "{report:#?}");
        let shrunk = [
            ("prop_below", "{a: 100000}"),
            ("prop_above", "{a: -100000}"),
            ("prop_wide", "{a: -100000}"),
            ("prop_float", "{a: 100000.0}"),
            ("prop_text", "{s: \"é\"}"),
            ("prop_small", "{a: -3}"),
        ];
        for (name, values) in shrunk {
            let details = failure(&report, name);
            let shrunk = format!(" shrunk={values} failure=");
            assert!(details.contains(&shrunk), "{details}");
        }
        // The report says which values make which operation of the file fail.
        let details = failure(&report, "prop_sum");
        assert!(details.contains("panic at 10:15: "), "{details}");
        assert!(details.contains("Int addition overflows"), "{details}");
        assert!(details.contains(" shrunk={a: "), "{details}");
    }

    #[test]
    fn a_property_without_values_says_why() {
        let report = run_file(
            r#"
import std.testing;
struct Hidden { n: Int }
impl Arbitrary[Hidden] { fn arbitrary(gen: RefMut[Gen]) -> Hidden { Hidden { n: gen.int_in(0, 9) } } }
struct Broken { n: Int }
impl Arbitrary[Broken] { fn arbitrary(gen: RefMut[Gen]) -> Broken { Broken { n: 1 / (gen.int_in(0, 9) * 0) } } }
struct Plain { n: Int }

#[property]
fn prop_hidden(h: Hidden) -> () effects { panic } { assert(h.n < 3); }

#[property]
fn prop_broken(b: Broken) -> () effects { panic } { assert(true); }

#[property]
fn prop_plain(p: Plain) -> () effects { panic } { assert(true); }
"#,
        );
        assert_eq!((report.total, report.failed), (3, 3), "{report:#?}");
        let details = failure(&report, "prop_hidden");
        assert!(details.contains("shrunk={h: <Hidden>}"), "{details}");
        let (_, hint) = details.split_once(" hint=").expect("a hint");
        assert!(hint.contains("`#[derive(Debug)]`"), "{hint}");
        assert!(hint.contains("'Hidden'"), "{hint}");
        let details = failure(&report, "prop_broken");
        assert!(
            details.contains("counterexample=<no values: a generator fails>"),
            "{details}"
        );
        let details = failure(&report, "prop_plain");
        assert!(
            details.starts_with("property test typecheck failed: error[E1258]"),
            "{details}"
        );
        assert!(details.contains("#[derive(Arbitrary)]"), "{details}");
    }

    #[test]
    fn the_report_belongs_to_the_shrunk_values_and_is_whole() {
        let report = run_file(
            r#"
import std.string;
import std.testing;

#[property]
fn prop_next(x: Int) -> () effects { panic } { assert_eq(x + 1, x); }

#[property]
fn prop_long(x: Int) -> () effects { panic } {
    assert_eq(string.repeat("ab", 400), string.repeat("ab", 401));
}
"#,
        );
        assert_eq!((report.total, report.failed), (2, 2), "{report:#?}");
        let details = failure(&report, "prop_next");
        let end = r#"shrunk={x: 0} failure=status=1 stdout="" stderr="AICore panic: assertion failed: assert_eq\n  left: 1\n  right: 0\n""#;
        assert!(details.ends_with(end), "{details}");
        let details = failure(&report, "prop_long");
        assert!(details.contains(&"ab".repeat(401)), "{details}");
        let of = |name: &str| {
            let case = report.cases.iter().find(|it| it.file.ends_with(name));
            case.and_then(|it| it.assertion.clone()).expect("assertion")
        };
        let found = of("prop_next");
        assert_eq!(found.assertion, "assert_eq");
        assert_eq!(
            (found.left, found.right),
            (Some("1".into()), Some("0".into()))
        );
        assert_eq!(
            of("prop_long").left,
            Some(format!("{:?}", "ab".repeat(400)))
        );
    }

    #[test]
    fn a_failed_assertion_has_the_position_of_its_call() {
        let source = "fn half(n: Int) -> Int { n / 2 }\n\
                      #[property] fn prop_one_line(a: Int) -> () { let b = half(a); assert(b < 200); }\n";
        let report = run_file(source);
        let details = failure(&report, "prop_one_line");
        assert!(
            details.contains("panic at 2:63: assert failed"),
            "{details}"
        );
    }

    #[test]
    fn properties_of_a_program_with_a_main_run() {
        let report = run_file(
            r#"
import std.testing;
fn twice(x: Int) -> Int { x + x }
#[property]
fn prop_twice(x: Int32) -> () effects { panic } { assert_eq(twice(x as Int), (x as Int) * 2); }
#[property]
fn prop_main(x: Int) -> () effects { panic } { assert(main() + x < 60); }
fn main() -> Int { twice(21) }
"#,
        );
        assert_eq!((report.total, report.failed), (2, 1), "{report:#?}");
        let details = failure(&report, "prop_main");
        assert!(details.contains("shrunk={x: 18}"), "{details}");
    }

    #[test]
    fn only_the_backtrace_of_a_panic_is_left_out() {
        let stderr = "AICore panic at 3:5: no\n  1: a line of the message\nstack backtrace:\n  0: a.out 0x1 f + 4\n  12: ???\nafter: 1\n  2: more\n";
        let kept = "AICore panic at 3:5: no\n  1: a line of the message\nafter: 1\n  2: more\n";
        assert_eq!(without_backtrace(stderr), kept);
        assert_eq!(without_backtrace("stack backtrace: unavailable\nx"), "x");
    }

    #[test]
    fn parses_property_signature_with_supported_types() {
        let signature = "fn prop(v: Vec[Int], maybe: Option[String], flag: Bool) -> () {";
        let parsed = parse_property_parameters(signature).expect("parse signature");
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].0, "v");
        assert_eq!(parsed[0].1, "Vec[Int]");
    }

    #[test]
    fn discovers_property_tests_and_iterations() {
        let source = r#"
#[property]
fn prop_default(x: Int) -> () {
    assert_eq(x, x);
}

#[property(iterations = 12)] pub(crate) fn prop_custom(
    flag: Bool // a comment
) -> () {
    assert(flag || !flag);
}
"#;
        let discovered = discover_property_tests(source, std::path::Path::new("tests.aic"));
        assert_eq!(discovered.len(), 2);
        assert_eq!(discovered[0].name, "prop_default");
        assert_eq!(discovered[0].iterations, 100);
        assert_eq!(discovered[1].name, "prop_custom");
        assert_eq!(discovered[1].iterations, 12);
    }

    #[test]
    fn runs_property_tests_and_reports_seed_and_counterexample() {
        let dir = tempdir().expect("tempdir");
        let test_file = dir.path().join("properties.aic");
        fs::write(
            &test_file,
            r#"
#[property(iterations = 4)]
fn prop_generators_cover_all(
    i: Int,
    f: Float,
    b: Bool,
    s: String
) -> () {
    assert_eq(i, i);
    assert(b || !b);
}

#[property(iterations = 6)]
fn prop_fails(x: Int) -> () {
    assert_eq(x + 1, x);
}
"#,
        )
        .expect("write property tests");

        let report = run_property_tests(dir.path(), None, 7).expect("run property tests");
        assert_eq!(report.total, 2, "report={report:#?}");
        assert_eq!(report.passed, 1, "report={report:#?}");
        assert_eq!(report.failed, 1, "report={report:#?}");

        let failing = report
            .cases
            .iter()
            .find(|case| case.file.ends_with("::prop_fails"))
            .expect("prop_fails case");
        assert!(!failing.passed, "case={failing:#?}");
        assert!(failing.details.contains("seed="), "case={failing:#?}");
        assert!(
            failing.details.contains("counterexample="),
            "case={failing:#?}"
        );
        assert!(failing.details.contains("shrunk="), "case={failing:#?}");
    }

    #[test]
    fn runs_property_tests_with_package_local_imports() {
        let dir = tempdir().expect("tempdir");
        fs::write(
            dir.path().join("aic.toml"),
            "[package]\nname = \"sample\"\nmain = \"src/main.aic\"\n",
        )
        .expect("write manifest");
        fs::create_dir_all(dir.path().join("src/pg")).expect("mkdir src");
        fs::create_dir_all(dir.path().join("tests")).expect("mkdir tests");
        fs::write(
            dir.path().join("src/pg/math.aic"),
            "module pg.math;\npub fn add_one(x: Int) -> Int { x + 1 }\n",
        )
        .expect("write module");
        fs::write(
            dir.path().join("tests/property_tests.aic"),
            r#"
import pg.math;

#[property(iterations = 4)]
fn prop_imported_module_works(x: Int32) -> () {
    assert_eq(add_one(x as Int) - 1, x as Int);
}
"#,
        )
        .expect("write tests");

        let report = run_property_tests(&dir.path().join("tests"), None, 19).expect("run tests");
        assert_eq!(report.total, 1, "report={report:#?}");
        assert_eq!(report.failed, 0, "report={report:#?}");
    }
}
