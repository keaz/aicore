use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ast;
use crate::machine_paths;
use crate::ownership::{Mode, ParameterMode};
use crate::package_workflow::is_hidden;
use crate::parameter_modes::{changes_without_lending, has_only_plain_parameters, ModeIndex};
use crate::parser;
use crate::resolver::effective_visibility;
use crate::unstable::is_unstable;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeprecatedApi {
    pub module: &'static str,
    pub symbol: &'static str,
    pub replacement: &'static str,
    /// The first version of the compiler that warns about it.
    pub since: &'static str,
    pub note: &'static str,
}

pub static DEPRECATED_APIS: &[DeprecatedApi] = &[
    DeprecatedApi {
        module: "std.time",
        symbol: "now",
        replacement: "std.time.now_ms",
        since: "0.1.0",
        note: "use millisecond precision API",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "mutex_int",
        replacement: "std.concurrent.try_new_mutex[Int]",
        since: "0.1.0",
        note: "prefer generic mutex API",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "lock_int",
        replacement: "std.concurrent.lock[Int]",
        since: "0.1.0",
        note: "prefer generic mutex API",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "unlock_int",
        replacement: "std.concurrent.unlock_guard[Int]",
        since: "0.1.0",
        note: "prefer generic mutex API",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "channel",
        replacement: "std.concurrent.try_channel",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "buffered_channel",
        replacement: "std.concurrent.try_buffered_channel",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "buffered_channel_u32",
        replacement: "std.concurrent.try_buffered_channel_u32",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "bytes_channel",
        replacement: "std.concurrent.try_channel[Bytes]",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "buffered_bytes_channel",
        replacement: "std.concurrent.try_buffered_channel[Bytes]",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "buffered_bytes_channel_u32",
        replacement: "std.concurrent.try_buffered_channel_u32[Bytes]",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "spawn",
        replacement: "std.concurrent.try_spawn",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "spawn_named",
        replacement: "std.concurrent.try_spawn_named",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "scoped",
        replacement: "std.concurrent.try_scoped",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "scope_spawn",
        replacement: "std.concurrent.try_scope_spawn",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "arc_new",
        replacement: "std.concurrent.try_arc_new",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "arc_clone",
        replacement: "std.concurrent.try_arc_clone",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "atomic_int",
        replacement: "std.concurrent.try_atomic_int",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "atomic_bool",
        replacement: "std.concurrent.try_atomic_bool",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "thread_local",
        replacement: "std.concurrent.try_thread_local",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "new_mutex",
        replacement: "std.concurrent.try_new_mutex",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "new_rwlock",
        replacement: "std.concurrent.try_new_rwlock",
        since: "0.1.0",
        note: "returns an error instead of a handle that does not work",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "close_mutex",
        replacement: "std.concurrent.close_lock",
        since: "0.1.0",
        note: "prefer the generic API",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "json_encode_payload",
        replacement: "std.concurrent.store_payload_for_channel",
        since: "0.1.0",
        note: "values cross threads without JSON",
    },
    DeprecatedApi {
        module: "std.concurrent",
        symbol: "json_stringify_payload",
        replacement: "std.concurrent.store_payload_for_channel",
        since: "0.1.0",
        note: "values cross threads without JSON",
    },
];

pub fn find_deprecated_api(module: &str, symbol: &str) -> Option<&'static DeprecatedApi> {
    DEPRECATED_APIS
        .iter()
        .find(|entry| entry.module == module && entry.symbol == symbol)
}

/// What a program uses in place of a module that left `std`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Successor {
    /// A package with its address, and the module of it that a program imports.
    Package {
        address: &'static str,
        module: &'static str,
    },
    /// No package has it. The text says what a program does now.
    Advice(&'static str),
}

/// The modules that left `std`, for the help of `E2100`. The compiler names a package in
/// this table and nowhere else.
pub static REMOVED_MODULES: &[(&str, Successor)] = &[
    (
        "std.args",
        Successor::Package {
            address: "https://github.com/keaz/aicore-args",
            module: "args",
        },
    ),
    (
        "std.config",
        Successor::Package {
            address: "https://github.com/keaz/aicore-config",
            module: "config",
        },
    ),
    (
        "std.error_context",
        Successor::Advice(
            "keep the error and a text in a struct of the program; for an `IoError`, `std.io` has `io_error_context` and `with_context`",
        ),
    ),
    (
        "std.http",
        Successor::Package {
            address: "https://github.com/keaz/aicore-http",
            module: "http",
        },
    ),
    (
        "std.http_server",
        Successor::Package {
            address: "https://github.com/keaz/aicore-http",
            module: "http.server",
        },
    ),
    (
        "std.log",
        Successor::Package {
            address: "https://github.com/keaz/aicore-log",
            module: "log",
        },
    ),
    (
        "std.pool",
        Successor::Package {
            address: "https://github.com/keaz/aicore-pool",
            module: "pool",
        },
    ),
    (
        "std.retry",
        Successor::Package {
            address: "https://github.com/keaz/aicore-retry",
            module: "retry",
        },
    ),
    (
        "std.router",
        Successor::Package {
            address: "https://github.com/keaz/aicore-routing",
            module: "routing",
        },
    ),
    (
        "std.secure_errors",
        Successor::Advice(
            "match on the error of the call, such as `CryptoError` or `TlsError`, and choose the category in the program",
        ),
    ),
    (
        "std.url",
        Successor::Advice(
            "the package https://github.com/keaz/aicore-http takes the URL of a request as text. For the parts of another address use `string.split_first`, and `net.net_parse_host_port` for the host and the port",
        ),
    ),
];

