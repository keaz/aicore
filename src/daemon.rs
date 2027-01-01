use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::Context;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::codegen::{
    compile_with_clang_artifact_with_options, emit_llvm_from_lowered, ArtifactKind, CodegenOptions,
    CompileOptions, LinkOptions, OptimizationLevel,
};
use crate::cost::Settings;
use crate::diagnostics::{dedup_diagnostics, Diagnostic, DiagnosticError};
use crate::driver::{
    has_errors, run_frontend_without_tests, sort_diagnostics, FrontendOptions, FrontendOutput,
};
use crate::machine_paths;
use crate::package_check::check_package_entries;
use crate::package_loader::{resolve_entry_path, LoadRequest, SyntaxCache, ON_DISK};
use crate::package_workflow::{
    find_workspace_root, lockfile_path, native_link_config, package_revision,
    resolve_with_checksums, workspace_manifest_path, NativeLinkConfig, PackageOptions,
};
use crate::parser;
use crate::project_root::find_project_root;
use crate::session;
use crate::source_files::is_source;
use crate::unused_analysis::unused_variables;
use crate::work_dir::WorkDir;

pub const DAEMON_PROTOCOL_VERSION: &str = "1.0";

const MAX_FRONTENDS: usize = 4;
const MAX_ARTIFACTS: usize = 32;

/// One complete answer per recently checked input. Never retain an older
/// revision of the same input. The path is for eviction, never validation.
struct Checked {
    response: Value,
    entries: u64,
}

#[derive(Default)]
struct DaemonState {
    recent: VecDeque<Checked>,
    syntax: SyntaxCache,
    frontend_cache: BTreeMap<String, FrontendCacheEntry>,
    build_cache: BTreeMap<String, BuildCacheEntry>,
    stats: DaemonStats,
}

#[derive(Clone)]
struct FrontendCacheEntry {
    fingerprint: String,
    output: Arc<FrontendOutput>,
}

#[derive(Clone)]
struct BuildCacheEntry {
    fingerprint: String,
    output: PathBuf,
    output_sha256: String,
    diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, Serialize, Default)]
struct DaemonStats {
    requests_total: u64,
    parse_requests: u64,
    check_requests: u64,
    build_requests: u64,
    session_requests: u64,
    stats_requests: u64,
    frontend_cache_hits: u64,
    frontend_cache_misses: u64,
    build_cache_hits: u64,
    build_cache_misses: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuildKind {
    Exe,
    Obj,
    Lib,
}

impl BuildKind {
    fn parse(raw: Option<&str>) -> anyhow::Result<Self> {
        match raw.unwrap_or("exe") {
            "exe" => Ok(Self::Exe),
            "obj" => Ok(Self::Obj),
            "lib" => Ok(Self::Lib),
            other => anyhow::bail!("unsupported artifact '{other}', expected one of: exe|obj|lib"),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Exe => "exe",
            Self::Obj => "obj",
            Self::Lib => "lib",
        }
    }

