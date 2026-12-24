use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Number, Value};

use crate::driver::{has_errors, run_frontend_with_options};
use crate::project_root::find_manifest_root;
use crate::test_functions::{TestFile, TestKind};
use crate::test_harness::{collect_aic_files, HarnessCase, HarnessMode, HarnessReport};
use crate::test_program::{frontend_options, CallRecorder, TestProgram};
use crate::work_dir::WorkDir;

const PROPERTY_CATEGORY: &str = "property-test";
const DEFAULT_ITERATIONS: usize = 100;
const MAX_SHRINK_PASSES: usize = 32;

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
    ty: PropertyType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PropertyType {
    Int,
    Float,
    Bool,
    String,
    Vec(Box<PropertyType>),
    Option(Box<PropertyType>),
}

#[derive(Debug)]
struct PropertyBinary {
    // The folder of `program` goes away with this value.
    _work: WorkDir,
    program: TestProgram,
}

#[derive(Debug, Clone)]
struct PropertyRunFailure {
    status_code: Option<i32>,
    stdout: String,
    stderr: String,
}

pub fn run_property_tests(
    root: &Path,
    filter: Option<&str>,
    seed: u64,
) -> anyhow::Result<HarnessReport> {
    run_property_tests_with_recorder(root, filter, seed, None)
}