/// The help for the import of a module that left `std`.
pub fn help_for_removed_module(module: &str) -> Option<String> {
    let (_, successor) = REMOVED_MODULES.iter().find(|(name, _)| *name == module)?;
    Some(match successor {
        Successor::Package { address, module } => format!(
            "a package has it: add {address} to `[dependencies]` in `aic.toml`, and write `import {module};`"
        ),
        Successor::Advice(text) => text.to_string(),
    })
}

/// The functions and types that left a module of `std` that stays, with the help for a use
/// of one.
pub static REMOVED_ITEMS: &[(&str, &[&str], &str)] = &[
    (
        "std.concurrent",
        &["spawn_task"],
        "`try_spawn` runs a closure in a task: `try_spawn(|| -> Int { .. })`",
    ),
    (
        "std.concurrent",
        &["spawn_group"],
        "`try_scoped` waits for all tasks that `try_scope_spawn` starts in it",
    ),
    (
        "std.concurrent",
        &[
            "select_first",
            "select_first_u32",
            "IntTaskSelection",
            "IntTaskSelectionU32",
        ],
        "give each task the `Sender` of one channel, and take the first message with `recv_timeout`; `select2` and `select_any` wait for several channels",
    ),
    (
        "std.concurrent",
        &[
            "channel_int",
            "channel_int_u32",
            "buffered_channel_int",
            "buffered_channel_int_u32",
            "channel_int_buffered",
            "channel_int_buffered_u32",
            "IntChannel",
        ],
        "`try_buffered_channel::[Int](capacity)` makes a `Sender[Int]` and a `Receiver[Int]`",
    ),
    ("std.concurrent", &["send_int"], "use `send`"),
    ("std.concurrent", &["try_send_int"], "use `try_send`"),
    ("std.concurrent", &["recv_int"], "use `recv_timeout`"),
    ("std.concurrent", &["try_recv_int"], "use `try_recv`"),
    (
        "std.concurrent",
        &[
            "select_recv_int",
            "select_recv_int_u32",
            "IntChannelSelection",
            "IntChannelSelectionU32",
        ],
        "use `select2`, which returns a `SelectResult`",
    ),
    ("std.concurrent", &["close_channel"], "use `close_sender`"),
    (
        "std.net",
        &["tcp_stream_frame_len_be_u32", "tcp_stream_frame_len_be", "tcp_stream_recv_framed_payload_u32", "tcp_stream_recv_framed_payload", "tcp_stream_recv_framed_deadline_u32", "tcp_stream_recv_framed_u32", "tcp_stream_recv_framed_deadline", "tcp_stream_recv_framed", "FrameLengthU32"],
        "read the length with `tcp_stream_recv_exact`, and then so many bytes: see examples/io/exact_reads.aic",
    ),
    (
        "std.tls",
        &["tls_frame_len_be_u32", "tls_frame_len_be", "tls_recv_framed_payload_u32", "tls_recv_framed_payload", "tls_recv_framed_deadline", "tls_recv_framed_deadline_u32", "tls_recv_framed", "tls_recv_framed_u32", "TlsFrameLengthU32"],
        "read the length with `tls_recv_exact`, and then so many bytes: see examples/io/exact_reads.aic",
    ),
    (
        "std.tls",
        &["byte_stream_recv_framed_deadline", "byte_stream_recv_framed_deadline_u32", "byte_stream_recv_framed", "byte_stream_recv_framed_u32"],
        "read the length with `byte_stream_recv_exact`, and then so many bytes: see examples/io/exact_reads.aic",
    ),
];

/// The fields that left a type of `std` that stays, with the help for a use of one.
pub static REMOVED_FIELDS: &[(&str, &str, &[&str], &str)] = &[(
    "std.tls",
    "TlsConfig",
    &["ca_cert_path", "client_cert_path", "client_key_path"],
    "`ca_cert_pem`, `client_cert_pem` and `client_key_pem` hold the text of the file and not its path: read the file with `fs.read_text(path)`, see docs/io-migration.md#12-tlsconfig-holds-certificates-and-not-paths",
)];

/// The help for a use of a field that left the type `ty` of `std`.
pub fn removed_field(module: &str, ty: &str, field: &str) -> Option<&'static str> {
    let mut rows = REMOVED_FIELDS.iter();
    let row = rows.find(|row| row.0 == module && row.1 == ty && row.2.contains(&field));
    row.map(|(_, _, _, help)| *help)
}

/// The modules of `std` that had `name`, each with the help for a use of it.
pub fn removed_items(name: &str) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
    let rows = REMOVED_ITEMS.iter();
    let rows = rows.filter(move |(_, names, _)| names.contains(&name));
    rows.map(|(module, _, help)| (*module, *help))
}

/// The first version of the snapshot that has the parameter modes.
pub const MODES_SCHEMA_VERSION: u32 = 2;
/// The first version that has the items and fields that only `std` itself can use, and the
/// methods.
pub const VISIBILITY_SCHEMA_VERSION: u32 = 4;
/// The first version that says which `Map` or `Set` a function changes.
pub const CHANGES_SCHEMA_VERSION: u32 = 5;
/// The first version that has the marks `#[unstable]`.
pub const UNSTABLE_SCHEMA_VERSION: u32 = 6;