    fn to_codegen(self) -> ArtifactKind {
        match self {
            Self::Exe => ArtifactKind::Exe,
            Self::Obj => ArtifactKind::Obj,
            Self::Lib => ArtifactKind::Lib,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct DaemonErrorData {
    kind: &'static str,
    retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    param: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DaemonErrorKind {
    ParseError,
    InvalidRequest,
    MethodNotFound,
    InvalidParam,
    FileNotFound,
    FrontendFailed,
    SessionLockConflict,
    Internal,
}

impl DaemonErrorKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::ParseError => "parse_error",
            Self::InvalidRequest => "invalid_request",
            Self::MethodNotFound => "method_not_found",
            Self::InvalidParam => "invalid_param",
            Self::FileNotFound => "file_not_found",
            Self::FrontendFailed => "frontend_failed",
            Self::SessionLockConflict => "session_lock_conflict",
            Self::Internal => "internal",
        }
    }
}

#[derive(Debug, Clone)]
struct ClassifiedDaemonError {
    code: i64,
    data: DaemonErrorData,
}

pub fn run_stdio() -> anyhow::Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let mut state = DaemonState::default();
    let mut line = String::new();

    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let message: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                write_response(
                    &mut writer,
                    &rpc_error(
                        Value::Null,
                        -32700,
                        format!("invalid JSON payload: {err}"),
                        DaemonErrorData {
                            kind: DaemonErrorKind::ParseError.as_str(),
                            retryable: false,
                            param: None,
                            details: Some(json!({ "stage": "json_decode" })),
                        },
                    ),
                )?;
                continue;
            }
        };

        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let method = match message.get("method").and_then(Value::as_str) {
            Some(v) => v,
            None => {
                write_response(
                    &mut writer,
                    &rpc_error(
                        id,
                        -32600,
                        "invalid request: missing method",
                        DaemonErrorData {
                            kind: DaemonErrorKind::InvalidRequest.as_str(),
                            retryable: false,
                            param: Some("method".to_string()),
                            details: Some(json!({ "field": "method" })),
                        },
                    ),
                )?;
                continue;
            }
        };
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));

        state.stats.requests_total += 1;
        let result = match method {
            "parse" => {
                state.stats.parse_requests += 1;
                state.handle_parse(&params)
            }
            "check" => {
                state.stats.check_requests += 1;
                state.handle_check(&params)
            }
            "build" => {
                state.stats.build_requests += 1;
                state.handle_build(&params)
            }
            "session.create"
            | "session.list"
            | "session.lock.acquire"
            | "session.lock.release"
            | "session.lock.renew"
            | "session.lock.acquire_many"
            | "session.close"
            | "session.conflicts"
            | "session.activity"
            | "session.handover"
            | "session.apply"
            | "session.recover"
            | "session.plan"
            | "session.merge" => {
                state.stats.session_requests += 1;
                handle_session(method, &params)
            }
            "stats" => {
                state.stats.stats_requests += 1;
                Ok(state.stats_response())
            }
            "shutdown" => {
                write_response(
                    &mut writer,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "ok": true,
                            "stats": state.stats_response()
                        }
                    }),
                )?;
                break;
            }
            _ => {
                write_response(
                    &mut writer,
                    &rpc_error(
                        id,
                        -32601,
                        format!("method not found: {method}"),
                        DaemonErrorData {
                            kind: DaemonErrorKind::MethodNotFound.as_str(),
                            retryable: false,
                            param: None,
                            details: Some(json!({ "method": method })),
                        },
                    ),
                )?;
                continue;
            }
        };

        match result {
            Ok(payload) => {
                write_response(
                    &mut writer,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": payload,
                    }),
                )?;
            }
            Err(err) => {
                let classified = classify_daemon_error(method, &err);
                write_response(
                    &mut writer,
                    &rpc_error(id, classified.code, err.to_string(), classified.data),
                )?;
            }
        }
    }

    writer.flush()?;
    Ok(())
}

impl DaemonState {
    fn handle_parse(&mut self, params: &Value) -> anyhow::Result<Value> {
        let input = request_path(params, "input")?;
        let source = fs::read_to_string(&input)
            .with_context(|| format!("failed to read input '{}'", input.display()))?;
        let input_name = normalize_path(&input);
        let (program, diagnostics) = parser::parse(&source, &input_name);
        let ast_items = program.as_ref().map_or(0, |ast| ast.items.len());
        Ok(json!({
            "protocol_version": DAEMON_PROTOCOL_VERSION,
            "phase": "parse",
            "input": input_name,
            "ok": !has_errors(&diagnostics),
            "ast_items": ast_items,
            "diagnostics": diagnostics,
        }))
    }

    fn handle_check(&mut self, params: &Value) -> anyhow::Result<Value> {
        let started = Instant::now();
        let input = request_path(params, "input")?;
        let offline = params
            .get("offline")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let fingerprint = compute_input_fingerprint(&input, offline)?;
        if !fingerprint.is_empty() {
            if let Some(index) = self
                .recent
                .iter()
                .position(|entry| entry.response["fingerprint"] == fingerprint)
            {
                // Move the hit to the front without keeping any extra frontend alive.
                self.recent.make_contiguous()[..=index].rotate_right(1);
                let hit = &self.recent[0];
                self.stats.frontend_cache_hits += hit.entries;
                let mut response = hit.response.clone();
                response["cache_hit"] = Value::Bool(true);
                response["duration_ms"] = json!(started.elapsed().as_millis());
                return Ok(response);
            }
        }

        let mut syntax = std::mem::take(&mut self.syntax);
        let mut request = LoadRequest::for_input(&input, &ON_DISK).reusing(&mut syntax);
        let mut diagnostics = Vec::new();
        let mut cache_hit = true;
        let mut entries = 0;
        let mut check = |file: &Path, last: bool| {
            if last {
                request.last_entry();
            }
            let (front, is_hit) =
                self.frontend_output(file, offline, &fingerprint, Some(&mut request))?;
            diagnostics.extend(front.diagnostics.iter().cloned());
            diagnostics.extend(unused_variables(&front));
            entries += 1;
            cache_hit &= is_hit;
            Ok(front.module_files.clone())
        };
        let result = if input.is_dir() {
            check_package_entries(&input, &ON_DISK, check)
        } else {
            check(&input, true).map(drop)
        };
        self.syntax = syntax;
        result?;
        if input.is_dir() {
            dedup_diagnostics(&mut diagnostics);
        }
        sort_diagnostics(&mut diagnostics);
        let ok = !has_errors(&diagnostics);

        let response = json!({
            "protocol_version": DAEMON_PROTOCOL_VERSION,
            "phase": "check",
            "input": normalize_path(&canonical_or_self(input)),
            "ok": ok,
            "cache_hit": cache_hit,
            "fingerprint": fingerprint,
            "has_errors": !ok,
            "diagnostics": diagnostics,
            "duration_ms": started.elapsed().as_millis(),
        });
        self.recent
            .retain(|entry| entry.response["input"] != response["input"]);
        if !fingerprint.is_empty() {
            self.recent.truncate(MAX_FRONTENDS - 1);
            self.recent.push_front(Checked {
                response: response.clone(),
                entries,
            });
        }
        Ok(response)
    }