pub fn run_property_tests_with_recorder(
    root: &Path,
    filter: Option<&str>,
    seed: u64,
    recorder: Option<&CallRecorder>,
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
    let results = Arc::new(Mutex::new(Vec::<(PropertyCase, bool, String)>::new()));

    let mut handles = Vec::new();
    for _ in 0..worker_count {
        let queue = Arc::clone(&queue);
        let results = Arc::clone(&results);
        let recorder = recorder.cloned();
        handles.push(std::thread::spawn(move || loop {
            let next = {
                let mut lock = queue.lock().expect("queue lock poisoned");
                lock.pop_front()
            };

            let Some(case) = next else {
                break;
            };

            let (passed, details) = match run_property_case(&case, seed, recorder.as_ref()) {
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

    for (case, passed, details) in finished {
        report.total += 1;
        *report
            .by_category
            .entry(PROPERTY_CATEGORY.to_string())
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
    recorder: Option<&CallRecorder>,
) -> anyhow::Result<String> {
    if let Some(message) = &case.discovery_error {
        anyhow::bail!("property discovery failed: {message}");
    }

    let source = fs::read_to_string(&case.file)?;
    let transformed = transform_source_for_property_case(&source, case)?;
    let binary = compile_property_case(&case.file, &transformed, recorder)?;

    let case_seed = compute_case_seed(seed, &case.file, &case.name);
    let mut rng = Lcg64::new(case_seed);

    for iteration in 0..case.iterations {
        let args = generate_argument_object(&case.params, &mut rng);
        let iter_seed = case_seed.wrapping_add(iteration as u64);
        match run_property_binary(&binary.program, &args, iter_seed) {
            Ok(()) => continue,
            Err(first_failure) => {
                let shrunk = shrink_counterexample(&binary.program, case, &args, iter_seed)?;
                let counterexample = serde_json::to_string(&args)?;
                let shrunk_value = serde_json::to_string(&shrunk)?;
                anyhow::bail!(
                    "iteration={iteration} seed={iter_seed} counterexample={counterexample} shrunk={shrunk_value} failure={}",
                    format_failure(&first_failure)
                );
            }
        }
    }

    Ok(format!(
        "passed iterations={} seed={}",
        case.iterations, case_seed
    ))
}

fn compile_property_case(
    file: &Path,
    transformed: &str,
    recorder: Option<&CallRecorder>,
) -> anyhow::Result<PropertyBinary> {
    let work = create_harness_temp_dir(file, "aicore-property-test")?;

    let test_file = work.path().join("property_case.aic");
    fs::write(&test_file, transformed)?;

    let front = run_frontend_with_options(&test_file, frontend_options(recorder))?;
    if has_errors(&front.diagnostics) {
        anyhow::bail!("property test typecheck failed: {:#?}", front.diagnostics);
    }

    let program = TestProgram::compile(&front, file, work.path(), "property-test-bin", recorder)?;

    Ok(PropertyBinary {
        _work: work,
        program,
    })
}

fn create_harness_temp_dir(case_file: &Path, prefix: &str) -> anyhow::Result<WorkDir> {
    let base = package_cache_root(case_file).unwrap_or_else(std::env::temp_dir);
    let parent = base.join("harness").join(prefix);
    Ok(WorkDir::create_in(&parent, prefix)?)
}

fn package_cache_root(file: &Path) -> Option<PathBuf> {
    find_manifest_root(file).map(|root| root.join(".aic-cache"))
}
fn run_property_binary(
    program: &TestProgram,
    args: &Value,
    seed: u64,
) -> Result<(), PropertyRunFailure> {
    let args_json = serde_json::to_string(args).unwrap_or_else(|_| "{}".to_string());

    let mut command = program.command();
    command.env("AIC_PROP_ARGS_JSON", args_json);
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

    match program.output(&mut command) {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(PropertyRunFailure {
            status_code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        }),
        Err(err) => Err(PropertyRunFailure {
            status_code: None,
            stdout: String::new(),
            stderr: err.to_string(),
        }),
    }
}

fn format_failure(failure: &PropertyRunFailure) -> String {
    let status = failure
        .status_code
        .map(|code| code.to_string())
        .unwrap_or_else(|| "signal".to_string());
    let stdout = truncate_text(&failure.stdout, 256);
    let stderr = truncate_text(&failure.stderr, 256);
    format!("status={status} stdout={stdout:?} stderr={stderr:?}")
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

fn shrink_counterexample(
    program: &TestProgram,
    case: &PropertyCase,
    original: &Value,
    seed: u64,
) -> anyhow::Result<Value> {
    let mut current = original.clone();

    for _ in 0..MAX_SHRINK_PASSES {
        let mut changed = false;

        for param in &case.params {
            let current_value = current.get(&param.name).cloned().unwrap_or(Value::Null);
            let candidates = shrink_candidates(&param.ty, &current_value);
            for candidate in candidates {
                let mut next = current.clone();
                if let Some(map) = next.as_object_mut() {
                    map.insert(param.name.clone(), candidate);
                } else {
                    anyhow::bail!("property arguments must be a JSON object");
                }

                if run_property_binary(program, &next, seed).is_err() {
                    current = next;
                    changed = true;
                    break;
                }
            }
        }

        if !changed {
            break;
        }
    }

    Ok(current)
}

fn shrink_candidates(ty: &PropertyType, value: &Value) -> Vec<Value> {
    match ty {
        PropertyType::Int => shrink_int_candidates(value),
        PropertyType::Float => shrink_float_candidates(value),
        PropertyType::Bool => shrink_bool_candidates(value),
        PropertyType::String => shrink_string_candidates(value),
        PropertyType::Vec(inner) => shrink_vec_candidates(inner, value),
        PropertyType::Option(inner) => shrink_option_candidates(inner, value),
    }
}

fn shrink_int_candidates(value: &Value) -> Vec<Value> {
    let Some(current) = value.as_i64() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    push_unique(&mut out, Value::Number(Number::from(0)));
    push_unique(&mut out, Value::Number(Number::from(current / 2)));
    let step = if current > 0 {
        current.saturating_sub(1)
    } else {
        current.saturating_add(1)
    };
    push_unique(&mut out, Value::Number(Number::from(step)));
    if current != 0 {
        push_unique(&mut out, Value::Number(Number::from(current.signum())));
    }
    out.retain(|candidate| candidate != value);
    out
}

fn shrink_float_candidates(value: &Value) -> Vec<Value> {
    let Some(current) = value.as_f64() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    push_unique_float(&mut out, 0.0);
    push_unique_float(&mut out, current / 2.0);
    if current > 0.0 {
        push_unique_float(&mut out, 1.0);
    } else if current < 0.0 {
        push_unique_float(&mut out, -1.0);
    }
    out.retain(|candidate| candidate != value);
    out
}

fn shrink_bool_candidates(value: &Value) -> Vec<Value> {
    match value.as_bool() {
        Some(true) => vec![Value::Bool(false)],
        _ => Vec::new(),
    }
}

fn shrink_string_candidates(value: &Value) -> Vec<Value> {
    let Some(current) = value.as_str() else {
        return Vec::new();
    };
    if current.is_empty() {
        return Vec::new();
    }

    let chars = current.chars().collect::<Vec<_>>();
    let half = chars.iter().take(chars.len() / 2).collect::<String>();
    let first = chars.first().map(|ch| ch.to_string()).unwrap_or_default();

    let mut out = Vec::new();
    push_unique(&mut out, Value::String(String::new()));
    if !half.is_empty() {
        push_unique(&mut out, Value::String(half));
    }
    push_unique(&mut out, Value::String(first));
    out.retain(|candidate| candidate != value);
    out
}

fn shrink_vec_candidates(inner: &PropertyType, value: &Value) -> Vec<Value> {
    let Some(current) = value.as_array() else {
        return Vec::new();
    };

    let mut out = Vec::new();

    if !current.is_empty() {
        push_unique(&mut out, Value::Array(Vec::new()));

        let half_len = current.len() / 2;
        if half_len > 0 {
            push_unique(&mut out, Value::Array(current[..half_len].to_vec()));
        }

        push_unique(
            &mut out,
            Value::Array(current[..current.len() - 1].to_vec()),
        );
    }

    for (index, element) in current.iter().enumerate() {
        for shrunk in shrink_candidates(inner, element) {
            let mut next = current.to_vec();
            next[index] = shrunk;
            push_unique(&mut out, Value::Array(next));
        }
    }

    out.retain(|candidate| candidate != value);
    out
}

fn shrink_option_candidates(inner: &PropertyType, value: &Value) -> Vec<Value> {
    if value.is_null() {
        return Vec::new();
    }

    let mut out = Vec::new();
    push_unique(&mut out, Value::Null);
    for shrunk in shrink_candidates(inner, value) {
        push_unique(&mut out, shrunk);
    }
    out.retain(|candidate| candidate != value);
    out
}

fn push_unique(values: &mut Vec<Value>, candidate: Value) {
    if !values.iter().any(|current| current == &candidate) {
        values.push(candidate);
    }
}

fn push_unique_float(values: &mut Vec<Value>, candidate: f64) {
    if !candidate.is_finite() {
        return;
    }
    let Some(number) = Number::from_f64(candidate) else {
        return;
    };
    push_unique(values, Value::Number(number));
}

fn generate_argument_object(params: &[PropertyParam], rng: &mut Lcg64) -> Value {
    let mut out = Map::new();
    for param in params {
        out.insert(param.name.clone(), generate_value(&param.ty, rng, 0));
    }
    Value::Object(out)
}

fn generate_value(ty: &PropertyType, rng: &mut Lcg64, depth: usize) -> Value {
    match ty {
        PropertyType::Int => Value::Number(Number::from(rng.range_i64(-100, 100))),
        PropertyType::Float => {
            let numerator = rng.range_i64(-10_000, 10_000) as f64;
            let denominator = rng.range_i64(1, 100) as f64;
            let value = numerator / denominator;
            Value::Number(Number::from_f64(value).unwrap_or_else(|| Number::from(0)))
        }
        PropertyType::Bool => Value::Bool(rng.next_bool()),
        PropertyType::String => Value::String(generate_ascii_string(rng)),
        PropertyType::Vec(inner) => {
            let max_len = if depth >= 4 { 2 } else { 4 };
            let len = rng.range_i64(0, max_len) as usize;
            let mut values = Vec::with_capacity(len);
            for _ in 0..len {
                values.push(generate_value(inner, rng, depth + 1));
            }
            Value::Array(values)
        }
        PropertyType::Option(inner) => {
            if rng.next_bool() {
                Value::Null
            } else {
                generate_value(inner, rng, depth + 1)
            }
        }
    }
}

fn generate_ascii_string(rng: &mut Lcg64) -> String {
    let len = rng.range_i64(0, 12) as usize;
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        let code = rng.range_i64(32, 126) as u8;
        out.push(char::from(code));
    }
    out
}

fn discover_property_tests(source: &str, file: &Path) -> Vec<PropertyCase> {
    let tests = TestFile::new(source);
    let mut out = Vec::new();
    for test in tests.functions() {
        let TestKind::Property { iterations } = test.kind else {
            continue;
        };
        let typed_params = parse_property_parameters(&test.signature).and_then(|params| {
            params
                .into_iter()
                .map(|(name, raw_ty)| match parse_property_type(&raw_ty) {
                    Ok(ty) => Ok(PropertyParam { name, ty }),
                    Err(err) => Err(format!(
                        "unsupported property parameter type `{raw_ty}` in `{}`: {err}",
                        test.name
                    )),
                })
                .collect::<Result<Vec<_>, _>>()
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

fn parse_property_type(raw: &str) -> anyhow::Result<PropertyType> {
    let trimmed = raw.trim();
    match trimmed {
        "Int" => return Ok(PropertyType::Int),
        "Float" | "Float64" => return Ok(PropertyType::Float),
        "Bool" => return Ok(PropertyType::Bool),
        "String" => return Ok(PropertyType::String),
        _ => {}
    }

    if let Some(inner) = strip_outer_generic(trimmed, "Vec") {
        return Ok(PropertyType::Vec(Box::new(parse_property_type(inner)?)));
    }

    if let Some(inner) = strip_outer_generic(trimmed, "Option") {
        return Ok(PropertyType::Option(Box::new(parse_property_type(inner)?)));
    }

    anyhow::bail!("supported types are Int, Float, Bool, String, Vec[T], Option[T]")
}

fn strip_outer_generic<'a>(raw: &'a str, name: &str) -> Option<&'a str> {
    let rest = raw.strip_prefix(name)?.trim_start();
    if !rest.starts_with('[') || !rest.ends_with(']') {
        return None;
    }

    let mut depth = 0i32;
    for (idx, ch) in rest.char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    if idx != rest.len() - 1 {
                        return None;
                    }
                    return Some(rest[1..rest.len() - 1].trim());
                }
            }
            _ => {}
        }
    }

    None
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

fn transform_source_for_property_case(source: &str, case: &PropertyCase) -> anyhow::Result<String> {
    let tests = TestFile::new(source);
    if tests.defines_main() {
        anyhow::bail!(
            "property tests must not define `main`; test runner injects its own entrypoint"
        );
    }
    let runnable = tests.runnable(&["std.io", "std.env", "std.json"]);
    let stem = sanitize_identifier(&case.name);
    let struct_name = format!("PropertyArgs{stem}");
    let run_name = format!("property_run_{}", stem.to_ascii_lowercase());
    let exec_name = format!("property_exec_{}", stem.to_ascii_lowercase());

    let struct_fields = case
        .params
        .iter()
        .map(|param| format!("    {}: {},", param.name, render_property_type(&param.ty)))
        .collect::<Vec<_>>()
        .join("\n");

    let arg_expr = case
        .params
        .iter()
        .map(|param| format!("decoded.{}", param.name))
        .collect::<Vec<_>>()
        .join(", ");

    Ok(format!(
        "{}\nstruct {} {{\n{}\n}}\n\nfn {}(decoded: {}) -> Int effects {{ io, fs, net, time, rand, env, proc, concurrency, panic }} capabilities {{ io, fs, net, time, rand, env, proc, concurrency }} {{\n    {}({});\n    0\n}}\n\nfn {}(raw: String) -> Int effects {{ io, fs, net, time, rand, env, proc, concurrency, panic }} capabilities {{ io, fs, net, time, rand, env, proc, concurrency }} {{\n    let parsed = match parse(raw) {{\n        Ok(value) => value,\n        Err(_) => encode_null(),\n    }};\n\n    let marker: Option[{}] = None();\n    match decode_with(parsed, marker) {{\n        Ok(value) => {}(value),\n        Err(_) => 3,\n    }}\n}}\n\nfn main() -> Int effects {{ io, fs, net, time, rand, env, proc, concurrency, panic }} capabilities {{ io, fs, net, time, rand, env, proc, concurrency }} {{\n    let raw = match env.get(\"AIC_PROP_ARGS_JSON\") {{\n        Ok(value) => value,\n        Err(_) => \"\",\n    }};\n    {}(raw)\n}}\n",
        runnable,
        struct_name,
        struct_fields,
        exec_name,
        struct_name,
        case.name,
        arg_expr,
        run_name,
        struct_name,
        exec_name,
        run_name,
    ))
}

fn sanitize_identifier(raw: &str) -> String {
    let mut out = raw
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
        .collect::<String>();

    if out.is_empty() {
        out.push('P');
        return out;
    }

    let starts_with_letter = out
        .chars()
        .next()
        .map(|ch| ch.is_ascii_alphabetic())
        .unwrap_or(false);
    if !starts_with_letter {
        out.insert(0, 'P');
    }

    out
}

fn render_property_type(ty: &PropertyType) -> String {
    match ty {
        PropertyType::Int => "Int".to_string(),
        PropertyType::Float => "Float".to_string(),
        PropertyType::Bool => "Bool".to_string(),
        PropertyType::String => "String".to_string(),
        PropertyType::Vec(inner) => format!("Vec[{}]", render_property_type(inner)),
        PropertyType::Option(inner) => format!("Option[{}]", render_property_type(inner)),
    }
}

fn compute_case_seed(seed: u64, file: &Path, name: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    seed.hash(&mut hasher);
    file.to_string_lossy().hash(&mut hasher);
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

#[derive(Debug, Clone)]
struct Lcg64 {
    state: u64,
}

impl Lcg64 {
    fn new(seed: u64) -> Self {
        Self {
            state: seed ^ 0x9e3779b97f4a7c15,
        }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_mul(6364136223846793005).wrapping_add(1);
        self.state
    }

    fn next_bool(&mut self) -> bool {
        self.next_u64() & 1 == 1
    }

    fn range_i64(&mut self, min_inclusive: i64, max_inclusive: i64) -> i64 {
        if min_inclusive >= max_inclusive {
            return min_inclusive;
        }
        let span = (max_inclusive - min_inclusive + 1) as u64;
        min_inclusive + (self.next_u64() % span) as i64
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::{discover_property_tests, parse_property_parameters, run_property_tests};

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
fn prop_imported_module_works(x: Int) -> () {
    assert_eq(add_one(x) - 1, x);
}
"#,
        )
        .expect("write tests");

        let report = run_property_tests(&dir.path().join("tests"), None, 19).expect("run tests");
        assert_eq!(report.total, 1, "report={report:#?}");
        assert_eq!(report.failed, 0, "report={report:#?}");
    }
}