/// How `std` declares what no other package can use.
const CRATE_ONLY: &str = "pub(crate)";

/// What a function does with a parameter that can hold a unique value, from
/// the caller's view: each mode allows less than the one before.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ApiMode {
    /// The caller keeps the value.
    Borrows,
    /// The caller loses the value when it keeps the result.
    TakesIfResultKept,
    /// The caller loses the value.
    Takes,
}

impl ApiMode {
    fn of(param: &ParameterMode) -> Self {
        match param.mode {
            Mode::Borrows => ApiMode::Borrows,
            Mode::Takes if param.only_if_result_kept => ApiMode::TakesIfResultKept,
            Mode::Takes => ApiMode::Takes,
        }
    }

    fn describe(self) -> &'static str {
        match self {
            ApiMode::Borrows => "borrows",
            ApiMode::TakesIfResultKept => "takes when the result is kept",
            ApiMode::Takes => "takes",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StdApiSnapshot {
    /// 1: without `modes`. 2: with them. 3: with the kinds `const` and `type`.
    /// 4: with `visibility`, `crate_fields` and the methods. 5: with `changes`.
    /// 6: with `unstable`.
    pub schema_version: u32,
    pub symbols: Vec<StdApiSymbol>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct StdApiSymbol {
    pub module: String,
    pub kind: String,
    pub signature: String,
    /// The modes of the parameters that can hold a unique value. For an impl,
    /// the names are `method.parameter`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub modes: BTreeMap<String, ApiMode>,
    /// The parameters whose `Map` or `Set` changes for the caller, although the call does
    /// not lend it with `&mut`. The names are those of `modes`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub changes: BTreeSet<String>,
    /// `pub(crate)` when no program can use the symbol. Absent for a public one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    /// The fields of a struct that no program can use.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub crate_fields: BTreeSet<String>,
    /// It has `#[unstable]`, or it is a method of such a type or trait.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unstable: bool,
}

impl StdApiSymbol {
    fn new(module: &str, kind: &str, signature: String) -> Self {
        StdApiSymbol {
            module: module.to_string(),
            kind: kind.to_string(),
            signature,
            modes: BTreeMap::new(),
            changes: BTreeSet::new(),
            visibility: None,
            crate_fields: BTreeSet::new(),
            unstable: false,
        }
    }

    /// The symbol without its modes, changes and visibilities, which are compared on their own. Before version 3, a
    /// constant and a type alias were functions with internal names.
    fn declaration(&self) -> Self {
        let written = || {
            let rest = &self.signature;
            let (kind, sign, rest) = match ast::decode_internal_type_alias(rest) {
                Some(rest) => ("type", " =", rest),
                None => ("const", ":", ast::decode_internal_const(rest)?),
            };
            let (name, ty) = rest.split_once("() -> ")?;
            Some((kind, format!("{name}{sign} {ty}")))
        };
        match written().filter(|_| self.kind == "fn") {
            Some((kind, signature)) => Self::new(&self.module, kind, signature),
            None => Self::new(&self.module, &self.kind, self.signature.clone()),
        }
    }
}

/// A parameter whose mode is not the one of the baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeChange {
    pub module: String,
    pub signature: String,
    pub parameter: String,
    /// `None` when the parameter could not hold a unique value.
    pub baseline: Option<ApiMode>,
    pub current: Option<ApiMode>,
}

impl fmt::Display for ModeChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mode = |mode: Option<ApiMode>| mode.map_or("not unique", ApiMode::describe);
        write!(
            f,
            "mode of '{}' changed from \"{}\" to \"{}\": {} {}",
            self.parameter,
            mode(self.baseline),
            mode(self.current),
            self.module,
            self.signature
        )
    }
}

/// A parameter whose `Map` or `Set` only one of the two versions of a function changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChange {
    pub module: String,
    pub signature: String,
    pub parameter: String,
    /// Whether the function changes it now.
    pub is_new: bool,
}

impl fmt::Display for NewChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.is_new {
            true => "starts to change",
            false => "no longer changes",
        };
        let (parameter, module, signature) = (&self.parameter, &self.module, &self.signature);
        write!(f, "the function {what} '{parameter}': {module} {signature}")
    }
}

/// A symbol or a field that is public in only one of the snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibilityChange {
    pub module: String,
    pub signature: String,
    /// `None` for the symbol itself.
    pub field: Option<String>,
    /// Whether a program can use it now.
    pub is_public: bool,
}