    fn handle_build(&mut self, params: &Value) -> anyhow::Result<Value> {
        let started = Instant::now();
        let input = request_path(params, "input")?;
        let offline = params
            .get("offline")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let debug_info = params
            .get("debug_info")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let artifact = BuildKind::parse(params.get("artifact").and_then(Value::as_str))?;

        let output = if let Some(path) = params.get("output").and_then(Value::as_str) {
            PathBuf::from(path)
        } else {
            default_build_output_name(&input, artifact)
        };

        let output_fingerprint = compute_input_fingerprint(&input, offline)?;
        let link = resolve_native_link_options(&find_project_root(&input));
        let c_code = link.as_ref().map(LinkOptions::checksum_of_c_code);
        let fingerprint = format!(
            "{output_fingerprint}\nartifact={}\ndebug_info={debug_info}\noutput={}\nc_code={}",
            artifact.as_str(),
            normalize_path(&output),
            c_code.unwrap_or_default()
        );

        let build_key = format!(
            "{}|offline={offline}|artifact={}|debug_info={debug_info}|output={}",
            normalize_path(&canonical_or_self(input.clone())),
            artifact.as_str(),
            normalize_path(&output),
        );

        if let Some(existing) = self.build_cache.get(&build_key) {
            let is_same_file = || {
                let now = sha256_file(&existing.output);
                now.is_ok_and(|now| now == existing.output_sha256)
            };
            if !output_fingerprint.is_empty()
                && existing.fingerprint == fingerprint
                && is_same_file()
            {
                self.stats.build_cache_hits += 1;
                return Ok(json!({
                    "protocol_version": DAEMON_PROTOCOL_VERSION,
                    "phase": "build",
                    "input": normalize_path(&canonical_or_self(input)),
                    "output": normalize_path(&existing.output),
                    "artifact": artifact.as_str(),
                    "ok": true,
                    "cache_hit": true,
                    "frontend_cache_hit": true,
                    "fingerprint": fingerprint,
                    "has_errors": false,
                    "diagnostics": existing.diagnostics,
                    "output_sha256": existing.output_sha256,
                    "duration_ms": started.elapsed().as_millis(),
                }));
            }
        }
        self.stats.build_cache_misses += 1;

        let (front, frontend_cache_hit) =
            self.frontend_output(&input, offline, &output_fingerprint, None)?;
        let input_path = normalize_path(&canonical_or_self(input.clone()));
        let failed = |diagnostics: &[Diagnostic]| {
            json!({
                "protocol_version": DAEMON_PROTOCOL_VERSION,
                "phase": "build",
                "input": input_path,
                "output": normalize_path(&output),
                "artifact": artifact.as_str(),
                "ok": false,
                "cache_hit": false,
                "frontend_cache_hit": frontend_cache_hit,
                "fingerprint": fingerprint,
                "has_errors": true,
                "diagnostics": diagnostics,
                "output_sha256": Value::Null,
                "duration_ms": started.elapsed().as_millis(),
            })
        };
        // The errors of the program come before one in the table `[native]`.
        let no_link = LinkOptions::default();
        let diagnostics = front.build_diagnostics(&Settings {
            artifact: artifact.to_codegen(),
            ..Settings::of_program(link.as_ref().unwrap_or(&no_link))
        });
        if has_errors(&diagnostics) {
            return Ok(failed(&diagnostics));
        }

        let link = link?;
        let lowered = front.lowered_for(artifact.to_codegen(), &link);
        let llvm = match emit_llvm_from_lowered(
            lowered,
            Some(&front.resolution),
            &input.to_string_lossy(),
            CodegenOptions {
                debug_info,
                debug_variables: debug_info,
                ..CodegenOptions::default()
            },
        ) {
            Ok(v) => v,
            Err(diags) => return Ok(failed(&diags)),
        };

        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!(
                    "failed to create output directory '{}'",
                    parent.to_string_lossy()
                )
            })?;
        }

        let work = WorkDir::new("daemon-build")?;
        let compiled = compile_with_clang_artifact_with_options(
            &llvm.llvm_ir,
            &output,
            work.path(),
            artifact.to_codegen(),
            CompileOptions {
                debug_info,
                opt_level: OptimizationLevel::Debug,
                target_triple: None,
                static_link: false,
                link,
            },
        );
        if let Err(error) = compiled {
            let DiagnosticError(diagnostic) = error.downcast()?;
            return Ok(failed(&[*diagnostic]));
        }

        let output_sha256 = sha256_file(&output)?;
        if !output_fingerprint.is_empty() {
            if self.build_cache.len() >= MAX_ARTIFACTS && !self.build_cache.contains_key(&build_key)
            {
                self.build_cache.pop_first();
            }
            self.build_cache.insert(
                build_key,
                BuildCacheEntry {
                    fingerprint: fingerprint.clone(),
                    output: output.clone(),
                    output_sha256: output_sha256.clone(),
                    diagnostics: diagnostics.clone(),
                },
            );
        }

        Ok(json!({
            "protocol_version": DAEMON_PROTOCOL_VERSION,
            "phase": "build",
            "input": normalize_path(&canonical_or_self(input)),
            "output": normalize_path(&output),
            "artifact": artifact.as_str(),
            "ok": true,
            "cache_hit": false,
            "frontend_cache_hit": frontend_cache_hit,
            "fingerprint": fingerprint,
            "has_errors": false,
            "diagnostics": diagnostics,
            "output_sha256": output_sha256,
            "duration_ms": started.elapsed().as_millis(),
        }))
    }

    fn frontend_output(
        &mut self,
        input: &Path,
        offline: bool,
        fingerprint: &str,
        request: Option<&mut crate::package_loader::LoadRequest<'_>>,
    ) -> anyhow::Result<(Arc<FrontendOutput>, bool)> {
        let is_build = request.is_none();
        // The protocol has the error `file_not_found` for this, and no diagnostic.
        fs::metadata(input)
            .with_context(|| format!("failed to read input '{}'", input.display()))?;
        let path = normalize_path(&canonical_or_self(input.to_path_buf()));
        let key = |is_build| format!("{path}|offline={offline}|build={is_build}");
        // A build leaves the tests out. Without tests both have the same result.
        let found = [is_build, !is_build].into_iter().find_map(|of_build| {
            let entry = self.frontend_cache.get(&key(of_build))?;
            let is_right = of_build == is_build || !entry.output.has_tests;
            (!fingerprint.is_empty() && entry.fingerprint == fingerprint && is_right)
                .then(|| Arc::clone(&entry.output))
        });
        if let Some(output) = found {
            self.stats.frontend_cache_hits += 1;
            return Ok((output, true));
        }

        self.stats.frontend_cache_misses += 1;
        let options = FrontendOptions { offline };
        let mut output = match request {
            None => run_frontend_without_tests(input, options)?,
            Some(request) => request.frontend(input, options)?,
        };
        if !is_build {
            output.check_panic_setting(&ON_DISK);
        }
        let output = Arc::new(output);
        if !fingerprint.is_empty() {
            let key = key(is_build);
            if self.frontend_cache.len() >= MAX_FRONTENDS && !self.frontend_cache.contains_key(&key)
            {
                self.frontend_cache.pop_first();
            }
            self.frontend_cache.insert(
                key,
                FrontendCacheEntry {
                    fingerprint: fingerprint.to_string(),
                    output: Arc::clone(&output),
                },
            );
        }
        Ok((output, false))
    }

    fn stats_response(&self) -> Value {
        json!({
            "requests_total": self.stats.requests_total,
            "parse_requests": self.stats.parse_requests,
            "check_requests": self.stats.check_requests,
            "build_requests": self.stats.build_requests,
            "session_requests": self.stats.session_requests,
            "stats_requests": self.stats.stats_requests,
            "frontend_cache_hits": self.stats.frontend_cache_hits,
            "frontend_cache_misses": self.stats.frontend_cache_misses,
            "build_cache_hits": self.stats.build_cache_hits,
            "build_cache_misses": self.stats.build_cache_misses,
            "frontend_cache_entries": self.frontend_cache.len(),
            "build_cache_entries": self.build_cache.len(),
        })
    }
}

fn request_path(params: &Value, key: &str) -> anyhow::Result<PathBuf> {
    let raw = params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("missing string parameter: {key}"))?;
    if raw.trim().is_empty() {
        anyhow::bail!("parameter '{key}' must not be empty");
    }
    Ok(PathBuf::from(raw))
}

fn handle_session(method: &str, params: &Value) -> anyhow::Result<Value> {
    use session::{LockAction, SessionAction};
    if !params.is_object() {
        anyhow::bail!("parameter 'params' must be an object");
    }
    let optional = |key: &str| {
        params
            .get(key)
            .map(|_| request_string(params, key))
            .transpose()
    };
    let flag = |key: &str| match params.get(key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(anyhow::anyhow!("parameter '{key}' must be a boolean")),
    };
    let project = optional("project")?
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let now_ms = optional_u64(params, "now_ms")?;
    let protocol = optional("protocol")?
        .map(|version| {
            crate::cli_contract::parse_protocol_flag(&version)
                .map_err(|err| anyhow::anyhow!("parameter 'protocol' is invalid: {err}"))
        })
        .transpose()?;
    let receipt = || -> anyhow::Result<_> {
        Ok(match params.get("receipt") {
            Some(value @ Value::Object(_)) => Some(session::ReceiptSource::Inline(value.clone())),
            Some(Value::String(_)) => Some(session::ReceiptSource::File(request_path(
                params, "receipt",
            )?)),
            Some(_) => anyhow::bail!("parameter 'receipt' must be a path or an object"),
            None => None,
        })
    };
    let limit = || {
        optional_u64(params, "limit")?
            .map(usize::try_from)
            .transpose()
            .context("parameter 'limit' is too large")
    };
    let action = match method {
        "session.create" => SessionAction::Create {
            label: optional("label")?,
        },
        "session.list" => SessionAction::List,
        "session.lock.acquire" => SessionAction::Lock {
            command: LockAction::Acquire {
                session: request_string(params, "session_id")?,
                target: request_string_array(params, "target")?,
                operation_id: optional("operation_id")?,
                lease_ms: optional_u64(params, "lease_ms")?
                    .unwrap_or_else(session::default_lease_ms),
                strict: flag("strict")?,
            },
        },
        "session.lock.acquire_many" => SessionAction::Lock {
            command: LockAction::AcquireMany {
                session: request_string(params, "session_id")?,
                targets: serde_json::from_value::<Vec<String>>(params["targets"].clone())
                    .context("parameter 'targets' must be an array of strings")?,
                lease_ms: optional_u64(params, "lease_ms")?
                    .unwrap_or_else(session::default_lease_ms),
                if_revision: optional("if_revision")?,
            },
        },
        "session.close" => SessionAction::Close {
            session: request_string(params, "session_id")?,
        },
        "session.lock.renew" => SessionAction::Lock {
            command: LockAction::Renew {
                session: request_string(params, "session_id")?,
                handle: request_string(params, "handle")?,
                generation: optional_u64(params, "generation")?
                    .context("parameter 'generation' is required")?,
                lease_ms: optional_u64(params, "lease_ms")?
                    .unwrap_or_else(session::default_lease_ms),
            },
        },
        "session.lock.release" => SessionAction::Lock {
            command: LockAction::Release {
                session: request_string(params, "session_id")?,
                handle: optional("handle")?,
                generation: optional_u64(params, "generation")?,
                target: if params.get("target").is_some() {
                    request_string_array(params, "target")?
                } else {
                    Vec::new()
                },
            },
        },
        "session.conflicts" => SessionAction::Conflicts {
            plan: request_path(params, "plan")?,
            overlap_only: flag("overlap_only")?,
            strict: flag("strict")?,
        },
        "session.activity" => SessionAction::Activity {
            after: optional_u64(params, "after")?.unwrap_or(0),
            limit: limit()?.unwrap_or(50),
        },
        "session.handover" => SessionAction::Handover {
            plan: optional("plan")?.map(PathBuf::from),
            receipt: receipt()?,
            request_id: optional("request_id")?,
        },
        "session.recover" => SessionAction::Recover,
        "session.apply" => SessionAction::Apply {
            plan: request_path(params, "plan")?,
            request_id: request_string(params, "request_id")?,
            receipt: receipt()?,
            offline: flag("offline")?,
        },
        "session.plan" => SessionAction::Plan {
            impact: flag("impact")?,
            groups: flag("groups")?,
            if_revision: optional("if_revision")?,
            limit: limit()?,
            plan: request_path(params, "plan")?,
            offline: flag("offline")?,
        },
        "session.merge" => SessionAction::Merge {
            plan: request_path(params, "plan")?,
            offline: flag("offline")?,
            strict: flag("strict")?,
        },
        _ => anyhow::bail!("unknown session method {method}"),
    };
    Ok(session::execute(&project, now_ms, protocol, action)?.json)
}