impl fmt::Display for VisibilityChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let of = match &self.field {
            Some(field) => format!("visibility of '{field}'"),
            None => "visibility".to_string(),
        };
        let (before, after) = match self.is_public {
            true => (CRATE_ONLY, "pub"),
            false => ("pub", CRATE_ONLY),
        };
        let (module, signature) = (&self.module, &self.signature);
        write!(
            f,
            "{of} changed from `{before}` to `{after}`: {module} {signature}"
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompatReport {
    pub breaking: Vec<StdApiSymbol>,
    pub additions: Vec<StdApiSymbol>,
    /// Parameters that take more than before: callers can stop compiling.
    pub breaking_modes: Vec<ModeChange>,
    pub compatible_modes: Vec<ModeChange>,
    /// Parameters that a function changes now: a caller can have relied on the old value.
    pub breaking_changes: Vec<NewChange>,
    pub compatible_changes: Vec<NewChange>,
    /// Symbols and fields that a program can no longer use.
    pub breaking_visibilities: Vec<VisibilityChange>,
    pub compatible_visibilities: Vec<VisibilityChange>,
    /// Symbols that get `#[unstable]`: the promise covered them before.
    pub breaking_marks: Vec<StdApiSymbol>,
}

impl CompatReport {
    pub fn is_compatible(&self) -> bool {
        self.breaking.is_empty()
            && self.breaking_modes.is_empty()
            && self.breaking_changes.is_empty()
            && self.breaking_visibilities.is_empty()
            && self.breaking_marks.is_empty()
    }
}

pub fn collect_std_api_snapshot(std_root: &Path) -> anyhow::Result<StdApiSnapshot> {
    let mut files = Vec::new();
    collect_std_files(std_root, &mut files)?;
    files.sort();

    let mut symbols: BTreeMap<StdApiSymbol, ApiParameters> = BTreeMap::new();
    let crate_only = |module: &str, declared, name: &str| {
        effective_visibility(module, declared, name) == ast::Visibility::Crate
    };
    let mut index = ModeIndex::default();
    for file in files {
        let source = fs::read_to_string(&file)?;
        let (program, diags) = parser::parse(&source, &file.to_string_lossy());
        if diags.iter().any(|d| d.is_error()) {
            let codes = diags
                .iter()
                .map(|d| format!("{}:{}", d.code, d.message))
                .collect::<Vec<_>>()
                .join(", ");
            anyhow::bail!("failed to parse std API file {}: {}", file.display(), codes);
        }
        let Some(program) = program else {
            continue;
        };
        let module = program
            .module
            .as_ref()
            .map(|m| m.path.join("."))
            .unwrap_or_else(|| file.to_string_lossy().to_string());
        let unstable_types = unstable_types(&program);

        for item in &program.items {
            let (kind, signature) = match item {
                ast::Item::Function(func) => render_function_item(func),
                ast::Item::Struct(strukt) => ("struct", render_struct_signature(strukt)),
                ast::Item::Enum(enm) => ("enum", render_enum_signature(enm)),
                ast::Item::Trait(trait_def) => ("trait", render_trait_signature(trait_def)),
                ast::Item::Impl(impl_def) => ("impl", render_impl_signature(impl_def)),
                ast::Item::Effect(effect) => ("effect", format!("{};", effect.name)),
            };
            let mut symbol = StdApiSymbol::new(&module, kind, signature);
            let (declared, name) = match item {
                ast::Item::Function(it) => (it.visibility, it.name.as_str()),
                ast::Item::Struct(it) => (it.visibility, it.name.as_str()),
                ast::Item::Enum(it) => (it.visibility, it.name.as_str()),
                ast::Item::Trait(it) => (it.visibility, it.name.as_str()),
                ast::Item::Effect(it) => (it.visibility, it.name.as_str()),
                // It has no modifier: it is visible where its trait and type are.
                ast::Item::Impl(_) => (ast::Visibility::Public, ""),
            };
            symbol.unstable = is_unstable(item_attributes(item))
                || types_of_impl(item).any(|name| unstable_types.contains(name));
            if crate_only(&module, declared, name) {
                symbol.visibility = Some(CRATE_ONLY.to_string());
            }
            if let ast::Item::Struct(it) = item {
                let hidden = (it.fields.iter())
                    .filter(|field| crate_only(&module, field.visibility, &field.name));
                symbol.crate_fields = hidden.map(|field| field.name.clone()).collect();
            }
            for (of, method) in methods_of(item) {
                let signature = format!("{of}::{}", render_function_signature(method));
                let of_item = symbol.unstable;
                let mut symbol = StdApiSymbol::new(&module, "fn", signature);
                symbol.unstable = of_item || is_unstable(&method.attrs);
                if crate_only(&module, method.visibility, &method.name) {
                    symbol.visibility = Some(CRATE_ONLY.to_string());
                }
                symbols.entry(symbol).or_default();
            }
            let parameters = symbols.entry(symbol).or_default();
            match item {
                ast::Item::Function(func) => {
                    let found = api_parameters(&mut index, &file, func)?;
                    parameters.modes.extend(found.modes);
                    parameters.changes.extend(found.changes);
                }
                ast::Item::Impl(impl_def) => {
                    for method in &impl_def.methods {
                        let name = method.name.rsplit("::").next().unwrap_or(&method.name);
                        let of_method = |param: String| format!("{name}.{param}");
                        let found = api_parameters(&mut index, &file, method)?;
                        let modes = found.modes.into_iter();
                        let modes = modes.map(|(param, mode)| (of_method(param), mode));
                        parameters.modes.extend(modes);
                        let changes = found.changes.into_iter().map(of_method);
                        parameters.changes.extend(changes);
                    }
                }
                _ => {}
            }
        }
    }

    Ok(StdApiSnapshot {
        schema_version: UNSTABLE_SCHEMA_VERSION,
        symbols: symbols
            .into_iter()
            .map(|(symbol, found)| StdApiSymbol {
                modes: found.modes,
                changes: found.changes,
                ..symbol
            })
            .collect(),
    })
}

fn item_attributes(item: &ast::Item) -> &[ast::Attribute] {
    match item {
        ast::Item::Function(it) => &it.attrs,
        ast::Item::Struct(it) => &it.attrs,
        ast::Item::Enum(it) => &it.attrs,
        ast::Item::Trait(it) => &it.attrs,
        ast::Item::Impl(_) | ast::Item::Effect(_) => &[],
    }
}

/// The structs, enums and traits of a module that have `#[unstable]`. An `impl` block for one
/// of them is unstable too.
fn unstable_types(program: &ast::Program) -> BTreeSet<&str> {
    let marked = program
        .items
        .iter()
        .filter(|item| is_unstable(item_attributes(item)));
    let names = marked.filter_map(|item| match item {
        ast::Item::Struct(it) => Some(it.name.as_str()),
        ast::Item::Enum(it) => Some(it.name.as_str()),
        ast::Item::Trait(it) => Some(it.name.as_str()),
        ast::Item::Function(_) | ast::Item::Impl(_) | ast::Item::Effect(_) => None,
    });
    names.collect()
}

/// The names in the head of an `impl` block: its trait, if there is one, and its type.
fn types_of_impl(item: &ast::Item) -> impl Iterator<Item = &str> {
    let block = match item {
        ast::Item::Impl(it) => Some(it),
        _ => None,
    };
    block.into_iter().flat_map(|it| {
        let arguments = it.trait_args.iter().filter_map(|ty| match &ty.kind {
            ast::TypeKind::Named { name, .. } => Some(name.as_str()),
            _ => None,
        });
        std::iter::once(it.trait_name.as_str()).chain(arguments)
    })
}

/// The methods of a trait and of an `impl` without a trait, with the name of the block. The
/// signature of the block does not show them. The `impl` of a trait has the methods of the
/// trait.
fn methods_of(item: &ast::Item) -> Vec<(&str, &ast::Function)> {
    let (of, methods) = match item {
        ast::Item::Trait(it) => (&it.name, &it.methods),
        ast::Item::Impl(it) if it.is_inherent => (&it.trait_name, &it.methods),
        _ => return Vec::new(),
    };
    methods.iter().map(|it| (of.as_str(), it)).collect()
}

/// The fields `modes` and `changes` of a [`StdApiSymbol`].
#[derive(Default)]
struct ApiParameters {
    modes: BTreeMap<String, ApiMode>,
    changes: BTreeSet<String>,
}

fn api_parameters(
    index: &mut ModeIndex,
    file: &Path,
    func: &ast::Function,
) -> anyhow::Result<ApiParameters> {
    if has_only_plain_parameters(func) {
        return Ok(ApiParameters::default());
    }
    let path = machine_paths::canonical_machine_path(file);
    let place = (path.as_str(), func.span.start, func.name.as_str());
    index.complete(std::iter::once(place));
    let Some(modes) = index.get(place.0, place.1, place.2) else {
        anyhow::bail!(
            "the parameter modes of `{}` are not known: {} does not compile; run `aic check` on it",
            func.name,
            file.display()
        );
    };
    let unique = modes.iter().filter(|param| param.can_be_unique());
    Ok(ApiParameters {
        modes: unique
            .map(|param| (param.name.clone(), ApiMode::of(param)))
            .collect(),
        changes: changes_without_lending(func, modes).into_iter().collect(),
    })
}

/// Nothing that `baseline` has as unstable can break: no promise covers it.
pub fn compare_snapshots(current: &StdApiSnapshot, baseline: &StdApiSnapshot) -> CompatReport {
    let known_before = baseline;
    let promised = baseline.symbols.iter().filter(|symbol| !symbol.unstable);
    let baseline = &StdApiSnapshot {
        schema_version: baseline.schema_version,
        symbols: promised.cloned().collect(),
    };
    let declarations = |snapshot: &StdApiSnapshot| {
        let symbols = snapshot.symbols.iter();
        symbols
            .map(StdApiSymbol::declaration)
            .collect::<BTreeSet<_>>()
    };
    let current_set = declarations(current);
    let baseline_set = declarations(baseline);

    let breaking = baseline_set
        .difference(&current_set)
        .cloned()
        .collect::<Vec<_>>();
    let additions = current_set
        .difference(&declarations(known_before))
        .cloned()
        .collect::<Vec<_>>();

    let (breaking_modes, compatible_modes) =
        mode_changes(current, baseline)
            .into_iter()
            .partition(|change| {
                change.current.unwrap_or(ApiMode::Borrows)
                    > change.baseline.unwrap_or(ApiMode::Borrows)
            });

    let (breaking_changes, compatible_changes) = new_changes(current, baseline)
        .into_iter()
        .partition(|change| change.is_new);

    let (compatible_visibilities, breaking_visibilities) = visibility_changes(current, baseline)
        .into_iter()
        .partition(|change| change.is_public);

    CompatReport {
        breaking,
        additions,
        breaking_modes,
        compatible_modes,
        breaking_changes,
        compatible_changes,
        breaking_visibilities,
        compatible_visibilities,
        breaking_marks: new_marks(current, baseline),
    }
}

/// The stable symbols of `baseline` that are unstable now.
fn new_marks(current: &StdApiSnapshot, baseline: &StdApiSnapshot) -> Vec<StdApiSymbol> {
    let marked = current.symbols.iter().filter(|symbol| symbol.unstable);
    let marked: BTreeSet<_> = marked.map(StdApiSymbol::declaration).collect();
    let stable = baseline.symbols.iter().map(StdApiSymbol::declaration);
    stable.filter(|symbol| marked.contains(symbol)).collect()
}

/// The symbols of both snapshots, and their fields, that are public in only one of them. A
/// snapshot before version 4 does not know it.
fn visibility_changes(
    current: &StdApiSnapshot,
    baseline: &StdApiSnapshot,
) -> Vec<VisibilityChange> {
    if current.schema_version.min(baseline.schema_version) < VISIBILITY_SCHEMA_VERSION {
        return Vec::new();
    }
    let now: BTreeMap<_, _> = (current.symbols.iter())
        .map(|symbol| (symbol.declaration(), symbol))
        .collect();
    let mut changes = Vec::new();
    for before in &baseline.symbols {
        let Some(after) = now.get(&before.declaration()) else {
            continue;
        };
        let mut push = |field: Option<&String>, is_public| {
            changes.push(VisibilityChange {
                module: before.module.clone(),
                signature: before.signature.clone(),
                field: field.cloned(),
                is_public,
            });
        };
        if before.visibility != after.visibility {
            push(None, after.visibility.is_none());
        }
        for field in before
            .crate_fields
            .symmetric_difference(&after.crate_fields)
        {
            push(Some(field), before.crate_fields.contains(field));
        }
    }
    changes
}

/// The changed modes of the symbols that both snapshots have. A snapshot of
/// version 1 does not know its modes, so there is nothing to compare.
fn mode_changes(current: &StdApiSnapshot, baseline: &StdApiSnapshot) -> Vec<ModeChange> {
    if current.schema_version.min(baseline.schema_version) < MODES_SCHEMA_VERSION {
        return Vec::new();
    }
    let modes_of: BTreeMap<_, _> = current
        .symbols
        .iter()
        .map(|symbol| (symbol.declaration(), &symbol.modes))
        .collect();
    let mut changes = Vec::new();
    for symbol in &baseline.symbols {
        let Some(modes) = modes_of.get(&symbol.declaration()) else {
            continue;
        };
        let names: BTreeSet<_> = symbol.modes.keys().chain(modes.keys()).collect();
        for name in names {
            let (before, now) = (symbol.modes.get(name), modes.get(name));
            if before != now {
                changes.push(ModeChange {
                    module: symbol.module.clone(),
                    signature: symbol.signature.clone(),
                    parameter: name.clone(),
                    baseline: before.copied(),
                    current: now.copied(),
                });
            }
        }
    }
    changes
}

/// The parameters that only one of the snapshots changes, of the symbols in both. A
/// snapshot before version 5 does not know them.
fn new_changes(current: &StdApiSnapshot, baseline: &StdApiSnapshot) -> Vec<NewChange> {
    if current.schema_version.min(baseline.schema_version) < CHANGES_SCHEMA_VERSION {
        return Vec::new();
    }
    let now: BTreeMap<_, _> = (current.symbols.iter())
        .map(|symbol| (symbol.declaration(), &symbol.changes))
        .collect();
    let mut found = Vec::new();
    for before in &baseline.symbols {
        let Some(after) = now.get(&before.declaration()) else {
            continue;
        };
        for parameter in before.changes.symmetric_difference(after) {
            found.push(NewChange {
                module: before.module.clone(),
                signature: before.signature.clone(),
                parameter: parameter.clone(),
                is_new: after.contains(parameter),
            });
        }
    }
    found
}

pub fn default_std_root() -> anyhow::Result<PathBuf> {
    crate::toolchain::default_std_root_for_tools()
}

fn collect_std_files(root: &Path, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    let mut entries = fs::read_dir(root)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.path());

    for entry in entries {
        let path = entry.path();
        if is_hidden(&path) {
            continue;
        }
        if path.is_dir() {
            collect_std_files(&path, out)?;
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) == Some("aic") {
            out.push(path);
        }
    }

    Ok(())
}