fn request_string(params: &Value, key: &str) -> anyhow::Result<String> {
    let raw = params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("missing string parameter: {key}"))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!("parameter '{key}' must not be empty");
    }
    Ok(trimmed.to_string())
}

fn request_string_array(params: &Value, key: &str) -> anyhow::Result<Vec<String>> {
    let values = params
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("missing array parameter: {key}"))?;
    let out = values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToString::to_string)
                .ok_or_else(|| anyhow::anyhow!("parameter '{key}' must contain non-empty strings"))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    if out.is_empty() {
        anyhow::bail!("parameter '{key}' must contain at least one selector token");
    }
    Ok(out)
}

fn optional_u64(params: &Value, key: &str) -> anyhow::Result<Option<u64>> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("parameter '{key}' must be an unsigned integer")),
    }
}

/// Identifies the state of everything that a check of `input` depends on.
/// An empty fingerprint means that neither cache can validate this request.
/// The frontend still runs and reports its own source diagnostics.
pub fn compute_input_fingerprint(input: &Path, offline: bool) -> anyhow::Result<String> {
    let canonical_input = canonical_or_self(input.to_path_buf());
    let project_root = canonical_or_self(find_project_root(input));
    // A caller may explicitly name a source that package discovery skips.
    // If even the entry is outside the checksum, a hit cannot be validated.
    let Ok(entry) = resolve_entry_path(&canonical_input, &ON_DISK) else {
        return Ok(String::new());
    };
    let entry = canonical_or_self(entry);
    let Ok(relative) = entry.strip_prefix(&project_root) else {
        return Ok(String::new());
    };
    if !is_source(&entry)
        || relative
            .ancestors()
            .filter(|path| !path.as_os_str().is_empty())
            .any(|path| !crate::package_workflow::is_part_of_package(&project_root.join(path)))
    {
        return Ok(String::new());
    }
    let project = package_revision(&project_root)
        .with_context(|| format!("failed to checksum package '{}'", project_root.display()))?;
    if !project.reusable {
        return Ok(String::new());
    }
    let self_checksum = project.checksum;

    let mut checksums = BTreeMap::new();
    let dep_context =
        resolve_with_checksums(&project_root, PackageOptions { offline }, &mut checksums)?;
    let mut lines = vec![
        format!("input={}", normalize_path(&canonical_input)),
        format!("project_root={}", normalize_path(&project_root)),
        format!("offline={offline}"),
        format!("self={self_checksum}"),
        format!("lockfile_used={}", dep_context.lockfile_used),
    ];

    if let Some(workspace) = find_workspace_root(&project_root) {
        let manifest = workspace_manifest_path(&workspace);
        lines.push(format!(
            "workspace:{}={}",
            normalize_path(&manifest),
            sha256_file(&manifest)?
        ));
    }
    if dep_context.lockfile_used {
        let lock = lockfile_path(&project_root);
        lines.push(format!(
            "lock:{}={}",
            normalize_path(&lock),
            sha256_file(&lock)?
        ));
    }
    // Offline builds may load a locked copy instead of the source directory.
    let mut roots = dep_context.source_roots;
    roots.extend(dep_context.roots);
    roots.sort();
    roots.dedup();
    let mut dep_lines = Vec::new();
    for root in roots {
        let canonical = canonical_or_self(root);
        if canonical == project_root || !canonical.exists() {
            continue;
        }
        let revision = match checksums.remove(&canonical) {
            Some(checked) => checked,
            None => package_revision(&canonical).with_context(|| {
                format!("failed to checksum dependency '{}'", canonical.display())
            })?,
        };
        if !revision.reusable {
            return Ok(String::new());
        }
        let checksum = revision.checksum;
        dep_lines.push(format!("dep:{}={checksum}", normalize_path(&canonical)));
    }
    dep_lines.sort();
    lines.extend(dep_lines);

    let mut diag_lines = dep_context
        .diagnostics
        .iter()
        .map(|diag| format!("ctx_diag:{}:{}", diag.code, diag.message))
        .collect::<Vec<_>>();
    diag_lines.sort();
    lines.extend(diag_lines);

    let Ok(std) = crate::toolchain::std_fingerprint() else {
        return Ok(String::new());
    };
    lines.push(format!("std={std}"));
    Ok(lines.join("\n"))
}

fn sha256_file(path: &Path) -> anyhow::Result<String> {
    let bytes = fs::read(path)
        .with_context(|| format!("failed to read output artifact '{}'", path.display()))?;
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    Ok(format!("{:x}", hasher.finalize()))
}

fn resolve_native_link_options(project_root: &Path) -> anyhow::Result<LinkOptions> {
    let native = native_link_config(project_root)?;
    Ok(native_to_link_options(project_root, &native))
}

fn native_to_link_options(project_root: &Path, native: &NativeLinkConfig) -> LinkOptions {
    LinkOptions {
        search_paths: native
            .search_paths
            .iter()
            .map(|path| resolve_native_path(project_root, path))
            .collect(),
        libs: native.libs.clone(),
        objects: native
            .objects
            .iter()
            .map(|path| resolve_native_path(project_root, path))
            .collect(),
    }
}

fn resolve_native_path(project_root: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        project_root.join(path)
    }
}

fn default_build_output_name(input: &Path, artifact: BuildKind) -> PathBuf {
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("a.out");
    match artifact {
        BuildKind::Exe => PathBuf::from(stem),
        BuildKind::Obj => PathBuf::from(format!("{stem}.o")),
        BuildKind::Lib => PathBuf::from(format!("lib{stem}.a")),
    }
}