/// The kind and the signature of a function, a constant or a type alias.
fn render_function_item(func: &ast::Function) -> (&'static str, String) {
    let ty = render_type(&func.ret_type);
    if let Some(name) = ast::decode_internal_type_alias(&func.name) {
        let generics = render_generics(&func.generics) + &render_where_clause(&func.generics);
        return ("type", format!("{name}{generics} = {ty}"));
    }
    match ast::decode_internal_const(&func.name) {
        Some(name) => ("const", format!("{name}: {ty}")),
        None => ("fn", render_function_signature(func)),
    }
}

pub(crate) fn render_function_signature(func: &ast::Function) -> String {
    let generics =
        ast::function_generics_text(&func.generics, &func.effect_variables, &render_type);
    let params = func
        .params
        .iter()
        .map(|param| format!("{}: {}", param.name, render_type(&param.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    let clause = |word: &str, names: &[String]| match names.is_empty() {
        true => String::new(),
        false => format!(" {word} {{ {} }}", names.join(", ")),
    };
    format!(
        "{}{}({}) -> {}{}{}{}",
        func.name,
        generics,
        params,
        ast::return_type_text(&func.ret_type, render_type),
        render_where_clause(&func.generics),
        clause("effects", &func.effects),
        clause("capabilities", &func.capabilities)
    )
}

fn render_struct_signature(strukt: &ast::StructDef) -> String {
    let generics = render_generics(&strukt.generics) + &render_where_clause(&strukt.generics);
    if strukt.shape.is_one_value() {
        let of = &strukt.fields[0].ty;
        return format!("{}{generics} = {}", strukt.name, render_type(of));
    }
    let fields = strukt
        .fields
        .iter()
        .map(|field| format!("{}: {}", field.name, render_type(&field.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{}{} {{ {} }}", strukt.name, generics, fields)
}

fn render_enum_signature(enm: &ast::EnumDef) -> String {
    let generics = render_generics(&enm.generics) + &render_where_clause(&enm.generics);
    let variants = enm
        .variants
        .iter()
        .map(|variant| match &variant.payload {
            Some(payload) => format!("{}({})", variant.name, render_type(payload)),
            None => variant.name.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("{}{} {{ {} }}", enm.name, generics, variants)
}

fn render_trait_signature(trait_def: &ast::TraitDef) -> String {
    let generics = render_generics(&trait_def.generics);
    let supertraits = ast::supertrait_clause(&trait_def.supertraits, render_type);
    let where_clause = render_where_clause(&trait_def.generics);
    let types = render_associated_types(&trait_def.types);
    format!(
        "{}{generics}{supertraits}{where_clause}{types};",
        trait_def.name
    )
}

fn render_impl_signature(impl_def: &ast::ImplDef) -> String {
    let args = impl_def
        .trait_args
        .iter()
        .map(render_type)
        .collect::<Vec<_>>()
        .join(", ");
    // Without a bound, the head says all that a caller can depend on.
    let has_bounds =
        (impl_def.generics.iter()).any(|it| !(it.bounds.is_empty() && it.items.is_empty()));
    let generics = match has_bounds {
        true => render_generics(&impl_def.generics),
        false => String::new(),
    };
    let where_clause = render_where_clause(&impl_def.generics);
    let types = render_associated_types(&impl_def.types);
    format!(
        "{generics}{}[{args}]{where_clause}{types};",
        impl_def.trait_name
    )
}

/// ` { type Item: Show; }`, or nothing.
fn render_associated_types(types: &[ast::AssociatedType<ast::TypeExpr>]) -> String {
    let types = types
        .iter()
        .map(|it| ast::associated_type_text(it, &render_type));
    let types: Vec<_> = types.collect();
    match types.is_empty() {
        true => String::new(),
        false => format!(" {{ {} }}", types.join(" ")),
    }
}

fn render_where_clause(generics: &[ast::GenericParam]) -> String {
    let items = generics.iter().flat_map(|it| &it.items);
    ast::where_clause(items, &render_type)
}

fn render_generics(generics: &[ast::GenericParam]) -> String {
    if generics.is_empty() {
        String::new()
    } else {
        format!(
            "[{}]",
            generics
                .iter()
                .map(|it| ast::type_parameter_text(&it.name, &it.bounds, &it.items, &render_type))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

pub(crate) fn render_type(ty: &ast::TypeExpr) -> String {
    if let Some((owner, name)) = crate::ast::associated_type(ty) {
        return format!("{}::{name}", render_type(owner));
    }
    match &ty.kind {
        ast::TypeKind::Unit => "()".to_string(),
        ast::TypeKind::DynTrait { trait_name } => format!("dyn {trait_name}"),
        ast::TypeKind::Named { name, args } if name == "Fn" => {
            ast::function_type_text(args, render_type)
        }
        ast::TypeKind::Named { name, args } => {
            if args.is_empty() {
                name.clone()
            } else {
                format!(
                    "{}[{}]",
                    name,
                    args.iter().map(render_type).collect::<Vec<_>>().join(", ")
                )
            }
        }
        ast::TypeKind::Hole => "_".to_string(),
        ast::TypeKind::WithEffects { result, .. } => render_type(result),
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::{
        collect_std_api_snapshot, compare_snapshots, find_deprecated_api, StdApiSnapshot,
        StdApiSymbol, CHANGES_SCHEMA_VERSION, DEPRECATED_APIS, UNSTABLE_SCHEMA_VERSION,
    };

    #[test]
    fn finds_deprecated_api_entry() {
        let deprecated = find_deprecated_api("std.time", "now").expect("deprecated entry");
        assert_eq!(deprecated.replacement, "std.time.now_ms");
    }

    #[test]
    fn no_api_is_deprecated_since_a_later_version_than_this_one() {
        let parts = |version: &str| {
            let parts = version.split('.').map(|part| part.parse::<u32>());
            parts.collect::<Result<Vec<_>, _>>().expect(version)
        };
        let this = parts(env!("CARGO_PKG_VERSION"));
        for api in DEPRECATED_APIS {
            assert!(parts(api.since) <= this, "{}.{}", api.module, api.symbol);
        }
    }

    #[test]
    fn finds_deprecated_concurrency_migration_entries() {
        let mutex = find_deprecated_api("std.concurrent", "mutex_int")
            .expect("mutex_int deprecation entry");
        assert_eq!(mutex.replacement, "std.concurrent.try_new_mutex[Int]");
        let lock =
            find_deprecated_api("std.concurrent", "lock_int").expect("lock_int deprecation entry");
        assert_eq!(lock.replacement, "std.concurrent.lock[Int]");
        let unlock = find_deprecated_api("std.concurrent", "unlock_int")
            .expect("unlock_int deprecation entry");
        assert_eq!(unlock.replacement, "std.concurrent.unlock_guard[Int]");
    }

    #[test]
    fn a_constructor_with_a_zero_handle_names_its_fallible_form() {
        for (name, replacement) in [
            ("channel", "try_channel"),
            ("buffered_channel", "try_buffered_channel"),
            ("bytes_channel", "try_channel[Bytes]"),
            ("spawn", "try_spawn"),
            ("spawn_named", "try_spawn_named"),
            ("scoped", "try_scoped"),
            ("scope_spawn", "try_scope_spawn"),
            ("arc_new", "try_arc_new"),
            ("arc_clone", "try_arc_clone"),
            ("atomic_int", "try_atomic_int"),
            ("atomic_bool", "try_atomic_bool"),
            ("thread_local", "try_thread_local"),
            ("new_mutex", "try_new_mutex"),
            ("new_rwlock", "try_new_rwlock"),
        ] {
            let entry = find_deprecated_api("std.concurrent", name).expect(name);
            assert_eq!(entry.replacement, format!("std.concurrent.{replacement}"));
            let base = replacement.split('[').next().expect("name");
            assert!(find_deprecated_api("std.concurrent", base).is_none());
        }
        assert!(find_deprecated_api("std.proc", "spawn").is_none());
    }

    #[test]
    fn compare_snapshots_reports_breaking_and_additions() {
        let baseline = StdApiSnapshot {
            schema_version: 1,
            symbols: vec![StdApiSymbol::new(
                "std.time",
                "fn",
                "now() -> Int effects { time }".to_string(),
            )],
        };
        let current = StdApiSnapshot {
            schema_version: 1,
            symbols: vec![StdApiSymbol::new(
                "std.time",
                "fn",
                "now_ms() -> Int effects { time }".to_string(),
            )],
        };
        let report = compare_snapshots(&current, &baseline);
        assert_eq!(report.breaking.len(), 1);
        assert_eq!(report.additions.len(), 1);
    }

    #[test]
    fn a_function_that_starts_to_change_a_parameter_breaks_its_callers() {
        let snapshot = |changes: &[&str]| {
            let signature = "add(m: Map[Int, Int]) -> Map[Int, Int]".to_string();
            let mut symbol = StdApiSymbol::new("std.sums", "fn", signature);
            symbol.changes = changes.iter().map(|name| name.to_string()).collect();
            StdApiSnapshot {
                schema_version: CHANGES_SCHEMA_VERSION,
                symbols: vec![symbol],
            }
        };
        let report = compare_snapshots(&snapshot(&["m"]), &snapshot(&[]));
        assert!(!report.is_compatible());
        assert_eq!(
            report.breaking_changes[0].to_string(),
            "the function starts to change 'm': std.sums add(m: Map[Int, Int]) -> Map[Int, Int]"
        );
        let report = compare_snapshots(&snapshot(&[]), &snapshot(&["m"]));
        assert!(report.is_compatible());
        assert_eq!(report.compatible_changes.len(), 1);
        let mut old = snapshot(&[]);
        old.schema_version = CHANGES_SCHEMA_VERSION - 1;
        assert!(compare_snapshots(&snapshot(&["m"]), &old).is_compatible());
    }

    #[test]
    fn a_promise_does_not_cover_what_is_unstable() {
        let snapshot = |symbols: &[(&str, bool)]| StdApiSnapshot {
            schema_version: UNSTABLE_SCHEMA_VERSION,
            symbols: (symbols.iter())
                .map(|(signature, unstable)| StdApiSymbol {
                    unstable: *unstable,
                    ..StdApiSymbol::new("std.new", "fn", signature.to_string())
                })
                .collect(),
        };
        let unstable = snapshot(&[("f() -> Int", true)]);
        let stable = snapshot(&[("f() -> Int", false)]);
        for now in [
            snapshot(&[]),
            snapshot(&[("f() -> Bool", true)]),
            stable.clone(),
        ] {
            assert!(compare_snapshots(&now, &unstable).is_compatible());
        }
        assert!(compare_snapshots(&stable, &unstable).additions.is_empty());

        let report = compare_snapshots(&unstable, &stable);
        assert!(!report.is_compatible() && report.breaking.is_empty());
        assert_eq!(report.breaking_marks[0].signature, "f() -> Int");
        assert!(!compare_snapshots(&snapshot(&[]), &stable).is_compatible());
    }

    #[test]
    fn collects_snapshot_from_std_dir() {
        let dir = tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("time.aic"),
            r#"module std.time;
fn now_ms() -> Int effects { time } { 0 }
const LIMIT: Int = 3;
type Stamp = Int;
type Pairs[T] = Vec[T];
"#,
        )
        .expect("write std file");

        let snapshot = collect_std_api_snapshot(dir.path()).expect("snapshot");
        assert_eq!(snapshot.schema_version, UNSTABLE_SCHEMA_VERSION);
        let found: Vec<_> = (snapshot.symbols.iter())
            .map(|it| (it.kind.as_str(), it.signature.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("const", "LIMIT: Int"),
                ("fn", "now_ms() -> Int effects { time }"),
                ("type", "Pairs[T] = Vec[T]"),
                ("type", "Stamp = Int"),
            ]
        );

        // A baseline of an older version has the internal names.
        let old = |signature: &str| StdApiSymbol::new("std.time", "fn", signature.to_string());
        let baseline = StdApiSnapshot {
            schema_version: 2,
            symbols: vec![
                old("__aic_const__LIMIT() -> Int"),
                old("__aic_type_alias__Stamp() -> String"),
                old("now_ms() -> Int effects { time }"),
            ],
        };
        let report = compare_snapshots(&snapshot, &baseline);
        let names = |found: &[StdApiSymbol]| -> Vec<String> {
            found.iter().map(|it| it.signature.clone()).collect()
        };
        assert_eq!(names(&report.breaking), ["Stamp = String"]);
        assert_eq!(
            names(&report.additions),
            ["Pairs[T] = Vec[T]", "Stamp = Int"]
        );
    }
}