fn canonical_or_self(path: PathBuf) -> PathBuf {
    machine_paths::canonical_machine_path_buf(&path)
}

fn normalize_path(path: &Path) -> String {
    machine_paths::canonical_machine_path(path)
}

fn classify_daemon_error(method: &str, err: &anyhow::Error) -> ClassifiedDaemonError {
    let message = err.to_string();
    let param = extract_param_name(&message);

    if method.starts_with("session.")
        && (message.contains("unknown session")
            || message.contains("lock conflict")
            || message.contains("lock owner mismatch"))
    {
        return ClassifiedDaemonError {
            code: -32602,
            data: DaemonErrorData {
                kind: DaemonErrorKind::SessionLockConflict.as_str(),
                retryable: true,
                param: None,
                details: Some(json!({ "method": method })),
            },
        };
    }

    if is_parameter_error(&message, param.is_some()) {
        return ClassifiedDaemonError {
            code: -32602,
            data: DaemonErrorData {
                kind: DaemonErrorKind::InvalidParam.as_str(),
                retryable: false,
                param,
                details: Some(json!({ "method": method })),
            },
        };
    }

    if has_not_found_cause(err) {
        return ClassifiedDaemonError {
            code: -32602,
            data: DaemonErrorData {
                kind: DaemonErrorKind::FileNotFound.as_str(),
                retryable: false,
                param: None,
                details: Some(json!({ "method": method })),
            },
        };
    }

    if method == "parse" || method == "check" || method == "build" {
        return ClassifiedDaemonError {
            code: -32602,
            data: DaemonErrorData {
                kind: DaemonErrorKind::FrontendFailed.as_str(),
                retryable: false,
                param: None,
                details: Some(json!({ "method": method })),
            },
        };
    }

    ClassifiedDaemonError {
        code: -32602,
        data: DaemonErrorData {
            kind: DaemonErrorKind::Internal.as_str(),
            retryable: false,
            param: None,
            details: Some(json!({ "method": method })),
        },
    }
}

fn extract_param_name(message: &str) -> Option<String> {
    if let Some(param) = message.strip_prefix("missing string parameter: ") {
        return Some(param.trim().to_string());
    }
    if let Some(param) = message.strip_prefix("missing array parameter: ") {
        return Some(param.trim().to_string());
    }
    if let Some(tail) = message.split("parameter '").nth(1) {
        if let Some(param) = tail.split('\'').next() {
            if !param.trim().is_empty() {
                return Some(param.trim().to_string());
            }
        }
    }
    if message.contains("unsupported artifact") {
        return Some("artifact".to_string());
    }
    None
}

fn is_parameter_error(message: &str, has_param_name: bool) -> bool {
    has_param_name
        || message.contains("requires a target selector")
        || message.contains("requires a symbol name")
        || message.contains("requires a non-empty")
}

fn has_not_found_cause(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io_err| io_err.kind() == std::io::ErrorKind::NotFound)
    })
}

fn write_response(writer: &mut impl Write, value: &Value) -> anyhow::Result<()> {
    serde_json::to_writer(&mut *writer, value)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

fn rpc_error(id: Value, code: i64, message: impl Into<String>, data: DaemonErrorData) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
            "data": data,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{classify_daemon_error, BuildKind, DaemonErrorKind};
    use anyhow::anyhow;
    use std::io;

    #[test]
    fn a_package_hit_reuses_the_complete_answer_and_bounds_old_programs() {
        use serde_json::json;
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let src = root.join("src");
        fs::create_dir(&src).unwrap();
        fs::write(
            root.join("liyana.toml"),
            "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n",
        )
        .unwrap();
        fs::write(
            src.join("main.liy"),
            "module app.main;\nfn main() -> Int { 0 }\n",
        )
        .unwrap();
        for n in 0..super::MAX_FRONTENDS + 1 {
            fs::write(
                src.join(format!("p{n}.liy")),
                format!("module app.p{n};\npub fn f() -> Int {{ let x = {n}; 1 }}\n"),
            )
            .unwrap();
        }
        let mut daemon = super::DaemonState::default();
        let params = json!({"input": root});
        let first = daemon.handle_check(&params).unwrap();
        assert_eq!(first["ok"], true, "{first}");
        assert_eq!(first["cache_hit"], false);
        assert_eq!(daemon.frontend_cache.len(), super::MAX_FRONTENDS);
        let second = daemon.handle_check(&params).unwrap();
        assert_eq!(second["cache_hit"], true);
        assert_eq!(first["diagnostics"], second["diagnostics"]);
        assert_eq!(
            daemon.stats.frontend_cache_hits,
            daemon.stats.frontend_cache_misses
        );
        fs::write(
            src.join("p0.liy"),
            "module app.p0;\npub fn f() -> Int { missing }\n",
        )
        .unwrap();
        let broken = daemon.handle_check(&params).unwrap();
        assert_eq!(broken["cache_hit"], false);
        assert_eq!(broken["ok"], false);
        let cold = super::DaemonState::default().handle_check(&params).unwrap();
        assert_eq!(broken["diagnostics"], cold["diagnostics"]);
        assert!(daemon.syntax.hits > 0);
        assert_eq!(daemon.frontend_cache.len(), super::MAX_FRONTENDS);
    }

    #[test]
    fn alternating_packages_keep_complete_answers_but_only_for_the_current_contents() {
        use serde_json::json;
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let mut daemon = super::DaemonState::default();
        let mut inputs = Vec::new();
        for n in 0..=super::MAX_FRONTENDS {
            let dir = tmp.path().join(n.to_string());
            fs::create_dir_all(dir.join("src")).unwrap();
            fs::write(
                dir.join("liyana.toml"),
                "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n",
            )
            .unwrap();
            fs::write(
                dir.join("src/main.liy"),
                "module app.main; fn main() -> Int { 0 }",
            )
            .unwrap();
            inputs.push(json!({"input": dir}));
        }
        for input in &inputs[..super::MAX_FRONTENDS] {
            assert_eq!(daemon.handle_check(input).unwrap()["ok"], true);
        }
        assert_eq!(daemon.handle_check(&inputs[0]).unwrap()["cache_hit"], true);
        daemon.handle_check(inputs.last().unwrap()).unwrap();
        assert_eq!(daemon.recent.len(), super::MAX_FRONTENDS);
        assert_eq!(daemon.handle_check(&inputs[0]).unwrap()["cache_hit"], true);
        let file = tmp.path().join("0/src/main.liy");
        fs::write(&file, "module app.main; fn main() -> Int { z }").unwrap();
        let broken = daemon.handle_check(&inputs[0]).unwrap();
        assert_eq!(broken["cache_hit"], false);
        assert_eq!(broken["ok"], false);
        assert_eq!(
            daemon.handle_check(&inputs[0]).unwrap()["diagnostics"],
            broken["diagnostics"]
        );
        fs::write(file, "module app.main; fn main() -> Int { 0 }").unwrap();
        let repaired = daemon.handle_check(&inputs[0]).unwrap();
        assert_eq!(repaired["cache_hit"], false);
        assert_eq!(repaired["ok"], true);
    }

    #[test]
    fn parses_supported_build_kind_values() {
        assert_eq!(BuildKind::parse(Some("exe")).expect("exe"), BuildKind::Exe);
        assert_eq!(BuildKind::parse(Some("obj")).expect("obj"), BuildKind::Obj);
        assert_eq!(BuildKind::parse(Some("lib")).expect("lib"), BuildKind::Lib);
    }

    #[test]
    fn rejects_unknown_build_kind() {
        let err = BuildKind::parse(Some("dll")).expect_err("unknown kind should fail");
        assert!(err.to_string().contains("unsupported artifact"));
    }

    #[test]
    fn classifies_missing_param_errors_with_param_name() {
        let err = anyhow!("missing string parameter: input");
        let classified = classify_daemon_error("check", &err);
        assert_eq!(classified.code, -32602);
        assert_eq!(classified.data.kind, DaemonErrorKind::InvalidParam.as_str());
        assert_eq!(classified.data.param.as_deref(), Some("input"));
    }

    #[test]
    fn classifies_missing_files_as_file_not_found() {
        let err = anyhow!(io::Error::new(io::ErrorKind::NotFound, "missing input"));
        let classified = classify_daemon_error("check", &err);
        assert_eq!(classified.code, -32602);
        assert_eq!(classified.data.kind, DaemonErrorKind::FileNotFound.as_str());
    }

    #[test]
    fn classifies_unknown_session_errors_as_session_lock_conflict() {
        let err = anyhow!("unknown session `sess-9999`");
        let classified = classify_daemon_error("session.lock.acquire", &err);
        assert_eq!(classified.code, -32602);
        assert_eq!(
            classified.data.kind,
            DaemonErrorKind::SessionLockConflict.as_str()
        );
        assert!(classified.data.retryable);
    }

    #[test]
    fn unknown_non_frontend_failures_fall_back_to_internal_kind() {
        let err = anyhow!("unexpected daemon stats failure");
        let classified = classify_daemon_error("stats", &err);
        assert_eq!(classified.code, -32602);
        assert_eq!(classified.data.kind, DaemonErrorKind::Internal.as_str());
    }
}
