use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::ast::{
    decode_internal_const, decode_internal_type_alias, is_dereference, BinOp, UnaryOp, DEREF_FIELD,
    DISCARD_BINDING, REFERENCE_FIELD,
};
use crate::build_cache::BuildCache;
use crate::contracts::checked_proofs::Check;
use crate::diagnostics::{Diagnostic, DiagnosticError};
use crate::field_names;
use crate::ir;
use crate::ownership::ParamMode;
use crate::package_loader::Sources;
use crate::projection;
use crate::telemetry;
use crate::totality::Operation;

mod runtime;
pub use self::memory_counts::{code_fingerprint, CountedCode, CountedFile};
use self::runtime::runtime_c_source;

pub(crate) mod divisor_facts;
use self::checked_proofs::{CheckOf, ProvedCalls};
use self::divisor_facts::DivisorFact;
pub(crate) mod overflow_facts;
pub(crate) use self::c_callers::CCode;
pub(crate) use self::checked_proofs::PROVED_CALL;
pub(crate) use self::edited_source::EditedSource;
use self::generator_arith::{ArithOp, Fit, OverflowOperand};
pub(crate) use self::generator_box::{BOX_OWN, PANIC_IF_EMPTY, PANIC_OF_EMPTY_PLACE};
pub(crate) use self::generator_memory::PUT_OFF_LABEL;
use self::objects::{name_of_part, Objects, Source, AS_BITCODE, FIRST_CLANG_THAT_JOINS, NO_TUNING};
use self::panic_place::{modules_of_contracts, Callers, PanicPlace, SourceFiles};
use self::type_names::TypeText;

mod async_keep;
mod c_callers;
mod checked_proofs;
mod debug_info;
mod debug_nodes;
mod debug_printers;
mod debug_types;
mod edited_source;
mod enum_layout;
mod generator_arbitrary;
mod generator_arguments;
mod generator_arith;
mod generator_borrow;
mod generator_box;
mod generator_collections;
mod generator_concurrency;
mod generator_control_flow;
mod generator_convert;
mod generator_core;
mod generator_crypto;
mod generator_derives;
mod generator_dyn;
mod generator_element_access;
mod generator_fs_dir;
mod generator_fs_env;
mod generator_functions;
mod generator_io;
mod generator_json_objects;
mod generator_json_path;
mod generator_json_read;
mod generator_json_regex;
mod generator_json_schema;
mod generator_json_write;
mod generator_map;
mod generator_match;
mod generator_measures;
mod generator_memory;
mod generator_net_tls_buffer;
mod generator_panic;
mod generator_path_proc;
mod generator_place;
mod generator_programs;
mod generator_reference;
mod generator_refill;
mod generator_shared_objects;
mod generator_string_math;
mod generator_tail_call;
mod generator_text;
mod generator_text_loop;
mod generator_traits;
mod memory_counts;
mod objects;
mod optimized_parts;
mod owner_marks;
mod panic_place;
mod parts;
mod reach;
pub(crate) mod runtime_declarations;
mod type_names;
mod unwind;

#[cfg(test)]
mod tests;

const TUPLE_INTERNAL_NAME: &str = "Tuple";

#[derive(Debug, Clone, Copy)]
pub struct IntrinsicSignatureShape {
    pub params: &'static [&'static str],
    pub ret: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct IntrinsicBindingExpectation {
    pub intrinsic: &'static str,
    pub runtime_symbol: &'static str,
    pub signatures: &'static [IntrinsicSignatureShape],
}

const INTRINSIC_BINDING_EXPECTATIONS: &[IntrinsicBindingExpectation] = &[
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_join_intrinsic",
        runtime_symbol: "aic_rt_conc_join",
        signatures: &[IntrinsicSignatureShape {
            params: &["Task[Int]"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_join_timeout_intrinsic",
        runtime_symbol: "aic_rt_conc_join_timeout",
        signatures: &[IntrinsicSignatureShape {
            params: &["Task[Int]", "Int"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_cancel_intrinsic",
        runtime_symbol: "aic_rt_conc_cancel",
        signatures: &[IntrinsicSignatureShape {
            params: &["Task[Int]"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_spawn_fn_intrinsic",
        runtime_symbol: "aic_rt_conc_spawn_fn",
        signatures: &[IntrinsicSignatureShape {
            params: &["Fn[T]"],
            ret: "Result[Task[T], ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_spawn_fn_named_intrinsic",
        runtime_symbol: "aic_rt_conc_spawn_fn_named",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "Fn[T]"],
            ret: "Result[Task[T], ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_spawn_fn_stack_intrinsic",
        runtime_symbol: "aic_rt_conc_spawn_fn_stack",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Fn[T]"],
            ret: "Result[Task[T], ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_join_value_intrinsic",
        runtime_symbol: "aic_rt_conc_join_value",
        signatures: &[IntrinsicSignatureShape {
            params: &["Task[T]"],
            ret: "Result[T, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_poll_value_intrinsic",
        runtime_symbol: "aic_rt_conc_join_poll",
        signatures: &[IntrinsicSignatureShape {
            params: &["Task[T]"],
            ret: "Result[Option[T], ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_cancel_value_intrinsic",
        runtime_symbol: "aic_rt_conc_cancel",
        signatures: &[IntrinsicSignatureShape {
            params: &["Task[T]"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_scope_new_intrinsic",
        runtime_symbol: "aic_rt_conc_scope_new",
        signatures: &[IntrinsicSignatureShape {
            params: &[],
            ret: "Result[Scope, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_scope_spawn_fn_intrinsic",
        runtime_symbol: "aic_rt_conc_scope_spawn_fn",
        signatures: &[IntrinsicSignatureShape {
            params: &["Scope", "Fn[T]"],
            ret: "Result[Task[T], ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_scope_join_all_intrinsic",
        runtime_symbol: "aic_rt_conc_scope_join_all",
        signatures: &[IntrinsicSignatureShape {
            params: &["Scope"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_scope_cancel_intrinsic",
        runtime_symbol: "aic_rt_conc_scope_cancel",
        signatures: &[IntrinsicSignatureShape {
            params: &["Scope"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_scope_close_intrinsic",
        runtime_symbol: "aic_rt_conc_scope_close",
        signatures: &[IntrinsicSignatureShape {
            params: &["Scope"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_fs_async_spawn_intrinsic",
        runtime_symbol: "aic_rt_fs_async_spawn",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "Fn[T]"],
            ret: "Result[Task[T], ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_fs_async_submit_allowed_intrinsic",
        runtime_symbol: "aic_rt_fs_async_submit_allowed",
        signatures: &[IntrinsicSignatureShape {
            params: &[],
            ret: "Result[Bool, FsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_fs_async_shutdown_intrinsic",
        runtime_symbol: "aic_rt_fs_async_shutdown",
        signatures: &[IntrinsicSignatureShape {
            params: &[],
            ret: "Result[Bool, FsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_fs_async_pressure_intrinsic",
        runtime_symbol: "aic_rt_fs_async_pressure",
        signatures: &[IntrinsicSignatureShape {
            params: &[],
            ret: "Result[FsAsyncRuntimePressure, FsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_channel_int_intrinsic",
        runtime_symbol: "aic_rt_conc_channel_int",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_send_value_intrinsic",
        runtime_symbol: "aic_rt_conc_send_value",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "T", "Int"],
            ret: "Result[Bool, ChannelError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_recv_value_intrinsic",
        runtime_symbol: "aic_rt_conc_recv_value",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int", "Option[T]"],
            ret: "Result[T, ChannelError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_wait_pair_intrinsic",
        runtime_symbol: "aic_rt_conc_wait_pair",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int", "Int"],
            ret: "Int",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_wait_any_intrinsic",
        runtime_symbol: "aic_rt_conc_wait_any",
        signatures: &[IntrinsicSignatureShape {
            params: &["Vec[Receiver[T]]", "Int"],
            ret: "Int",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_clock_ms_intrinsic",
        runtime_symbol: "aic_rt_conc_clock_ms",
        signatures: &[IntrinsicSignatureShape {
            params: &[],
            ret: "Int",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_close_channel_intrinsic",
        runtime_symbol: "aic_rt_conc_close_channel",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_mutex_int_intrinsic",
        runtime_symbol: "aic_rt_conc_mutex_int",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[IntMutex, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_mutex_lock_intrinsic",
        runtime_symbol: "aic_rt_conc_mutex_lock",
        signatures: &[IntrinsicSignatureShape {
            params: &["IntMutex", "Int"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_mutex_unlock_intrinsic",
        runtime_symbol: "aic_rt_conc_mutex_unlock",
        signatures: &[IntrinsicSignatureShape {
            params: &["IntMutex", "Int"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_mutex_close_intrinsic",
        runtime_symbol: "aic_rt_conc_mutex_close",
        signatures: &[IntrinsicSignatureShape {
            params: &["IntMutex"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_rwlock_int_intrinsic",
        runtime_symbol: "aic_rt_conc_rwlock_int",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[IntRwLock, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_rwlock_read_intrinsic",
        runtime_symbol: "aic_rt_conc_rwlock_read",
        signatures: &[IntrinsicSignatureShape {
            params: &["IntRwLock", "Int"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_rwlock_write_lock_intrinsic",
        runtime_symbol: "aic_rt_conc_rwlock_write_lock",
        signatures: &[IntrinsicSignatureShape {
            params: &["IntRwLock", "Int"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_rwlock_write_unlock_intrinsic",
        runtime_symbol: "aic_rt_conc_rwlock_write_unlock",
        signatures: &[IntrinsicSignatureShape {
            params: &["IntRwLock", "Int"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_rwlock_close_intrinsic",
        runtime_symbol: "aic_rt_conc_rwlock_close",
        signatures: &[IntrinsicSignatureShape {
            params: &["IntRwLock"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_lock_clear_panic_intrinsic",
        runtime_symbol: "aic_rt_conc_lock_clear_panic",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Bool"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_payload_store_value_intrinsic",
        runtime_symbol: "aic_rt_conc_payload_store_value",
        signatures: &[IntrinsicSignatureShape {
            params: &["T"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_payload_take_value_intrinsic",
        runtime_symbol: "aic_rt_conc_payload_take_value",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Option[T]"],
            ret: "Result[T, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_payload_drop_intrinsic",
        runtime_symbol: "aic_rt_conc_payload_drop",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_arc_new_intrinsic",
        runtime_symbol: "aic_rt_conc_arc_new",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_arc_clone_intrinsic",
        runtime_symbol: "aic_rt_conc_arc_clone",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_arc_get_intrinsic",
        runtime_symbol: "aic_rt_conc_arc_get",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[String, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_arc_new_value_intrinsic",
        runtime_symbol: "aic_rt_conc_arc_new_value",
        signatures: &[IntrinsicSignatureShape {
            params: &["T"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_arc_get_value_intrinsic",
        runtime_symbol: "aic_rt_conc_arc_get_value",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Option[T]"],
            ret: "Result[T, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_arc_strong_count_intrinsic",
        runtime_symbol: "aic_rt_conc_arc_strong_count",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_atomic_int_intrinsic",
        runtime_symbol: "aic_rt_conc_atomic_int_new",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_atomic_load_intrinsic",
        runtime_symbol: "aic_rt_conc_atomic_int_load",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_atomic_store_intrinsic",
        runtime_symbol: "aic_rt_conc_atomic_int_store",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_atomic_add_intrinsic",
        runtime_symbol: "aic_rt_conc_atomic_int_add",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_atomic_sub_intrinsic",
        runtime_symbol: "aic_rt_conc_atomic_int_sub",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_atomic_cas_intrinsic",
        runtime_symbol: "aic_rt_conc_atomic_int_cas",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int", "Int"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_atomic_bool_intrinsic",
        runtime_symbol: "aic_rt_conc_atomic_bool_new",
        signatures: &[IntrinsicSignatureShape {
            params: &["Bool"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_atomic_load_bool_intrinsic",
        runtime_symbol: "aic_rt_conc_atomic_bool_load",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_atomic_store_bool_intrinsic",
        runtime_symbol: "aic_rt_conc_atomic_bool_store",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Bool"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_atomic_swap_bool_intrinsic",
        runtime_symbol: "aic_rt_conc_atomic_bool_swap",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Bool"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_tl_new_intrinsic",
        runtime_symbol: "aic_rt_conc_tl_new",
        signatures: &[IntrinsicSignatureShape {
            params: &["Fn[T]"],
            ret: "Result[Int, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_tl_get_intrinsic",
        runtime_symbol: "aic_rt_conc_tl_get",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[T, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_conc_tl_set_intrinsic",
        runtime_symbol: "aic_rt_conc_tl_set",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "T"],
            ret: "Result[Bool, ConcurrencyError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_proc_spawn_intrinsic",
        runtime_symbol: "aic_rt_proc_spawn",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "Result[Int, ProcError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_proc_wait_intrinsic",
        runtime_symbol: "aic_rt_proc_wait",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Int, ProcError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_proc_kill_intrinsic",
        runtime_symbol: "aic_rt_proc_kill",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, ProcError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_proc_run_intrinsic",
        runtime_symbol: "aic_rt_proc_run",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "Result[ProcOutput, ProcError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_proc_pipe_intrinsic",
        runtime_symbol: "aic_rt_proc_pipe",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "String"],
            ret: "Result[ProcOutput, ProcError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_proc_run_with_intrinsic",
        runtime_symbol: "aic_rt_proc_run_with",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "RunOptions"],
            ret: "Result[ProcOutput, ProcError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_proc_run_programs_intrinsic",
        runtime_symbol: "aic_rt_proc_run_programs",
        signatures: &[IntrinsicSignatureShape {
            params: &["Vec[Vec[String]]", "RunOptions"],
            ret: "Result[ProcOutput, ProcError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_proc_spawn_program_intrinsic",
        runtime_symbol: "aic_rt_proc_spawn_program",
        signatures: &[IntrinsicSignatureShape {
            params: &["Vec[String]", "RunOptions", "Bool"],
            ret: "Result[Int, ProcError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_proc_is_running_intrinsic",
        runtime_symbol: "aic_rt_proc_is_running",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, ProcError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_proc_current_pid_intrinsic",
        runtime_symbol: "aic_rt_proc_current_pid",
        signatures: &[IntrinsicSignatureShape {
            params: &[],
            ret: "Result[Int, ProcError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_proc_run_timeout_intrinsic",
        runtime_symbol: "aic_rt_proc_run_timeout",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "Int"],
            ret: "Result[ProcOutput, ProcError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_proc_pipe_chain_intrinsic",
        runtime_symbol: "aic_rt_proc_pipe_chain",
        signatures: &[IntrinsicSignatureShape {
            params: &["Vec[String]"],
            ret: "Result[ProcOutput, ProcError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_listen_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_listen",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "Result[Int, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_local_addr_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_local_addr",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[String, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_accept_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_accept",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int"],
            ret: "Result[Int, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_connect_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_connect",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "Int"],
            ret: "Result[Int, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_send_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_send",
        signatures: &[
            IntrinsicSignatureShape {
                params: &["Int", "String"],
                ret: "Result[Int, NetError]",
            },
            IntrinsicSignatureShape {
                params: &["Int", "Bytes"],
                ret: "Result[Int, NetError]",
            },
        ],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_send_timeout_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_send_timeout",
        signatures: &[
            IntrinsicSignatureShape {
                params: &["Int", "String", "Int"],
                ret: "Result[Int, NetError]",
            },
            IntrinsicSignatureShape {
                params: &["Int", "Bytes", "Int"],
                ret: "Result[Int, NetError]",
            },
        ],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_recv_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_recv",
        signatures: &[
            IntrinsicSignatureShape {
                params: &["Int", "Int", "Int"],
                ret: "Result[String, NetError]",
            },
            IntrinsicSignatureShape {
                params: &["Int", "Int", "Int"],
                ret: "Result[Bytes, NetError]",
            },
        ],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_recv_exact_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_recv_exact",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int", "Int"],
            ret: "Result[String, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_close_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_close",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_set_nodelay_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_set_nodelay",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Bool"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_get_nodelay_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_get_nodelay",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_set_keepalive_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_set_keepalive",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Bool"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_get_keepalive_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_get_keepalive",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_set_keepalive_idle_secs_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_set_keepalive_idle_secs",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_get_keepalive_idle_secs_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_get_keepalive_idle_secs",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Int, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_set_keepalive_interval_secs_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_set_keepalive_interval_secs",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_get_keepalive_interval_secs_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_get_keepalive_interval_secs",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Int, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_set_keepalive_count_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_set_keepalive_count",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_get_keepalive_count_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_get_keepalive_count",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Int, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_peer_addr_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_peer_addr",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[String, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_shutdown_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_shutdown",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_shutdown_read_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_shutdown_read",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_shutdown_write_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_shutdown_write",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_set_send_buffer_size_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_set_send_buffer_size",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_get_send_buffer_size_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_get_send_buffer_size",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Int, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_set_recv_buffer_size_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_set_recv_buffer_size",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_tcp_get_recv_buffer_size_intrinsic",
        runtime_symbol: "aic_rt_net_tcp_get_recv_buffer_size",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Int, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_udp_bind_intrinsic",
        runtime_symbol: "aic_rt_net_udp_bind",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "Result[Int, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_udp_local_addr_intrinsic",
        runtime_symbol: "aic_rt_net_udp_local_addr",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[String, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_udp_send_to_intrinsic",
        runtime_symbol: "aic_rt_net_udp_send_to",
        signatures: &[
            IntrinsicSignatureShape {
                params: &["Int", "String", "String"],
                ret: "Result[Int, NetError]",
            },
            IntrinsicSignatureShape {
                params: &["Int", "String", "Bytes"],
                ret: "Result[Int, NetError]",
            },
        ],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_udp_recv_from_intrinsic",
        runtime_symbol: "aic_rt_net_udp_recv_from",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int", "Int"],
            ret: "Result[UdpPacket, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_udp_close_intrinsic",
        runtime_symbol: "aic_rt_net_udp_close",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_dns_lookup_intrinsic",
        runtime_symbol: "aic_rt_net_dns_lookup",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "Result[String, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_dns_lookup_all_intrinsic",
        runtime_symbol: "aic_rt_net_dns_lookup_all",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "Result[Vec[String], NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_dns_reverse_intrinsic",
        runtime_symbol: "aic_rt_net_dns_reverse",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "Result[String, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_async_accept_submit_intrinsic",
        runtime_symbol: "aic_rt_net_async_accept_submit",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int"],
            ret: "Result[AsyncAcceptOp, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_async_send_submit_intrinsic",
        runtime_symbol: "aic_rt_net_async_send_submit",
        signatures: &[
            IntrinsicSignatureShape {
                params: &["Int", "String"],
                ret: "Result[AsyncIntOp, NetError]",
            },
            IntrinsicSignatureShape {
                params: &["Int", "Bytes"],
                ret: "Result[AsyncIntOp, NetError]",
            },
        ],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_async_recv_submit_intrinsic",
        runtime_symbol: "aic_rt_net_async_recv_submit",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int", "Int"],
            ret: "Result[AsyncStringOp, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_async_wait_int_intrinsic",
        runtime_symbol: "aic_rt_net_async_wait_int",
        signatures: &[IntrinsicSignatureShape {
            params: &["AsyncIntOp", "Int"],
            ret: "Result[Int, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_async_wait_string_intrinsic",
        runtime_symbol: "aic_rt_net_async_wait_string",
        signatures: &[
            IntrinsicSignatureShape {
                params: &["AsyncStringOp", "Int"],
                ret: "Result[String, NetError]",
            },
            IntrinsicSignatureShape {
                params: &["AsyncStringOp", "Int"],
                ret: "Result[Bytes, NetError]",
            },
        ],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_async_cancel_int_intrinsic",
        runtime_symbol: "aic_rt_net_async_cancel",
        signatures: &[IntrinsicSignatureShape {
            params: &["AsyncIntOp"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_async_cancel_string_intrinsic",
        runtime_symbol: "aic_rt_net_async_cancel",
        signatures: &[IntrinsicSignatureShape {
            params: &["AsyncStringOp"],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_async_shutdown_intrinsic",
        runtime_symbol: "aic_rt_net_async_shutdown",
        signatures: &[IntrinsicSignatureShape {
            params: &[],
            ret: "Result[Bool, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_net_async_pressure_intrinsic",
        runtime_symbol: "aic_rt_net_async_pressure",
        signatures: &[IntrinsicSignatureShape {
            params: &[],
            ret: "Result[AsyncRuntimePressure, NetError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_connect_intrinsic",
        runtime_symbol: "aic_rt_tls_connect",
        signatures: &[IntrinsicSignatureShape {
            params: &[
                "Int", "Bool", "String", "Bool", "String", "Bool", "String", "Bool", "String",
                "Bool",
            ],
            ret: "Result[Int, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_connect_timeout_intrinsic",
        runtime_symbol: "aic_rt_tls_connect_timeout",
        signatures: &[IntrinsicSignatureShape {
            params: &[
                "Int", "Bool", "String", "Bool", "String", "Bool", "String", "Bool", "String",
                "Bool", "Int",
            ],
            ret: "Result[Int, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_accept_stream_intrinsic",
        runtime_symbol: "aic_rt_tls_accept_stream",
        signatures: &[IntrinsicSignatureShape {
            params: &[
                "Int", "Bool", "String", "Bool", "String", "Bool", "String", "Bool", "Int",
            ],
            ret: "Result[Int, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_connect_addr_intrinsic",
        runtime_symbol: "aic_rt_tls_connect_addr",
        signatures: &[IntrinsicSignatureShape {
            params: &[
                "String", "Bool", "String", "Bool", "String", "Bool", "String", "Bool", "String",
                "Bool", "Int",
            ],
            ret: "Result[Int, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_accept_intrinsic",
        runtime_symbol: "aic_rt_tls_accept",
        signatures: &[IntrinsicSignatureShape {
            params: &[
                "Int", "Bool", "String", "Bool", "String", "Bool", "String", "Bool", "Int",
            ],
            ret: "Result[Int, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_send_intrinsic",
        runtime_symbol: "aic_rt_tls_send",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "String"],
            ret: "Result[Int, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_send_timeout_intrinsic",
        runtime_symbol: "aic_rt_tls_send_timeout",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "String", "Int"],
            ret: "Result[Int, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_recv_intrinsic",
        runtime_symbol: "aic_rt_tls_recv",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int", "Int"],
            ret: "Result[String, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_recv_exact_intrinsic",
        runtime_symbol: "aic_rt_tls_recv_exact",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int", "Int"],
            ret: "Result[String, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_async_send_submit_intrinsic",
        runtime_symbol: "aic_rt_tls_async_send_submit",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "String", "Int"],
            ret: "Result[AsyncIntOp, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_async_recv_submit_intrinsic",
        runtime_symbol: "aic_rt_tls_async_recv_submit",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int", "Int"],
            ret: "Result[AsyncStringOp, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_async_wait_int_intrinsic",
        runtime_symbol: "aic_rt_tls_async_wait_int",
        signatures: &[IntrinsicSignatureShape {
            params: &["AsyncIntOp", "Int"],
            ret: "Result[Int, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_async_wait_string_intrinsic",
        runtime_symbol: "aic_rt_tls_async_wait_string",
        signatures: &[
            IntrinsicSignatureShape {
                params: &["AsyncStringOp", "Int"],
                ret: "Result[String, TlsError]",
            },
            IntrinsicSignatureShape {
                params: &["AsyncStringOp", "Int"],
                ret: "Result[Bytes, TlsError]",
            },
        ],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_async_cancel_int_intrinsic",
        runtime_symbol: "aic_rt_tls_async_cancel",
        signatures: &[IntrinsicSignatureShape {
            params: &["AsyncIntOp"],
            ret: "Result[Bool, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_async_cancel_string_intrinsic",
        runtime_symbol: "aic_rt_tls_async_cancel",
        signatures: &[IntrinsicSignatureShape {
            params: &["AsyncStringOp"],
            ret: "Result[Bool, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_async_shutdown_intrinsic",
        runtime_symbol: "aic_rt_tls_async_shutdown",
        signatures: &[IntrinsicSignatureShape {
            params: &[],
            ret: "Result[Bool, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_async_pressure_intrinsic",
        runtime_symbol: "aic_rt_tls_async_pressure",
        signatures: &[IntrinsicSignatureShape {
            params: &[],
            ret: "Result[AsyncRuntimePressure, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_close_intrinsic",
        runtime_symbol: "aic_rt_tls_close",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bool, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_peer_subject_intrinsic",
        runtime_symbol: "aic_rt_tls_peer_subject",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[String, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_peer_cn_intrinsic",
        runtime_symbol: "aic_rt_tls_peer_cn",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[String, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_peer_issuer_intrinsic",
        runtime_symbol: "aic_rt_tls_peer_issuer",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[String, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_peer_fingerprint_sha256_intrinsic",
        runtime_symbol: "aic_rt_tls_peer_fingerprint_sha256",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[String, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_peer_san_entries_intrinsic",
        runtime_symbol: "aic_rt_tls_peer_san_entries",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Vec[String], TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_tls_version_intrinsic",
        runtime_symbol: "aic_rt_tls_version",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Int, TlsError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_bytes_byte_at_intrinsic",
        runtime_symbol: "aic_rt_bytes_byte_at",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "Int"],
            ret: "UInt8",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_bytes_from_byte_values_intrinsic",
        runtime_symbol: "aic_rt_bytes_from_byte_values",
        signatures: &[IntrinsicSignatureShape {
            params: &["Vec[UInt8]"],
            ret: "String",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_bytes_to_byte_values_intrinsic",
        runtime_symbol: "aic_rt_vec_slice",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "Vec[UInt8]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_bytes_find_byte_intrinsic",
        runtime_symbol: "aic_rt_bytes_find_byte",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "UInt8"],
            ret: "Option[Int]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_string_byte_substring_intrinsic",
        runtime_symbol: "aic_rt_string_byte_substring",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "Int", "Int"],
            ret: "String",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_new_intrinsic",
        runtime_symbol: "aic_rt_buffer_new",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "ByteBuffer",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_new_growable_intrinsic",
        runtime_symbol: "aic_rt_buffer_new_growable",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int"],
            ret: "Result[ByteBuffer, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_from_bytes_intrinsic",
        runtime_symbol: "aic_rt_buffer_from_bytes",
        signatures: &[IntrinsicSignatureShape {
            params: &["Bytes"],
            ret: "ByteBuffer",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_to_bytes_intrinsic",
        runtime_symbol: "aic_rt_buffer_to_bytes",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Bytes",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_position_intrinsic",
        runtime_symbol: "aic_rt_buffer_position",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Int",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_remaining_intrinsic",
        runtime_symbol: "aic_rt_buffer_remaining",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Int",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_seek_intrinsic",
        runtime_symbol: "aic_rt_buffer_seek",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_reset_intrinsic",
        runtime_symbol: "aic_rt_buffer_reset",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "()",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_close_intrinsic",
        runtime_symbol: "aic_rt_buffer_close",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[Bool, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_u8_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_u8",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[UInt8, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_i16_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_i16_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[Int16, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_u16_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_u16_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[UInt16, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_i32_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_i32_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[Int32, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_u32_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_u32_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[UInt32, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_i64_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_i64_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[Int64, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_u64_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_u64_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[UInt64, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_i16_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_i16_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[Int16, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_u16_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_u16_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[UInt16, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_i32_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_i32_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[Int32, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_u32_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_u32_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[UInt32, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_i64_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_i64_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[Int64, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_u64_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_u64_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[UInt64, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_bytes_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_bytes",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int"],
            ret: "Result[Bytes, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_cstring_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_cstring",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[String, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_read_length_prefixed_intrinsic",
        runtime_symbol: "aic_rt_buffer_read_length_prefixed",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer"],
            ret: "Result[Bytes, BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_u8_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_u8",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "UInt8"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_i16_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_i16_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int16"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_u16_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_u16_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "UInt16"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_i32_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_i32_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int32"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_u32_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_u32_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "UInt32"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_i64_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_i64_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int64"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_u64_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_u64_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "UInt64"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_i16_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_i16_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int16"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_u16_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_u16_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "UInt16"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_i32_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_i32_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int32"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_u32_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_u32_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "UInt32"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_i64_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_i64_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int64"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_u64_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_u64_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "UInt64"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_bytes_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_bytes",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Bytes"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_cstring_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_cstring",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "String"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_write_string_prefixed_intrinsic",
        runtime_symbol: "aic_rt_buffer_write_string_prefixed",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "String"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_patch_u16_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_patch_u16_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int", "UInt16"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_patch_u32_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_patch_u32_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int", "UInt32"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_patch_u64_be_intrinsic",
        runtime_symbol: "aic_rt_buffer_patch_u64_be",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int", "UInt64"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_patch_u16_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_patch_u16_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int", "UInt16"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_patch_u32_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_patch_u32_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int", "UInt32"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_buffer_patch_u64_le_intrinsic",
        runtime_symbol: "aic_rt_buffer_patch_u64_le",
        signatures: &[IntrinsicSignatureShape {
            params: &["ByteBuffer", "Int", "UInt64"],
            ret: "Result[(), BufferError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_crypto_md5_intrinsic",
        runtime_symbol: "aic_rt_crypto_md5",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "String",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_crypto_sha256_intrinsic",
        runtime_symbol: "aic_rt_crypto_sha256",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "String",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_crypto_sha256_raw_intrinsic",
        runtime_symbol: "aic_rt_crypto_sha256_raw",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "String",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_crypto_hmac_sha256_intrinsic",
        runtime_symbol: "aic_rt_crypto_hmac_sha256",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "String"],
            ret: "String",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_crypto_hmac_sha256_raw_intrinsic",
        runtime_symbol: "aic_rt_crypto_hmac_sha256_raw",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "String"],
            ret: "String",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_crypto_pbkdf2_sha256_intrinsic",
        runtime_symbol: "aic_rt_crypto_pbkdf2_sha256",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "String", "Int", "Int"],
            ret: "Result[String, CryptoError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_crypto_hex_encode_intrinsic",
        runtime_symbol: "aic_rt_crypto_hex_encode",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "String",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_crypto_hex_decode_intrinsic",
        runtime_symbol: "aic_rt_crypto_hex_decode",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "Result[String, CryptoError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_crypto_base64_encode_intrinsic",
        runtime_symbol: "aic_rt_crypto_base64_encode",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "String",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_crypto_base64_decode_intrinsic",
        runtime_symbol: "aic_rt_crypto_base64_decode",
        signatures: &[IntrinsicSignatureShape {
            params: &["String"],
            ret: "Result[String, CryptoError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_crypto_random_bytes_intrinsic",
        runtime_symbol: "aic_rt_crypto_random_bytes",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "String",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_rand_secure_bytes_intrinsic",
        runtime_symbol: "aic_rt_rand_secure_bytes",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int"],
            ret: "Result[Bytes, RandError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_rand_secure_int_intrinsic",
        runtime_symbol: "aic_rt_rand_secure_int",
        signatures: &[IntrinsicSignatureShape {
            params: &[],
            ret: "Result[Int, RandError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_rand_secure_range_intrinsic",
        runtime_symbol: "aic_rt_rand_secure_range",
        signatures: &[IntrinsicSignatureShape {
            params: &["Int", "Int"],
            ret: "Result[Int, RandError]",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: "aic_crypto_secure_eq_intrinsic",
        runtime_symbol: "aic_rt_crypto_secure_eq",
        signatures: &[IntrinsicSignatureShape {
            params: &["String", "String"],
            ret: "Bool",
        }],
    },
    IntrinsicBindingExpectation {
        intrinsic: generator_panic::CATCH_INTRINSIC,
        runtime_symbol: "aic_rt_panic_catch",
        signatures: &[IntrinsicSignatureShape {
            params: &["Fn[T]"],
            ret: "Result[T, PanicInfo]",
        }],
    },
];

/// Std intrinsics that the code generator lowers by name with dedicated
/// codegen (element sizes, layouts, handles), rather than as one call to a
/// runtime symbol listed in `INTRINSIC_BINDING_EXPECTATIONS`. Every
/// `intrinsic fn` declared in std must appear in exactly one of the two
/// tables; `liyana verify-intrinsics` enforces this, and a codegen unit test
/// checks that each name below is dispatched by the generator.
const BUILTIN_INTRINSIC_LOWERINGS: &[&str] = &[
    "aic_arbitrary_intrinsic",
    "aic_box_new_intrinsic",
    "aic_bytes_is_valid_utf8_intrinsic",
    "aic_bytes_to_string_lossy_intrinsic",
    "aic_char_chars_intrinsic",
    "aic_char_from_chars_intrinsic",
    "aic_char_int_to_char_intrinsic",
    "aic_char_is_alpha_intrinsic",
    "aic_char_is_digit_intrinsic",
    "aic_char_is_whitespace_intrinsic",
    "aic_char_to_int_intrinsic",
    "aic_conc_detach_intrinsic",
    "aic_conc_guard_end_intrinsic",
    "aic_conc_own_handle_intrinsic",
    "aic_debug_text_intrinsic",
    "aic_env_all_vars_intrinsic",
    "aic_env_arch_intrinsic",
    "aic_env_arg_at_intrinsic",
    "aic_env_arg_count_intrinsic",
    "aic_env_args_intrinsic",
    "aic_env_cwd_intrinsic",
    "aic_env_exit_intrinsic",
    "aic_env_get_intrinsic",
    "aic_env_home_dir_intrinsic",
    "aic_env_os_name_intrinsic",
    "aic_env_remove_intrinsic",
    "aic_env_set_cwd_intrinsic",
    "aic_env_set_intrinsic",
    "aic_env_take_secret_intrinsic",
    "aic_env_temp_dir_intrinsic",
    "aic_fs_append_bytes_intrinsic",
    "aic_fs_append_text_intrinsic",
    "aic_fs_copy_intrinsic",
    "aic_fs_create_symlink_intrinsic",
    "aic_fs_delete_intrinsic",
    "aic_fs_dir_append_text_intrinsic",
    "aic_fs_dir_create_intrinsic",
    "aic_fs_dir_create_private_intrinsic",
    "aic_fs_dir_delete_intrinsic",
    "aic_fs_dir_exists_intrinsic",
    "aic_fs_dir_list_intrinsic",
    "aic_fs_dir_open_intrinsic",
    "aic_fs_dir_open_read_intrinsic",
    "aic_fs_dir_open_with_intrinsic",
    "aic_fs_dir_open_write_intrinsic",
    "aic_fs_dir_read_text_intrinsic",
    "aic_fs_dir_scratch_intrinsic",
    "aic_fs_dir_share_intrinsic",
    "aic_fs_dir_subdir_intrinsic",
    "aic_fs_dir_sync_intrinsic",
    "aic_fs_dir_write_text_intrinsic",
    "aic_fs_exists_intrinsic",
    "aic_fs_file_close_intrinsic",
    "aic_fs_file_flush_intrinsic",
    "aic_fs_file_length_intrinsic",
    "aic_fs_file_lock_intrinsic",
    "aic_fs_file_read_at_intrinsic",
    "aic_fs_file_read_bytes_intrinsic",
    "aic_fs_file_read_line_intrinsic",
    "aic_fs_file_set_length_intrinsic",
    "aic_fs_file_sync_intrinsic",
    "aic_fs_file_unlock_intrinsic",
    "aic_fs_file_write_at_intrinsic",
    "aic_fs_file_write_str_intrinsic",
    "aic_fs_list_dir_intrinsic",
    "aic_fs_metadata_intrinsic",
    "aic_fs_mkdir_all_intrinsic",
    "aic_fs_mkdir_intrinsic",
    "aic_fs_mkdir_private_intrinsic",
    "aic_fs_move_intrinsic",
    "aic_fs_open_append_intrinsic",
    "aic_fs_open_read_intrinsic",
    "aic_fs_open_with_intrinsic",
    "aic_fs_open_write_intrinsic",
    "aic_fs_read_bytes_intrinsic",
    "aic_fs_read_secret_intrinsic",
    "aic_fs_read_symlink_intrinsic",
    "aic_fs_read_text_intrinsic",
    "aic_fs_rmdir_intrinsic",
    "aic_fs_set_readonly_intrinsic",
    "aic_fs_sync_dir_intrinsic",
    "aic_fs_temp_dir_intrinsic",
    "aic_fs_temp_file_intrinsic",
    "aic_fs_walk_dir_intrinsic",
    "aic_fs_write_bytes_intrinsic",
    "aic_fs_write_text_intrinsic",
    "aic_io_copy_chunk_intrinsic",
    "aic_io_eprint_int_intrinsic",
    "aic_io_eprint_str_intrinsic",
    "aic_io_file_close_intrinsic",
    "aic_io_file_flush_intrinsic",
    "aic_io_file_read_line_intrinsic",
    "aic_io_file_write_str_intrinsic",
    "aic_io_flush_stderr_intrinsic",
    "aic_io_flush_stdout_intrinsic",
    "aic_io_is_terminal_intrinsic",
    "aic_io_mock_reader_install_intrinsic",
    "aic_io_mock_writer_take_stderr_intrinsic",
    "aic_io_mock_writer_take_stdout_intrinsic",
    "aic_io_panic_intrinsic",
    "aic_io_print_bool_intrinsic",
    "aic_io_print_float_intrinsic",
    "aic_io_print_int_intrinsic",
    "aic_io_print_str_intrinsic",
    "aic_io_println_bool_intrinsic",
    "aic_io_println_int_intrinsic",
    "aic_io_println_str_intrinsic",
    "aic_io_prompt_intrinsic",
    "aic_io_read_char_intrinsic",
    "aic_io_read_chunk_intrinsic",
    "aic_io_read_int_intrinsic",
    "aic_io_read_line_intrinsic",
    "aic_io_tcp_close_intrinsic",
    "aic_io_tcp_recv_intrinsic",
    "aic_io_tcp_send_intrinsic",
    "aic_io_write_stderr_intrinsic",
    "aic_io_write_stdout_intrinsic",
    "aic_json_decode_bool_intrinsic",
    "aic_json_decode_float_intrinsic",
    "aic_json_decode_int_intrinsic",
    "aic_json_decode_string_intrinsic",
    "aic_json_encode_bool_intrinsic",
    "aic_json_encode_float_intrinsic",
    "aic_json_encode_int_intrinsic",
    "aic_json_encode_null_intrinsic",
    "aic_json_encode_string_intrinsic",
    "aic_json_kind_intrinsic",
    "aic_json_object_empty_intrinsic",
    "aic_json_object_get_intrinsic",
    "aic_json_object_keys_intrinsic",
    "aic_json_object_set_intrinsic",
    "aic_json_object_value_texts_intrinsic",
    "aic_json_parse_intrinsic",
    "aic_json_serde_decode_intrinsic",
    "aic_json_serde_encode_intrinsic",
    "aic_json_serde_schema_intrinsic",
    "aic_json_stringify_intrinsic",
    "aic_map_clear_intrinsic",
    "aic_map_close_intrinsic",
    "aic_map_contains_key_intrinsic",
    "aic_map_entries_intrinsic",
    "aic_map_get_intrinsic",
    "aic_map_insert_intrinsic",
    "aic_map_keys_intrinsic",
    "aic_map_new_intrinsic",
    "aic_map_put_back_intrinsic",
    "aic_map_remove_intrinsic",
    "aic_map_size_intrinsic",
    "aic_map_take_intrinsic",
    "aic_map_values_intrinsic",
    "aic_math_abs_float_intrinsic",
    "aic_math_abs_intrinsic",
    "aic_math_acos_intrinsic",
    "aic_math_acosh_intrinsic",
    "aic_math_asin_intrinsic",
    "aic_math_asinh_intrinsic",
    "aic_math_atan2_intrinsic",
    "aic_math_atan_intrinsic",
    "aic_math_atanh_intrinsic",
    "aic_math_cbrt_intrinsic",
    "aic_math_ceil_float_intrinsic",
    "aic_math_ceil_intrinsic",
    "aic_math_cos_intrinsic",
    "aic_math_cosh_intrinsic",
    "aic_math_exp_intrinsic",
    "aic_math_expm1_intrinsic",
    "aic_math_floor_float_intrinsic",
    "aic_math_floor_intrinsic",
    "aic_math_hypot_intrinsic",
    "aic_math_log10_intrinsic",
    "aic_math_log1p_intrinsic",
    "aic_math_log2_intrinsic",
    "aic_math_log_intrinsic",
    "aic_math_max_float_intrinsic",
    "aic_math_max_intrinsic",
    "aic_math_min_float_intrinsic",
    "aic_math_min_intrinsic",
    "aic_math_pow_intrinsic",
    "aic_math_rem_intrinsic",
    "aic_math_round_float_intrinsic",
    "aic_math_round_intrinsic",
    "aic_math_sin_intrinsic",
    "aic_math_sinh_intrinsic",
    "aic_math_sqrt_intrinsic",
    "aic_math_tan_intrinsic",
    "aic_math_tanh_intrinsic",
    "aic_math_trunc_intrinsic",
    "aic_net_async_first_accept_intrinsic",
    "aic_net_async_first_int_intrinsic",
    "aic_net_async_first_string_intrinsic",
    "aic_net_async_set_add_intrinsic",
    "aic_net_async_set_new_intrinsic",
    "aic_net_async_set_next_intrinsic",
    "aic_net_own_handle_intrinsic",
    "aic_net_recv_secret_intrinsic",
    "aic_net_unix_connect_intrinsic",
    "aic_net_unix_listen_intrinsic",
    "aic_net_unix_peer_intrinsic",
    "aic_numeric_bigint_add_intrinsic",
    "aic_numeric_bigint_div_intrinsic",
    "aic_numeric_bigint_mul_intrinsic",
    "aic_numeric_bigint_parse_intrinsic",
    "aic_numeric_bigint_sub_intrinsic",
    "aic_numeric_biguint_add_intrinsic",
    "aic_numeric_biguint_div_intrinsic",
    "aic_numeric_biguint_mul_intrinsic",
    "aic_numeric_biguint_parse_intrinsic",
    "aic_numeric_biguint_sub_intrinsic",
    "aic_numeric_decimal_add_intrinsic",
    "aic_numeric_decimal_div_intrinsic",
    "aic_numeric_decimal_mul_intrinsic",
    "aic_numeric_decimal_parse_intrinsic",
    "aic_numeric_decimal_sub_intrinsic",
    "aic_path_basename_intrinsic",
    "aic_path_dirname_intrinsic",
    "aic_path_extension_intrinsic",
    "aic_path_is_abs_intrinsic",
    "aic_path_join_intrinsic",
    "aic_proc_own_handle_intrinsic",
    "aic_rand_int_intrinsic",
    "aic_rand_range_intrinsic",
    "aic_rand_seed_intrinsic",
    "aic_regex_captures_after_intrinsic",
    "aic_regex_captures_intrinsic",
    "aic_regex_compile_intrinsic",
    "aic_regex_find_all_intrinsic",
    "aic_regex_find_intrinsic",
    "aic_regex_is_match_intrinsic",
    "aic_regex_replace_intrinsic",
    "aic_secret_byte_intrinsic",
    "aic_secret_equals_intrinsic",
    "aic_secret_expose_intrinsic",
    "aic_secret_hmac_sha256_intrinsic",
    "aic_secret_len_intrinsic",
    "aic_secret_new_intrinsic",
    "aic_secret_own_handle_intrinsic",
    "aic_secret_part_intrinsic",
    "aic_secret_pbkdf2_sha256_intrinsic",
    "aic_signal_register_intrinsic",
    "aic_signal_wait_intrinsic",
    "aic_string_bool_to_string_intrinsic",
    "aic_string_bytes_to_string_lossy_intrinsic",
    "aic_string_char_at_intrinsic",
    "aic_string_contains_intrinsic",
    "aic_string_ends_with_intrinsic",
    "aic_string_float_to_exponent_intrinsic",
    "aic_string_float_to_fixed_intrinsic",
    "aic_string_float_to_precision_intrinsic",
    "aic_string_float_to_string_intrinsic",
    "aic_string_format_intrinsic",
    "aic_string_index_of_intrinsic",
    "aic_string_int_to_string_intrinsic",
    "aic_string_is_ascii_intrinsic",
    "aic_string_is_valid_utf8_intrinsic",
    "aic_string_join_intrinsic",
    "aic_string_last_index_of_intrinsic",
    "aic_string_len_intrinsic",
    "aic_string_parse_float_intrinsic",
    "aic_string_parse_int_intrinsic",
    "aic_string_repeat_intrinsic",
    "aic_string_replace_intrinsic",
    "aic_string_split_first_intrinsic",
    "aic_string_split_intrinsic",
    "aic_string_starts_with_intrinsic",
    "aic_string_substring_intrinsic",
    "aic_string_to_lower_intrinsic",
    "aic_string_to_upper_intrinsic",
    "aic_string_trim_end_intrinsic",
    "aic_string_trim_intrinsic",
    "aic_string_trim_start_intrinsic",
    "aic_test_report_intrinsic",
    "aic_time_format_iso8601_intrinsic",
    "aic_time_format_rfc3339_intrinsic",
    "aic_time_monotonic_ms_intrinsic",
    "aic_time_now_ms_intrinsic",
    "aic_time_parse_iso8601_intrinsic",
    "aic_time_parse_rfc3339_intrinsic",
    "aic_time_sleep_ms_intrinsic",
    "aic_time_string_replace_intrinsic",
    "aic_tls_export_intrinsic",
    "aic_tls_own_handle_intrinsic",
    "aic_tls_peer_certificate_intrinsic",
    "aic_tls_peer_name_intrinsic",
    "aic_tls_recv_secret_intrinsic",
    "aic_tls_server_accept_intrinsic",
    "aic_tls_server_new_intrinsic",
    "aic_tls_session_reused_intrinsic",
    "aic_vec_append_intrinsic",
    "aic_vec_clear_intrinsic",
    "aic_vec_contains_intrinsic",
    "aic_vec_first_intrinsic",
    "aic_vec_get_intrinsic",
    "aic_vec_index_of_intrinsic",
    "aic_vec_insert_intrinsic",
    "aic_vec_last_intrinsic",
    "aic_vec_new_intrinsic",
    "aic_vec_new_with_capacity_intrinsic",
    "aic_vec_of_intrinsic",
    "aic_vec_pop_intrinsic",
    "aic_vec_push_intrinsic",
    "aic_vec_remove_at_intrinsic",
    "aic_vec_reserve_intrinsic",
    "aic_vec_reverse_intrinsic",
    "aic_vec_set_intrinsic",
    "aic_vec_shrink_to_fit_intrinsic",
    "aic_vec_slice_intrinsic",
    "aic_vec_swap_remove_intrinsic",
    "aic_vec_take_intrinsic",
    "aic_vec_try_reserve_intrinsic",
];

pub fn builtin_intrinsic_lowerings() -> &'static [&'static str] {
    BUILTIN_INTRINSIC_LOWERINGS
}

pub fn builtin_intrinsic_lowering(name: &str) -> bool {
    BUILTIN_INTRINSIC_LOWERINGS.binary_search(&name).is_ok()
}

pub fn intrinsic_binding_expectations() -> &'static [IntrinsicBindingExpectation] {
    INTRINSIC_BINDING_EXPECTATIONS
}

pub fn intrinsic_binding_expectation(name: &str) -> Option<&'static IntrinsicBindingExpectation> {
    INTRINSIC_BINDING_EXPECTATIONS
        .iter()
        .find(|binding| binding.intrinsic == name)
}

#[derive(Debug, Clone)]
struct FnSig {
    is_extern: bool,
    extern_symbol: Option<String>,
    extern_abi: Option<String>,
    is_intrinsic: bool,
    intrinsic_abi: Option<String>,
    params: Vec<LType>,
    ret: LType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LType {
    Int,
    ISize,
    USize,
    Int8,
    Int16,
    Int32,
    Int64,
    Int128,
    UInt8,
    UInt16,
    UInt32,
    UInt64,
    UInt128,
    Float32,
    Float64,
    Bool,
    Char,
    Unit,
    String,
    /// The type as text. `Codegen::fn_layout` gives its parts: a function type
    /// may name the struct whose field it is, so its parts are not laid out
    /// with the value.
    Fn(String),
    DynTrait(String),
    Struct(Rc<StructLayoutType>),
    Enum(Rc<EnumLayoutType>),
    Async(Box<LType>),
    /// `Ref[T]` or `RefMut[T]`: the address of a `T`.
    Ref {
        is_mutable: bool,
        target: Box<LType>,
    },
}

impl From<StructLayoutType> for LType {
    fn from(layout: StructLayoutType) -> Self {
        Self::Struct(Rc::new(layout))
    }
}

impl From<EnumLayoutType> for LType {
    fn from(layout: EnumLayoutType) -> Self {
        Self::Enum(Rc::new(layout))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FnLayoutType {
    repr: String,
    params: Vec<LType>,
    ret: Box<LType>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StructLayoutType {
    repr: String,
    fields: Vec<StructFieldType>,
    /// The type has a `Drop` impl: a hidden last field says whether a value
    /// still has to run `drop` (see `generator_memory`).
    drop_flag: bool,
    llvm: TypeText,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StructFieldType {
    name: String,
    ty: LType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EnumLayoutType {
    repr: String,
    variants: Vec<EnumVariantType>,
    /// As in `StructLayoutType`.
    drop_flag: bool,
    llvm: TypeText,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EnumVariantType {
    name: String,
    payload: Option<LType>,
}

#[derive(Debug, Clone)]
struct DynTraitMethodInfo {
    name: String,
    /// The trait that declares the method, its symbol there and the type arguments
    /// of the trait after the first one.
    of: String,
    symbol: ir::SymbolId,
    other_args: Vec<String>,
    params: Vec<LType>,
    /// What a call does with `self`, which stays in the box, and with `params`:
    /// it takes what any implementation takes.
    modes: Vec<ParamMode>,
    ret: LType,
}

#[derive(Debug, Clone)]
struct DynTraitInfo {
    methods: Vec<DynTraitMethodInfo>,
    method_index: BTreeMap<String, usize>,
    /// The type of each `impl` of the trait, with the type parameters of the `impl`.
    implementors: Vec<(String, Vec<ir::GenericParam>)>,
    /// The supertraits whose tables follow the methods.
    supertraits: Vec<String>,
}

impl DynTraitInfo {
    /// Whether an `impl` of the trait is for `ty`, as `render_type` writes it. The
    /// checker compared the bounds.
    fn has_impl_for(&self, ty: &str) -> bool {
        let ty = crate::typecheck::impl_type_key(ty);
        (self.implementors.iter()).any(|(target, generics)| {
            crate::typecheck::types_of_impl(target, generics, &ty).is_some()
        })
    }
}

#[derive(Debug, Clone)]
struct StructTemplate {
    shape: crate::ast::StructShape,
    generics: Vec<String>,
    fields: Vec<(String, String)>,
    /// The names of the fields in written data.
    written_names: Vec<String>,
    field_defaults: BTreeMap<String, ir::Expr>,
    /// The invariant of a struct, or the condition of a newtype or a refinement type.
    has_condition: bool,
    /// See `ir::Program::allowed_values`.
    allowed: Option<Vec<crate::condition_ranges::Range>>,
}

#[derive(Debug, Clone)]
struct EnumTemplate {
    generics: Vec<String>,
    variants: Vec<(String, Option<String>)>,
}

#[derive(Debug, Clone)]
struct VariantCtor {
    enum_name: String,
    variant_index: usize,
}

#[derive(Debug, Clone)]
struct GenericFnInstance {
    /// The generic function this instance specializes.
    symbol: ir::SymbolId,
    mangled: String,
    params: Vec<LType>,
    ret: LType,
    bindings: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
struct AliasDef {
    generics: Vec<String>,
    target: String,
    span: crate::span::Span,
}

#[derive(Debug, Clone)]
struct ConstDef {
    declared_ty: String,
    init: Option<ir::Expr>,
    span: crate::span::Span,
}

use crate::const_eval::{self, ConstValue};

#[derive(Debug, Clone)]
struct Value {
    ty: LType,
    repr: Option<String>,
}

#[derive(Debug, Clone)]
struct ValueWithErr {
    value: Value,
    err_code: String,
}

#[derive(Debug, Clone)]
struct Local {
    ty: LType,
    ptr: String,
    /// `ptr` is a slot with the address of the value (see `local_ptr`).
    indirect: bool,
}

#[derive(Debug, Clone)]
struct SourceMap {
    line_starts: Vec<usize>,
    source_len: usize,
}

impl SourceMap {
    fn from_source(source: &str) -> Self {
        let mut line_starts = vec![0usize];
        for (idx, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(idx + 1);
            }
        }
        Self {
            line_starts,
            source_len: source.len(),
        }
    }

    fn line_col(&self, offset: usize) -> (u64, u64) {
        if self.line_starts.is_empty() {
            return (0, 0);
        }
        let max_offset = offset.min(self.source_len);
        let idx = self
            .line_starts
            .partition_point(|start| *start <= max_offset);
        let line_index = idx.saturating_sub(1);
        let line_start = self.line_starts[line_index];
        let line = (line_index + 1) as u64;
        let column = (max_offset.saturating_sub(line_start) + 1) as u64;
        (line, column)
    }
}

pub struct CodegenOutput {
    pub llvm_ir: String,
    /// The functions of the program with code, by their name in `llvm_ir`. For an
    /// `async fn`, this is the code that runs the body.
    pub instances: BTreeMap<String, Instance>,
    /// The code of each closure, by its name in `llvm_ir`.
    pub closures: BTreeMap<String, ClosureCode>,
}

/// The closure that code was made for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosureCode {
    /// The function around it, by its name in `llvm_ir`. For a closure in a closure, this
    /// is the function around both.
    pub within: String,
    /// The expression. One function can have it more than once in its code.
    pub node: ir::NodeId,
}

/// The function that code was made for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    pub function: ir::SymbolId,
    /// The types of an instance of a generic function, by the name of the parameter.
    pub type_arguments: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CodegenOptions {
    /// The files and the lines of the code.
    pub debug_info: bool,
    /// With `debug_info`: the variables for a debugger, and what a trace needs to find
    /// the lines when the program runs.
    pub debug_variables: bool,
    pub functions: FunctionSet,
    pub enums: EnumStorage,
}

/// What an enum has in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnumStorage {
    /// One area for the payloads of all variants, for a target with addresses of 64 bits.
    #[default]
    Pointers64,
    /// The same for a target with addresses of 32 bits.
    Pointers32,
    /// A field for the payload of each variant. No program has this. A reader of the code
    /// can follow the parts of a payload.
    FieldPerVariant,
}

/// Which functions the generated code has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FunctionSet {
    /// Those that `main` and the exported functions reach.
    #[default]
    Reached,
    /// All functions of all modules, as if C code could call each of them. So the code
    /// generator reports its errors for functions that nothing calls, too.
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum OptimizationLevel {
    /// Nobody chose a level: `-O1` for a small program, and `-O0` for a large one and for
    /// one that a debugger or a check of memory looks at.
    #[default]
    #[serde(rename = "debug")]
    Debug,
    O0,
    O1,
    O2,
    O3,
}

impl std::str::FromStr for OptimizationLevel {
    type Err = String;

    /// Reads the value of `-O`, with or without the letter: `1` or `O1`.
    fn from_str(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "0" | "o0" => Ok(OptimizationLevel::O0),
            "1" | "o1" => Ok(OptimizationLevel::O1),
            "2" | "o2" => Ok(OptimizationLevel::O2),
            "3" | "o3" => Ok(OptimizationLevel::O3),
            _ => Err(format!(
                "invalid optimization level `{value}`; expected one of: 0, 1, 2, 3, O0, O1, O2, O3"
            )),
        }
    }
}

impl OptimizationLevel {
    fn clang_flag(self) -> &'static str {
        match self {
            OptimizationLevel::Debug => unreachable!("the build decides before it starts clang"),
            OptimizationLevel::O0 => "-O0",
            OptimizationLevel::O1 => "-O1",
            OptimizationLevel::O2 => "-O2",
            OptimizationLevel::O3 => "-O3",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            OptimizationLevel::Debug => "debug",
            OptimizationLevel::O0 => "O0",
            OptimizationLevel::O1 => "O1",
            OptimizationLevel::O2 => "O2",
            OptimizationLevel::O3 => "O3",
        }
    }

    /// The level of a program for a debugger, or of one that checks or counts what it does.
    /// An optimizer can remove a variable, or the access that a check is about.
    pub fn of_observed_program(self) -> Self {
        match self {
            OptimizationLevel::Debug => OptimizationLevel::O0,
            chosen => chosen,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    Exe,
    Obj,
    Lib,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LinkOptions {
    pub search_paths: Vec<PathBuf>,
    pub libs: Vec<String>,
    pub objects: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompileOptions {
    pub debug_info: bool,
    pub opt_level: OptimizationLevel,
    pub target_triple: Option<String>,
    pub static_link: bool,
    pub link: LinkOptions,
}

impl CompileOptions {
    fn optimization_flags(&self) -> Vec<&'static str> {
        let mut flags = vec![self.opt_level.clang_flag()];
        // At -O0 clang selects instructions for Apple arm64 with GlobalISel, and
        // with another selector for the functions that GlobalISel cannot handle.
        // The two pass a `Bool` in a struct on the stack in 1 and in 4 bytes, so
        // a call between them gives the callee wrong values.
        if self.opt_level == OptimizationLevel::O0 && target_is_macos(self.target_triple.as_deref())
        {
            flags.push("-fno-global-isel");
        }
        flags
    }

    /// Puts each function and each global into a section of its own, so that a
    /// linker can leave out one of them. Objects for macOS and WebAssembly are
    /// divided like this without a flag.
    fn section_flags(&self) -> &'static [&'static str] {
        match target_is_linux(self.target_triple.as_deref()) {
            true => &["-ffunction-sections", "-fdata-sections"],
            false => &[],
        }
    }

    /// Lets the linker leave out what nothing in the program refers to, also in
    /// the C runtime and in C libraries. `wasm-ld` does this without a flag.
    fn dead_code_flag(&self) -> Option<&'static str> {
        let target = self.target_triple.as_deref();
        if target_is_macos(target) {
            Some("-Wl,-dead_strip")
        } else if target_is_linux(target) {
            Some("-Wl,--gc-sections")
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RuntimeInstrumentationOptions {
    pub check_leaks: bool,
    pub asan: bool,
    pub tsan: bool,
    /// For the code of a [`CountedCode`].
    pub count_memory: bool,
    /// For a program that keeps the checks that are proved (see
    /// `contracts::checked_proofs`).
    pub check_proofs: bool,
    /// Without the runtime's own allocator for small blocks. This checks nothing, so the
    /// code of the program stays the same.
    pub system_allocator: bool,
}

impl RuntimeInstrumentationOptions {
    /// Whether the build checks or counts what the program does.
    fn is_observed(self) -> bool {
        self != Self {
            system_allocator: self.system_allocator,
            ..Self::default()
        }
    }

    /// What the environment asks for. The gates build programs with these checks.
    pub fn from_env() -> Self {
        Self {
            check_leaks: env_flag_enabled("LIYANA_CHECK_LEAKS"),
            asan: env_flag_enabled("LIYANA_ASAN"),
            tsan: env_flag_enabled("LIYANA_TSAN"),
            count_memory: false,
            check_proofs: env_flag_enabled("LIYANA_CHECK_PROOFS"),
            system_allocator: false,
        }
    }

    /// Why a build cannot count memory operations, if that is so.
    pub fn problem_of_counting(
        self,
        target_triple: Option<&str>,
        artifact: ArtifactKind,
    ) -> Option<&'static str> {
        if !self.count_memory {
            None
        } else if self.check_leaks || self.asan || self.tsan {
            Some("--count-memory cannot run together with another check of memory or threads")
        } else if artifact == ArtifactKind::Obj {
            Some("--count-memory needs the runtime, which an object file does not have")
        } else if target_is_wasm(target_triple) || target_is_windows(target_triple) {
            Some("--count-memory is not supported for this target")
        } else {
            None
        }
    }
    /// The attribute that makes LLVM instrument a function. Clang sets it for
    /// C code only.
    fn sanitizer_attribute(self) -> Option<&'static str> {
        if self.asan {
            Some("sanitize_address")
        } else if self.tsan {
            Some("sanitize_thread")
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainInfo {
    pub clang_version: String,
    pub llvm_major: u32,
}

pub const MIN_SUPPORTED_LLVM_MAJOR: u32 = 14;

pub fn emit_llvm(program: &ir::Program, file: &str) -> Result<CodegenOutput, Vec<Diagnostic>> {
    emit_llvm_with_options(program, file, CodegenOptions::default())
}

pub fn emit_llvm_with_options(
    program: &ir::Program,
    file: &str,
    options: CodegenOptions,
) -> Result<CodegenOutput, Vec<Diagnostic>> {
    emit_llvm_with_resolution_and_options(program, None, file, options)
}

pub fn emit_llvm_with_resolution_and_options(
    program: &ir::Program,
    resolution: Option<&crate::resolver::Resolution>,
    file: &str,
    options: CodegenOptions,
) -> Result<CodegenOutput, Vec<Diagnostic>> {
    emit_llvm_with(Cow::Borrowed(program), resolution, file, options, |_| {})
}

/// Emit LLVM from the result of contract lowering. The caller still has its
/// checked IR, and code generation can expand templates in this copy.
pub fn emit_llvm_from_lowered(
    program: ir::Program,
    resolution: Option<&crate::resolver::Resolution>,
    file: &str,
    options: CodegenOptions,
) -> Result<CodegenOutput, Vec<Diagnostic>> {
    emit_llvm_with(Cow::Owned(program), resolution, file, options, |_| {})
}

/// The debug information has the lines of the text in `sources`, for the files that have
/// one there.
pub(crate) fn emit_llvm_of_sources(
    program: ir::Program,
    resolution: Option<&crate::resolver::Resolution>,
    file: &str,
    options: CodegenOptions,
    sources: &Sources,
) -> Result<CodegenOutput, Vec<Diagnostic>> {
    emit_llvm_with(Cow::Owned(program), resolution, file, options, |gen| {
        gen.use_sources(sources)
    })
}

/// When the entry file has the text of `edited`, a panic names a place in the file at the
/// path, which `edited` comes from.
pub(crate) fn emit_llvm_of_edited_source(
    program: ir::Program,
    resolution: Option<&crate::resolver::Resolution>,
    file: &str,
    options: CodegenOptions,
    edited: Option<(&Path, &EditedSource)>,
) -> Result<CodegenOutput, Vec<Diagnostic>> {
    emit_llvm_with(Cow::Owned(program), resolution, file, options, |gen| {
        if let Some((path, edited)) = edited {
            gen.use_edited_source(path, edited);
        }
    })
}

fn emit_llvm_with(
    program: Cow<'_, ir::Program>,
    resolution: Option<&crate::resolver::Resolution>,
    file: &str,
    options: CodegenOptions,
    prepare: impl FnOnce(&mut Generator),
) -> Result<CodegenOutput, Vec<Diagnostic>> {
    let started = Instant::now();
    let _llvm = telemetry::work::phase("llvm");
    let templates = telemetry::work::phase("templates");
    let template_lowered = crate::template_lowering::lower_for_codegen(program);
    drop(templates);
    type_names::start();
    enum_layout::start(options.enums);
    let mut gen = Generator::new(&template_lowered, resolution, file, options);
    prepare(&mut gen);
    gen.generate();
    let mut attrs = BTreeMap::from([
        ("file".to_string(), json!(file)),
        ("debug_info".to_string(), json!(options.debug_info)),
    ]);
    if !gen.diagnostics.is_empty() {
        telemetry::emit_phase(
            "codegen",
            "llvm_emit",
            "error",
            started.elapsed(),
            attrs.clone(),
        );
        attrs.insert(
            "diagnostic_count".to_string(),
            json!(gen.diagnostics.len() as u64),
        );
        telemetry::emit_metric(
            "codegen",
            "llvm_emit_diagnostic_count",
            gen.diagnostics.len() as f64,
            attrs,
        );
        return Err(gen.diagnostics);
    }
    let instances = std::mem::take(&mut gen.instances);
    let closures = std::mem::take(&mut gen.closures);
    let llvm_ir = gen.finish();
    telemetry::emit_phase("codegen", "llvm_emit", "ok", started.elapsed(), attrs);
    Ok(CodegenOutput {
        llvm_ir,
        instances,
        closures,
    })
}

pub fn compile_with_clang(
    llvm_ir: &str,
    output_path: &Path,
    work_dir: &Path,
) -> anyhow::Result<PathBuf> {
    compile_with_clang_artifact_with_options(
        llvm_ir,
        output_path,
        work_dir,
        ArtifactKind::Exe,
        CompileOptions::default(),
    )
}

pub fn compile_with_clang_artifact(
    llvm_ir: &str,
    output_path: &Path,
    work_dir: &Path,
    artifact: ArtifactKind,
) -> anyhow::Result<PathBuf> {
    compile_with_clang_artifact_with_options(
        llvm_ir,
        output_path,
        work_dir,
        artifact,
        CompileOptions::default(),
    )
}

pub fn compile_with_clang_artifact_with_options(
    llvm_ir: &str,
    output_path: &Path,
    work_dir: &Path,
    artifact: ArtifactKind,
    options: CompileOptions,
) -> anyhow::Result<PathBuf> {
    compile_with_clang_artifact_with_options_and_runtime(
        llvm_ir,
        output_path,
        work_dir,
        artifact,
        options,
        RuntimeInstrumentationOptions::from_env(),
    )
}

/// The time of each step behind the code generator, as telemetry.
struct Steps(Instant);

impl Steps {
    fn after(first: &str, started: Instant) -> Self {
        let mut steps = Self(started);
        steps.done(first);
        steps
    }

    /// `step` started when the last one was done.
    fn done(&mut self, step: &str) {
        self.done_with(step, BTreeMap::new());
    }

    fn done_with(&mut self, step: &str, attrs: BTreeMap<String, serde_json::Value>) {
        telemetry::emit_phase("codegen", step, "ok", self.0.elapsed(), attrs);
        self.0 = Instant::now();
    }
}

/// What `clang` gets for a program: the text after all passes that follow the generator.
struct ClangInput {
    text: String,
    /// The text as several modules, for a large program.
    parts: Option<Vec<String>>,
    can_be_divided: bool,
    /// Never [`OptimizationLevel::Debug`].
    opt_level: OptimizationLevel,
    /// The text has what a trace needs to find the lines when the program runs.
    has_variables: bool,
}

impl ClangInput {
    fn new(
        llvm_ir: &str,
        artifact: ArtifactKind,
        options: &CompileOptions,
        runtime: RuntimeInstrumentationOptions,
        has_old_layout: bool,
    ) -> Self {
        let target_triple = options.target_triple.as_deref();
        let wasm_target = target_is_wasm(target_triple);
        let can_unwind = can_unwind(target_triple);
        let has_variables = options.debug_info && llvm_ir.contains(panic_place::TRACE_FILES);
        let mut llvm_to_compile = llvm_ir.to_string();
        if has_old_layout {
            llvm_to_compile = debug_types::with_old_layout(&llvm_to_compile);
        }
        if options.debug_info && options.opt_level != OptimizationLevel::O0 {
            llvm_to_compile = debug_info::without_partial_values(&llvm_to_compile);
        }
        if wasm_target || runtime.check_leaks || runtime.asan || runtime.count_memory {
            llvm_to_compile = generator_memory::count_in_runtime(&llvm_to_compile);
        }
        if let Some(attribute) = runtime.sanitizer_attribute() {
            llvm_to_compile = add_function_attribute(&llvm_to_compile, attribute);
        }
        if wasm_target {
            llvm_to_compile = rewrite_wasm_entry_wrapper(&llvm_to_compile);
        }
        if artifact != ArtifactKind::Exe {
            llvm_to_compile = add_library_memory_fallback(&llvm_to_compile);
            // Second, because the first one writes a message with it.
            llvm_to_compile = add_library_panic_fallback(
                &llvm_to_compile,
                target_is_windows(options.target_triple.as_deref()),
            );
        } else if can_unwind {
            llvm_to_compile = unwind::run_main_in_runtime(&llvm_to_compile);
        }
        if target_is_macos(options.target_triple.as_deref()) {
            llvm_to_compile = add_function_attribute(&llvm_to_compile, KEEP_FRAME_POINTER);
        }
        // Last, because the other passes look for `call`.
        llvm_to_compile = if can_unwind {
            unwind::add_cleanup(&llvm_to_compile)
        } else {
            unwind::without_cleanup(&llvm_to_compile)
        };

        llvm_to_compile = reach::only_reached(&llvm_to_compile);
        let mut opt_level = options.opt_level;
        if opt_level == OptimizationLevel::Debug {
            // The limit for parts too. `clang` needs several times as long for a large program
            // with `-O1`, and parts would lose most of what it finds.
            opt_level = match parts::is_large(&llvm_to_compile) {
                true => OptimizationLevel::O0,
                false => OptimizationLevel::O1,
            };
            if opt_level == OptimizationLevel::O1 {
                llvm_to_compile = reach::keep_calls(&llvm_to_compile);
            }
        }
        if has_variables && target_is_linux(target_triple) {
            llvm_to_compile.push_str(&debug_printers::section_for_gdb());
        }

        if !options.debug_info {
            // Otherwise it is the path of `main.ll`, which is another one in each build.
            llvm_to_compile.insert_str(0, "source_filename = \"main.ll\"\n");
        }

        // `can_unwind` is false for the systems that have no hidden symbols. A part loses what
        // an optimizer finds between functions.
        let can_be_divided =
            artifact == ArtifactKind::Exe && can_unwind && opt_level == OptimizationLevel::O0;
        let mut parts = match can_be_divided {
            true => parts::divide(&llvm_to_compile),
            false => None,
        };
        // LLVM needs it before everything else.
        let layout = debug_types::data_layout(target_triple, has_old_layout);
        for text in parts.iter_mut().flatten().chain([&mut llvm_to_compile]) {
            text.insert_str(0, &layout);
        }
        Self {
            text: llvm_to_compile,
            parts,
            can_be_divided,
            opt_level,
            has_variables,
        }
    }

    /// The files for `clang` with their names.
    fn modules(&self) -> Vec<(String, &str)> {
        match &self.parts {
            Some(parts) => {
                let texts = parts.iter().map(String::as_str);
                let name = |(number, text): (usize, _)| (name_of_part(number), text);
                texts.enumerate().map(name).collect()
            }
            None => vec![("main.ll".to_string(), &self.text)],
        }
    }
}

fn can_unwind(target_triple: Option<&str>) -> bool {
    !target_is_wasm(target_triple) && !target_is_windows(target_triple)
}

/// Refuses options that cannot work together.
fn check_options(
    artifact: ArtifactKind,
    options: &CompileOptions,
    runtime: RuntimeInstrumentationOptions,
) -> anyhow::Result<()> {
    let wasm_target = target_is_wasm(options.target_triple.as_deref());
    if options.static_link && artifact != ArtifactKind::Exe {
        anyhow::bail!("--static-link is only supported for executable artifacts");
    }
    if wasm_target && artifact != ArtifactKind::Exe {
        anyhow::bail!("wasm32 target currently supports executable artifacts only");
    }
    if wasm_target && options.static_link {
        anyhow::bail!("--static-link is not supported for wasm32 target");
    }
    if wasm_target && runtime.asan {
        anyhow::bail!("AddressSanitizer is not supported for wasm32 target");
    }
    if wasm_target && runtime.tsan {
        anyhow::bail!("ThreadSanitizer is not supported for wasm32 target");
    }
    if runtime.asan && runtime.tsan {
        anyhow::bail!("AddressSanitizer and ThreadSanitizer cannot run together");
    }
    let target_triple = options.target_triple.as_deref();
    if let Some(problem) = runtime.problem_of_counting(target_triple, artifact) {
        anyhow::bail!(problem);
    }
    if options.static_link && !target_supports_static_link(target_triple) {
        anyhow::bail!(
            "--static-link currently supports linux targets only (requested: {})",
            target_triple.unwrap_or("host target")
        );
    }
    Ok(())
}

/// The version of the text of [`llvm_text`], without the changes of the generated code.
pub const LLVM_TEXT_VERSION: u32 = 1;

/// The LLVM text that `clang` gets for a build with these options, for `liyana build --emit-llvm`.
/// This starts no `clang`, so debug information has the form for a new one.
pub fn llvm_text(
    llvm_ir: &str,
    artifact: ArtifactKind,
    mut options: CompileOptions,
    runtime: RuntimeInstrumentationOptions,
) -> anyhow::Result<String> {
    if options.debug_info || runtime.is_observed() {
        options.opt_level = options.opt_level.of_observed_program();
    }
    check_options(artifact, &options, runtime)?;
    let input = ClangInput::new(llvm_ir, artifact, &options, runtime, false);
    let level = input.opt_level.clang_flag();
    let mut text = format!("; llvm text, version {LLVM_TEXT_VERSION}, for clang {level}\n");
    for (name, module) in input.modules() {
        text.push_str(&format!("; file {name}\n{module}"));
        if !module.ends_with('\n') {
            text.push('\n');
        }
    }
    Ok(text)
}

pub fn compile_with_clang_artifact_with_options_and_runtime(
    llvm_ir: &str,
    output_path: &Path,
    work_dir: &Path,
    artifact: ArtifactKind,
    mut options: CompileOptions,
    runtime: RuntimeInstrumentationOptions,
) -> anyhow::Result<PathBuf> {
    if options.debug_info || runtime.is_observed() {
        options.opt_level = options.opt_level.of_observed_program();
    }
    check_options(artifact, &options, runtime)?;
    let target_triple = options.target_triple.as_deref();
    let wasm_target = target_is_wasm(target_triple);
    check_output_is_no_folder(output_path, artifact, wasm_target)?;
    let _backend = telemetry::work::phase("backend");
    let prepare = telemetry::work::phase("prepare");
    let started = Instant::now();
    let (clang_bin, toolchain) = resolve_clang_binary()?;
    ensure_supported_toolchain(&toolchain)?;

    fs::create_dir_all(work_dir)?;
    ensure_parent_dir(output_path)?;

    let runtime_path = work_dir.join("runtime.c");
    let can_unwind = can_unwind(target_triple);
    let mut runtime_flags = runtime_compile_flags(runtime, can_unwind);
    let has_old_layout = debug_types::has_old_layout(target_triple, &toolchain);
    let input = ClangInput::new(llvm_ir, artifact, &options, runtime, has_old_layout);
    if input.has_variables {
        runtime_flags.push("-DAIC_RT_TRACE_LINES=1");
    }
    options.opt_level = input.opt_level;
    let llvm_to_compile = &input.text;

    let has_runtime = !wasm_target && artifact != ArtifactKind::Obj;
    let tls_user = match has_runtime {
        true => reach::first_user_of(llvm_to_compile, &TLS_STREAM_MAKERS),
        false => None,
    };
    let tls_flags = match tls_user {
        Some(user) => openssl_flags(user)?,
        None => RuntimeTlsCompileFlags::without_openssl(),
    };
    let modules = input.modules();
    if has_runtime {
        // The preprocessor needs the real source path and all headers for this build.
        fs::write(&runtime_path, runtime_c_source())?;
    }

    let mut general_flags = target_flag(target_triple);
    if options.debug_info {
        general_flags.push("-g".to_string());
    }
    general_flags.extend(deterministic_source_path_flags(work_dir));
    if wasm_target {
        // Calls in tail position are `musttail` calls.
        general_flags.push("-mtail-call".to_string());
    } else {
        general_flags.extend(runtime_flags.iter().map(ToString::to_string));
    }
    let level_flags = options.optimization_flags().into_iter();
    let level_flags = level_flags.chain(options.section_flags().iter().copied());
    general_flags.extend(level_flags.map(str::to_string));

    let mut sources: Vec<Source> = modules
        .iter()
        .map(|(file, text)| {
            Source::new(
                file,
                general_flags.clone(),
                "building the object of the program",
                Some(text),
            )
        })
        .collect();
    if has_runtime {
        // The builds with a check look at each call of the runtime. C code of the program
        // that calls the runtime needs all of it.
        let checks = RuntimeInstrumentationOptions {
            system_allocator: false,
            ..runtime
        } != RuntimeInstrumentationOptions::default();
        let is_joined = artifact == ArtifactKind::Exe
            && can_unwind
            && matches!(
                options.opt_level,
                OptimizationLevel::O2 | OptimizationLevel::O3
            )
            && !checks
            && toolchain.llvm_major >= FIRST_CLANG_THAT_JOINS
            && !CCode::of(&options.link).calls_runtime();
        let mut flags = general_flags.clone();
        flags.extend(tls_flags.cflags.iter().cloned());
        flags.push(tls_flags.define_flag.clone());
        if is_joined {
            // This executable has all its calls here. Keep the wait index and the
            // socket tables out of programs that only need ordinary Vec operations.
            if !llvm_to_compile.contains("@aic_rt_net_async_first") {
                flags.push("-DAIC_RT_NO_WAIT_MANY=1".to_string());
            }
            flags.push(AS_BITCODE.to_string());
            flags.extend(NO_TUNING.map(str::to_string));
        }
        let runtime = Source::new(
            "runtime.c",
            flags,
            "building the object of the C runtime",
            None,
        );
        match is_joined {
            true => sources[0].joined = Some(Box::new(runtime)),
            false => sources.push(runtime),
        }
    }
    drop(prepare);
    let mut steps = Steps::after("prepare", started);
    let object_phase = telemetry::work::phase("objects");
    let cache = BuildCache::of_user();
    let mut objects = Objects::new(&clang_bin, work_dir, cache.as_ref());
    let files = objects.all(&sources)?;
    // A program that could not be divided works, but its builds are slow.
    let wanted = match input.can_be_divided {
        true => parts::number_for(llvm_to_compile),
        false => objects.number_of_parts(&sources[0]),
    };
    // The other sources have one object each.
    let parts_of_program = files.len() + modules.len() - sources.len();
    let attrs = [("parts", parts_of_program), ("parts_wanted", wanted)];
    let attrs = attrs.map(|(name, number)| (name.to_string(), json!(number)));
    drop(object_phase);
    steps.done_with("objects", BTreeMap::from(attrs));

    match artifact {
        ArtifactKind::Exe => {
            let mut flags = general_flags;
            if wasm_target {
                flags.extend(
                    [
                        "-nostdlib",
                        "-Wl,--no-entry",
                        "-Wl,--allow-undefined",
                        "-Wl,--export=main",
                        "-Wl,--export=aic_main",
                        // The host calls the functions that a runtime call gets.
                        "-Wl,--export-table",
                    ]
                    .map(str::to_string),
                );
            }
            let link = || {
                let _link = telemetry::work::phase("link");
                let mut command = Command::new(&clang_bin);
                command.args(&flags).args(&files);
                if options.static_link {
                    command.arg("-static");
                }
                append_link_options(&mut command, &options.link);
                if target_is_windows(target_triple) {
                    // bcrypt: BCryptGenRandom backs the OS random source.
                    command.arg("-lws2_32").arg("-lbcrypt");
                }
                if target_is_macos(target_triple) {
                    command.arg("-Wl,-stack_size,0x4000000").args(
                        c_callers::flags_for_shared_libraries(llvm_to_compile, &options.link),
                    );
                }
                if target_is_linux(target_triple) {
                    command.arg("-Wl,-z,stack-size=67108864");
                    if runtime.tsan {
                        // See `AIC_RT_LISTED_CALLS` in the runtime.
                        command.arg("-Wl,--wrap=__tsan_func_entry,--wrap=__tsan_func_exit");
                    }
                }
                command.args(&tls_flags.link_flags);
                if !wasm_target && cfg!(not(target_os = "windows")) {
                    command.arg("-pthread").arg("-lm");
                }
                command.args(options.dead_code_flag());
                command.arg("-o").arg(output_path);
                run_checked_command(command, &clang_bin, "building executable artifact")
            };
            if let Err(error) = link() {
                if objects.from_cache() == 0 {
                    return Err(error);
                }
                eprintln!("liyana: the link failed, so the build cache is not used and all objects are made again");
                if !objects.make_again(&sources, &files)? {
                    return Err(error);
                }
                link()?;
            }
            steps.done("link");
            if !wasm_target && target_is_macos(target_triple) {
                if options.debug_info {
                    collect_debug_info(&clang_bin, output_path)?;
                    steps.done("debug_symbols");
                }
                normalize_macos_uuid_and_codesign(output_path, options.debug_info)?;
                steps.done("sign");
            }
        }
        ArtifactKind::Obj => {
            fs::copy(&files[0], output_path)
                .with_context(|| format!("failed to write {}", output_path.display()))?;
        }
        ArtifactKind::Lib => {
            // `ar` would add to an old library, and stop at a file that is none.
            if output_path.exists() {
                fs::remove_file(output_path)?;
            }
            let ar_bin = std::env::var("AR").unwrap_or_else(|_| "ar".to_string());
            let mut ar = Command::new(&ar_bin);
            // Otherwise `ar` on macOS writes the time of the build into the library.
            ar.env("ZERO_AR_DATE", "1");
            ar.arg("rcs").arg(output_path).args(&files);
            run_checked_command(ar, &ar_bin, "archiving static library artifact")?;
        }
    }
    let from_cache = objects.from_cache();
    if let Some(cache) = &cache {
        cache.finish();
    }

    telemetry::emit_phase("codegen", "clang_compile", "ok", started.elapsed(), {
        let mut attrs = BTreeMap::from([
            (
                "artifact".to_string(),
                json!(match artifact {
                    ArtifactKind::Exe => "exe",
                    ArtifactKind::Obj => "obj",
                    ArtifactKind::Lib => "lib",
                }),
            ),
            (
                "output".to_string(),
                json!(output_path.to_string_lossy().to_string()),
            ),
            ("static_link".to_string(), json!(options.static_link)),
            ("opt_level".to_string(), json!(options.opt_level.as_str())),
            ("check_leaks".to_string(), json!(runtime.check_leaks)),
            ("asan".to_string(), json!(runtime.asan)),
            ("tsan".to_string(), json!(runtime.tsan)),
            ("count_memory".to_string(), json!(runtime.count_memory)),
            (
                "system_allocator".to_string(),
                json!(runtime.system_allocator),
            ),
            ("objects".to_string(), json!(objects.used())),
            ("objects_from_cache".to_string(), json!(from_cache)),
        ]);
        if let Some(triple) = &options.target_triple {
            attrs.insert("target_triple".to_string(), json!(triple));
        }
        attrs
    });

    Ok(output_path.to_path_buf())
}

pub(crate) fn env_flag_enabled(name: &str) -> bool {
    let Ok(value) = crate::settings::var(name) else {
        return false;
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    !matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

fn runtime_compile_flags(
    runtime: RuntimeInstrumentationOptions,
    can_unwind: bool,
) -> Vec<&'static str> {
    let mut flags = Vec::new();
    if can_unwind {
        // A panic runs the `cleanup` attributes on its way.
        flags.push("-fexceptions");
    }
    if runtime.check_leaks {
        flags.push("-DAIC_RT_CHECK_LEAKS=1");
    }
    if runtime.count_memory {
        flags.push("-DAIC_RT_COUNT_MEMORY=1");
    }
    if runtime.check_proofs {
        flags.push("-DAIC_RT_CHECK_PROOFS=1");
    }
    if !runtime.system_allocator {
        flags.push("-DAIC_RT_SMALL_BLOCKS=1");
    }
    if runtime.asan {
        flags.push("-fsanitize=address");
        flags.push("-fno-omit-frame-pointer");
    }
    if runtime.tsan {
        flags.push("-fsanitize=thread");
        flags.push("-fno-omit-frame-pointer");
    }
    flags
}

/// `backtrace` follows the frame pointers on macOS, so the trace of a panic loses the
/// caller of each function without one. Linux has the unwind tables for it.
const KEEP_FRAME_POINTER: &str = r#""frame-pointer"="non-leaf""#;

/// Adds `attribute` to every function that `llvm_ir` defines.
fn add_function_attribute(llvm_ir: &str, attribute: &str) -> String {
    let mut result = String::with_capacity(llvm_ir.len() + llvm_ir.len() / 64);
    for line in llvm_ir.split_inclusive('\n') {
        // Debug metadata can follow the parameters.
        match line.rfind(')') {
            Some(end) if line.starts_with("define ") => {
                result.push_str(&line[..=end]);
                result.push(' ');
                result.push_str(attribute);
                result.push_str(&line[end + 1..]);
            }
            _ => result.push_str(line),
        }
    }
    result
}

fn deterministic_source_path_flags(work_dir: &Path) -> Vec<String> {
    let prefix = work_dir.to_string_lossy();
    vec![
        format!("-ffile-prefix-map={prefix}=aic-build"),
        format!("-fmacro-prefix-map={prefix}=aic-build"),
        format!("-fdebug-prefix-map={prefix}=aic-build"),
        // Otherwise it is the current folder.
        "-ffile-compilation-dir=aic-build".to_string(),
    ]
}

#[derive(Debug, Clone)]
struct RuntimeTlsCompileFlags {
    define_flag: String,
    cflags: Vec<String>,
    link_flags: Vec<String>,
}

impl RuntimeTlsCompileFlags {
    fn without_openssl() -> Self {
        Self {
            define_flag: "-DAIC_RT_TLS_OPENSSL=0".to_string(),
            cflags: Vec::new(),
            link_flags: Vec::new(),
        }
    }
}

/// The functions of the runtime that make a TLS stream. A program that reaches
/// none of them has no stream, so its runtime needs no OpenSSL: the other
/// functions only find out that there is no stream.
const TLS_STREAM_MAKERS: [&str; 7] = [
    "aic_rt_tls_accept",
    "aic_rt_tls_accept_stream",
    "aic_rt_tls_connect",
    "aic_rt_tls_connect_addr",
    "aic_rt_tls_connect_timeout",
    "aic_rt_tls_server_accept",
    "aic_rt_tls_server_new",
];

/// The flags for a runtime with OpenSSL. `user` is the function of the module
/// that needs it.
fn openssl_flags(user: &str) -> anyhow::Result<RuntimeTlsCompileFlags> {
    let flags = pkg_config_flags("--cflags", "openssl")
        .and_then(|cflags| Ok((cflags, pkg_config_flags("--libs", "openssl")?)));
    match flags {
        Ok((cflags, link_flags)) => Ok(RuntimeTlsCompileFlags {
            define_flag: "-DAIC_RT_TLS_OPENSSL=1".to_string(),
            cflags,
            link_flags,
        }),
        Err(reason) => {
            let user = user.strip_prefix("aic_").unwrap_or(user);
            let message = format!("the program uses `{user}`, which needs OpenSSL: {reason}");
            let install = "install OpenSSL and `pkg-config`: `brew install openssl pkgconf` on \
                           macOS, `apt-get install libssl-dev pkg-config` on Debian and Ubuntu";
            let search = "when OpenSSL is installed, add the folder of its `openssl.pc` to \
                          `PKG_CONFIG_PATH`; `pkg-config --modversion openssl` has to print a version";
            let mut diagnostic =
                Diagnostic::error("E5040", message, "", crate::span::Span::new(0, 0))
                    .with_help(install)
                    .with_help(search);
            // It is about the whole program and this computer.
            diagnostic.spans.clear();
            Err(DiagnosticError::from(diagnostic).into())
        }
    }
}

fn pkg_config_flags(kind: &str, package: &str) -> Result<Vec<String>, String> {
    let output = Command::new("pkg-config").arg(kind).arg(package).output();
    match output {
        Ok(output) if output.status.success() => Ok(String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .map(str::to_string)
            .collect()),
        Ok(_) => Err(format!("`pkg-config` finds no package `{package}`")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err("`pkg-config` is not in `PATH`".to_string())
        }
        Err(error) => Err(format!("`pkg-config` does not start: {error}")),
    }
}

/// Gives an `obj` or `lib` artifact its own weak `aic_rt_panic` when the
/// module calls it, so that a C program can link the artifact without the
/// Liyana runtime. Integer overflow checks, division guards and bounds
/// checks panic through `aic_rt_panic`; the fallback prints the same
/// `Liyana panic at <file>:<line>:<column>: <message>` line to standard error and
/// exits with status 1. The definition is weak: when the runtime is linked
/// too (the runtime object in a `lib` archive, or a runtime library next to
/// an `obj`), its strong `aic_rt_panic` takes precedence, which adds the
/// `LIYANA_BACKTRACE` stack trace. The fallback uses only `write` (`_write` on
/// Windows) and `exit`.
fn add_library_panic_fallback(llvm_ir: &str, windows: bool) -> String {
    if !llvm_ir.contains("call void @aic_rt_panic(")
        && !llvm_ir.contains("call void @aic_rt_panic_fallback.")
    {
        return llvm_ir.to_string();
    }
    let mut out = String::with_capacity(llvm_ir.len() + 4096);
    for line in llvm_ir.lines() {
        if line.trim_start().starts_with("declare void @aic_rt_panic(") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    // An `extern "C"` declaration of `write`/`exit` in the module is reused.
    let declares = |symbol: &str| {
        llvm_ir.lines().any(|line| {
            let line = line.trim_start();
            (line.starts_with("declare ") || line.starts_with("define "))
                && line.contains(&format!(" @{symbol}("))
        })
    };
    let (write_decl, write_call) = if windows {
        (
            "declare i32 @_write(i32, i8*, i32)",
            "  %n32 = trunc i64 %n to i32\n  %written = call i32 @_write(i32 2, i8* %p, i32 %n32)",
        )
    } else {
        (
            "declare i64 @write(i32, i8*, i64)",
            "  %written = call i64 @write(i32 2, i8* %p, i64 %n)",
        )
    };
    let write_decl = if declares(if windows { "_write" } else { "write" }) {
        ""
    } else {
        write_decl
    };
    let exit_decl = if declares("exit") {
        ""
    } else {
        "declare void @exit(i32)"
    };
    out.push_str(&format!(
        r#"
; Weak fallback for `obj`/`lib` artifacts linked without the Liyana runtime.
@aic_rt_panic_fallback.prefix = private unnamed_addr constant [12 x i8] c"Liyana panic"
@aic_rt_panic_fallback.at = private unnamed_addr constant [4 x i8] c" at "
@aic_rt_panic_fallback.colon = private unnamed_addr constant [1 x i8] c":"
@aic_rt_panic_fallback.sep = private unnamed_addr constant [2 x i8] c": "
@aic_rt_panic_fallback.newline = private unnamed_addr constant [1 x i8] c"\0A"

{write_decl}
{exit_decl}

define internal void @aic_rt_panic_fallback.write(i8* %p, i64 %n) {{
entry:
{write_call}
  ret void
}}

define internal void @aic_rt_panic_fallback.write_file(i8* %file) {{
entry:
  %known = icmp ne i8* %file, null
  br i1 %known, label %next, label %done
next:
  %len = phi i64 [ 0, %entry ], [ %longer, %next ]
  %slot = getelementptr inbounds i8, i8* %file, i64 %len
  %char = load i8, i8* %slot
  %longer = add i64 %len, 1
  %more = icmp ne i8 %char, 0
  br i1 %more, label %next, label %write
write:
  call void @aic_rt_panic_fallback.write(i8* %file, i64 %len)
  call void @aic_rt_panic_fallback.write(i8* getelementptr inbounds ([1 x i8], [1 x i8]* @aic_rt_panic_fallback.colon, i64 0, i64 0), i64 1)
  br label %done
done:
  ret void
}}

define internal void @aic_rt_panic_fallback.write_u64(i64 %v) {{
entry:
  %buf = alloca [20 x i8]
  br label %digit
digit:
  %value = phi i64 [ %v, %entry ], [ %rest, %digit ]
  %pos = phi i64 [ 20, %entry ], [ %next, %digit ]
  %rest = udiv i64 %value, 10
  %low = urem i64 %value, 10
  %low8 = trunc i64 %low to i8
  %char = add i8 %low8, 48
  %next = sub i64 %pos, 1
  %slot = getelementptr inbounds [20 x i8], [20 x i8]* %buf, i64 0, i64 %next
  store i8 %char, i8* %slot
  %more = icmp ne i64 %rest, 0
  br i1 %more, label %digit, label %done
done:
  %start = getelementptr inbounds [20 x i8], [20 x i8]* %buf, i64 0, i64 %next
  %count = sub i64 20, %next
  call void @aic_rt_panic_fallback.write(i8* %start, i64 %count)
  ret void
}}

define weak void @aic_rt_panic(i8* %ptr, i64 %len, i64 %cap, i64 %line, i64 %column, i8* %file) {{
entry:
  call void @aic_rt_panic_fallback.write(i8* getelementptr inbounds ([12 x i8], [12 x i8]* @aic_rt_panic_fallback.prefix, i64 0, i64 0), i64 12)
  %line_known = icmp sgt i64 %line, 0
  %column_known = icmp sgt i64 %column, 0
  %located = and i1 %line_known, %column_known
  br i1 %located, label %location, label %message
location:
  call void @aic_rt_panic_fallback.write(i8* getelementptr inbounds ([4 x i8], [4 x i8]* @aic_rt_panic_fallback.at, i64 0, i64 0), i64 4)
  call void @aic_rt_panic_fallback.write_file(i8* %file)
  call void @aic_rt_panic_fallback.write_u64(i64 %line)
  call void @aic_rt_panic_fallback.write(i8* getelementptr inbounds ([1 x i8], [1 x i8]* @aic_rt_panic_fallback.colon, i64 0, i64 0), i64 1)
  call void @aic_rt_panic_fallback.write_u64(i64 %column)
  br label %message
message:
  %has_text = icmp ne i8* %ptr, null
  br i1 %has_text, label %text, label %finish
text:
  call void @aic_rt_panic_fallback.write(i8* getelementptr inbounds ([2 x i8], [2 x i8]* @aic_rt_panic_fallback.sep, i64 0, i64 0), i64 2)
  %negative = icmp slt i64 %len, 0
  %text_len = select i1 %negative, i64 0, i64 %len
  call void @aic_rt_panic_fallback.write(i8* %ptr, i64 %text_len)
  br label %finish
finish:
  call void @aic_rt_panic_fallback.write(i8* getelementptr inbounds ([1 x i8], [1 x i8]* @aic_rt_panic_fallback.newline, i64 0, i64 0), i64 1)
  call void @exit(i32 1)
  unreachable
}}
"#
    ));
    out
}

/// The runtime functions a module calls for shared values even when it makes
/// no other use of the runtime, with a weak definition of each. The block
/// layout is the one of `AicRtBlock` in `runtime/part01.c`: a 16-byte header
/// before the data, with the reference count first (negative for static data)
/// and the routines of a type-erased block second. No block has a count for
/// several threads here, because only the runtime starts threads.
const LIBRARY_MEMORY_FALLBACKS: [(&str, &str); 18] = [
    (
        "void @aic_rt_retain(",
        r#"define weak void @aic_rt_retain(i8* %ptr) {
entry:
  %none = icmp eq i8* %ptr, null
  br i1 %none, label %done, label %block
block:
  %header = getelementptr inbounds i8, i8* %ptr, i64 -16
  %slot = bitcast i8* %header to i64*
  %count = load i64, i64* %slot
  %static = icmp slt i64 %count, 0
  br i1 %static, label %done, label %counted
counted:
  %next = add i64 %count, 1
  store i64 %next, i64* %slot
  br label %done
done:
  ret void
}
"#,
    ),
    (
        "void @aic_rt_release(",
        r#"define weak void @aic_rt_release(i8* %ptr, void (i8*)* %contents) {
entry:
  %none = icmp eq i8* %ptr, null
  br i1 %none, label %done, label %block
block:
  %header = getelementptr inbounds i8, i8* %ptr, i64 -16
  %slot = bitcast i8* %header to i64*
  %count = load i64, i64* %slot
  %static = icmp slt i64 %count, 0
  br i1 %static, label %done, label %counted
counted:
  %next = sub i64 %count, 1
  store i64 %next, i64* %slot
  %last = icmp eq i64 %next, 0
  br i1 %last, label %end_of_life, label %done
end_of_life:
  %plain = icmp eq void (i8*)* %contents, null
  br i1 %plain, label %free_block, label %release_contents
release_contents:
  call void %contents(i8* %ptr)
  br label %free_block
free_block:
  call void @free(i8* %header)
  br label %done
done:
  ret void
}
"#,
    ),
    (
        "i8* @aic_rt_heap_alloc(",
        // Says the same as `aic_rt_out_of_memory` in `runtime/part01.c`.
        r#"@aic_rt_library_no_memory = private unnamed_addr constant [47 x i8] c"Liyana runtime: out of memory: cannot allocate "
@aic_rt_library_bytes = private unnamed_addr constant [7 x i8] c" bytes\0A"
define weak i8* @aic_rt_heap_alloc(i64 %size) {
entry:
  %total = add i64 %size, 16
  %header = call i8* @malloc(i64 %total)
  %none = icmp eq i8* %header, null
  br i1 %none, label %failed, label %block
block:
  %slot = bitcast i8* %header to i64*
  store i64 1, i64* %slot
  %meta = getelementptr inbounds i64, i64* %slot, i64 1
  store i64 0, i64* %meta
  %ptr = getelementptr inbounds i8, i8* %header, i64 16
  ret i8* %ptr
failed:
  call void @aic_rt_panic_fallback.write(i8* getelementptr inbounds ([47 x i8], [47 x i8]* @aic_rt_library_no_memory, i64 0, i64 0), i64 47)
  call void @aic_rt_panic_fallback.write_u64(i64 %size)
  call void @aic_rt_panic_fallback.write(i8* getelementptr inbounds ([7 x i8], [7 x i8]* @aic_rt_library_bytes, i64 0, i64 0), i64 7)
  call void @_Exit(i32 71)
  unreachable
}
"#,
    ),
    (
        "i8* @aic_rt_string_clone(",
        r#"define weak i8* @aic_rt_string_clone(i8* %data, i64 %len) {
entry:
  %none = icmp eq i8* %data, null
  %negative = icmp slt i64 %len, 0
  %invalid = or i1 %none, %negative
  br i1 %invalid, label %failed, label %allocate
allocate:
  %size = add i64 %len, 1
  %copy = call i8* @aic_rt_heap_alloc(i64 %size)
  br label %next_byte
next_byte:
  %at = phi i64 [ 0, %allocate ], [ %after, %copy_byte ]
  %to = getelementptr inbounds i8, i8* %copy, i64 %at
  %more = icmp slt i64 %at, %len
  br i1 %more, label %copy_byte, label %terminate
copy_byte:
  %from = getelementptr inbounds i8, i8* %data, i64 %at
  %byte = load i8, i8* %from
  store i8 %byte, i8* %to
  %after = add i64 %at, 1
  br label %next_byte
terminate:
  store i8 0, i8* %to
  ret i8* %copy
failed:
  ret i8* null
}
"#,
    ),
    (
        // Runs as a loop, like the release in `runtime/part01.c`: a block that
        // ends while another one is released waits, and the count of a waiting
        // block is the address of the next one.
        "void @aic_rt_box_release(",
        r#"define weak void @aic_rt_box_release(i8* %ptr) {
entry:
  %none = icmp eq i8* %ptr, null
  br i1 %none, label %done, label %block
block:
  %header = getelementptr inbounds i8, i8* %ptr, i64 -16
  %slot = bitcast i8* %header to i64*
  %count = load i64, i64* %slot
  %static = icmp slt i64 %count, 0
  br i1 %static, label %done, label %counted
counted:
  %rest = sub i64 %count, 1
  store i64 %rest, i64* %slot
  %last = icmp eq i64 %rest, 0
  br i1 %last, label %end_of_life, label %done
end_of_life:
  %running = load i64, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_releases, i64 0, i64 0)
  %is_running = icmp ne i64 %running, 0
  br i1 %is_running, label %wait, label %run
wait:
  %waiting = load i64, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_releases, i64 0, i64 1)
  store i64 %waiting, i64* %slot
  %self = ptrtoint i8* %header to i64
  store i64 %self, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_releases, i64 0, i64 1)
  br label %done
run:
  store i64 1, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_releases, i64 0, i64 0)
  br label %each
each:
  %at = phi i8* [ %header, %run ], [ %next, %take ]
  %later = phi i64 [ 0, %run ], [ %after, %take ]
  store i64 0, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_releases, i64 0, i64 1)
  %data = getelementptr inbounds i8, i8* %at, i64 16
  %meta = getelementptr inbounds i8, i8* %at, i64 8
  %ops_slot = bitcast i8* %meta to void (i8*)***
  %ops = load void (i8*)**, void (i8*)*** %ops_slot
  %plain = icmp eq void (i8*)** %ops, null
  br i1 %plain, label %free_block, label %routines
routines:
  %contents = load void (i8*)*, void (i8*)** %ops
  %is_flat = icmp eq void (i8*)* %contents, null
  br i1 %is_flat, label %free_block, label %release_contents
release_contents:
  call void %contents(i8* %data)
  br label %free_block
free_block:
  call void @free(i8* %at)
  %newest = load i64, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_releases, i64 0, i64 1)
  br label %order
order:
  %from = phi i64 [ %newest, %free_block ], [ %older, %move ]
  %first = phi i64 [ %later, %free_block ], [ %from, %move ]
  %in_order = icmp eq i64 %from, 0
  br i1 %in_order, label %pick, label %move
move:
  %from_slot = inttoptr i64 %from to i64*
  %older = load i64, i64* %from_slot
  store i64 %first, i64* %from_slot
  br label %order
pick:
  %is_empty = icmp eq i64 %first, 0
  br i1 %is_empty, label %finished, label %take
take:
  %first_slot = inttoptr i64 %first to i64*
  %after = load i64, i64* %first_slot
  %next = inttoptr i64 %first to i8*
  br label %each
finished:
  store i64 0, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_releases, i64 0, i64 0)
  br label %done
done:
  ret void
}
"#,
    ),
    (
        // Nothing here gives a value to another thread, so it has no copies.
        "i64 @aic_rt_drop_flag_ends(",
        r#"define weak i64 @aic_rt_drop_flag_ends(i64 %flag) {
entry:
  ret i64 1
}
"#,
    ),
    (
        "i64 @aic_rt_release_is_deferring(",
        r#"define weak i64 @aic_rt_release_is_deferring() {
entry:
  %waiting = load i64, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_releases, i64 0, i64 1)
  ret i64 %waiting
}
"#,
    ),
    (
        "void @aic_rt_release_suspend(",
        r#"define weak void @aic_rt_release_suspend(i64* %state) {
entry:
  %all = bitcast i64* %state to [2 x i64]*
  %before = load [2 x i64], [2 x i64]* @aic_rt_library_releases
  store [2 x i64] %before, [2 x i64]* %all
  store [2 x i64] zeroinitializer, [2 x i64]* @aic_rt_library_releases
  ret void
}
"#,
    ),
    (
        "void @aic_rt_release_resume(",
        r#"define weak void @aic_rt_release_resume(i64* %state) {
entry:
  %all = bitcast i64* %state to [2 x i64]*
  %before = load [2 x i64], [2 x i64]* %all
  store [2 x i64] %before, [2 x i64]* @aic_rt_library_releases
  ret void
}
"#,
    ),
    (
        "i8* @aic_rt_box_alloc(",
        r#"define weak i8* @aic_rt_box_alloc(i64 %size, i8* %ops) {
entry:
  %ptr = call i8* @aic_rt_heap_alloc(i64 %size)
  %meta = getelementptr inbounds i8, i8* %ptr, i64 -8
  %ops_slot = bitcast i8* %meta to i8**
  store i8* %ops, i8** %ops_slot
  ret i8* %ptr
}
"#,
    ),
    (
        // Only the runtime starts threads, so nobody calls this.
        "void @aic_rt_string_hand_over(",
        r#"define weak void @aic_rt_string_hand_over(i8* %slot, i64 %mode) {
entry:
  ret void
}
"#,
    ),
    (
        "void @aic_rt_box_hand_over(",
        r#"define weak void @aic_rt_box_hand_over(i8* %slot, i64 %mode) {
entry:
  ret void
}
"#,
    ),
    (
        "void @aic_rt_drop_flag_share(",
        r#"define weak void @aic_rt_drop_flag_share(i64* %flag) {
entry:
  ret void
}
"#,
    ),
    (
        "i64 @aic_rt_is_unique(",
        r#"define weak i64 @aic_rt_is_unique(i8* %ptr) {
entry:
  %none = icmp eq i8* %ptr, null
  br i1 %none, label %shared, label %block
block:
  %header = getelementptr inbounds i8, i8* %ptr, i64 -16
  %slot = bitcast i8* %header to i64*
  %count = load i64, i64* %slot
  %is_one = icmp eq i64 %count, 1
  %result = zext i1 %is_one to i64
  ret i64 %result
shared:
  ret i64 0
}
"#,
    ),
    (
        "i64 @aic_rt_own(",
        r#"define weak i64 @aic_rt_own(i8* %ptr) {
entry:
  %none = icmp eq i8* %ptr, null
  br i1 %none, label %shared, label %block
block:
  %header = getelementptr inbounds i8, i8* %ptr, i64 -16
  %slot = bitcast i8* %header to i64*
  %count = load i64, i64* %slot
  %is_one = icmp eq i64 %count, 1
  %result = zext i1 %is_one to i64
  ret i64 %result
shared:
  ret i64 0
}
"#,
    ),
    (
        // One comparison runs, and the comparisons in it wait in a list: the
        // address of the next one, the function, and the two values.
        "i64 @aic_rt_eq_step(",
        r#"define weak i64 @aic_rt_eq_step(i64 (i8*, i8*)* %run, i8* %left, i8* %right, i64 %size) {
entry:
  %running = load i64, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_equals, i64 0, i64 0)
  %is_running = icmp ne i64 %running, 0
  br i1 %is_running, label %wait, label %first
wait:
  %node = call i8* @aic_rt_heap_alloc(i64 112)
  %words = bitcast i8* %node to i64*
  %before = load i64, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_equals, i64 0, i64 1)
  store i64 %before, i64* %words
  %run_slot = getelementptr inbounds i64, i64* %words, i64 1
  %run_word = ptrtoint i64 (i8*, i8*)* %run to i64
  store i64 %run_word, i64* %run_slot
  %left_words = bitcast i8* %left to i64*
  %right_words = bitcast i8* %right to i64*
  %count = udiv i64 %size, 8
  br label %next_word
next_word:
  %at = phi i64 [ 0, %wait ], [ %after, %copy_word ]
  %more = icmp ult i64 %at, %count
  br i1 %more, label %copy_word, label %queued
copy_word:
  %left_from = getelementptr inbounds i64, i64* %left_words, i64 %at
  %left_word = load i64, i64* %left_from
  %left_at = add i64 %at, 2
  %left_to = getelementptr inbounds i64, i64* %words, i64 %left_at
  store i64 %left_word, i64* %left_to
  %right_from = getelementptr inbounds i64, i64* %right_words, i64 %at
  %right_word = load i64, i64* %right_from
  %right_at = add i64 %at, 8
  %right_to = getelementptr inbounds i64, i64* %words, i64 %right_at
  store i64 %right_word, i64* %right_to
  %after = add i64 %at, 1
  br label %next_word
queued:
  %self = ptrtoint i8* %node to i64
  store i64 %self, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_equals, i64 0, i64 1)
  ret i64 1
first:
  store i64 1, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_equals, i64 0, i64 0)
  %outer = call i64 %run(i8* %left, i8* %right)
  br label %take
take:
  %same = phi i64 [ %outer, %first ], [ %same, %free_node ], [ %result, %compare ]
  %waiting = load i64, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_equals, i64 0, i64 1)
  %is_empty = icmp eq i64 %waiting, 0
  br i1 %is_empty, label %finished, label %taken
taken:
  %next = inttoptr i64 %waiting to i64*
  %older = load i64, i64* %next
  store i64 %older, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_equals, i64 0, i64 1)
  %next_bytes = bitcast i64* %next to i8*
  %header = getelementptr inbounds i8, i8* %next_bytes, i64 -16
  %is_open = icmp ne i64 %same, 0
  br i1 %is_open, label %compare, label %free_node
compare:
  %next_run_slot = getelementptr inbounds i64, i64* %next, i64 1
  %next_run_word = load i64, i64* %next_run_slot
  %next_run = inttoptr i64 %next_run_word to i64 (i8*, i8*)*
  %next_left = getelementptr inbounds i8, i8* %next_bytes, i64 16
  %next_right = getelementptr inbounds i8, i8* %next_bytes, i64 64
  %result = call i64 %next_run(i8* %next_left, i8* %next_right)
  call void @free(i8* %header)
  br label %take
free_node:
  call void @free(i8* %header)
  br label %take
finished:
  store i64 0, i64* getelementptr inbounds ([2 x i64], [2 x i64]* @aic_rt_library_equals, i64 0, i64 0)
  ret i64 %same
}
"#,
    ),
    (
        "void @aic_rt_eq_suspend(",
        r#"define weak void @aic_rt_eq_suspend(i64* %state) {
entry:
  %all = bitcast i64* %state to [2 x i64]*
  %before = load [2 x i64], [2 x i64]* @aic_rt_library_equals
  store [2 x i64] %before, [2 x i64]* %all
  store [2 x i64] zeroinitializer, [2 x i64]* @aic_rt_library_equals
  ret void
}
"#,
    ),
    (
        "void @aic_rt_eq_resume(",
        r#"define weak void @aic_rt_eq_resume(i64* %state) {
entry:
  %all = bitcast i64* %state to [2 x i64]*
  %before = load [2 x i64], [2 x i64]* %all
  store [2 x i64] %before, [2 x i64]* @aic_rt_library_equals
  ret void
}
"#,
    ),
];

/// What the weak definitions of the releases know about each thread: whether a
/// release runs, and the last block that waits since the current one began.
const LIBRARY_RELEASE_STATE: &str =
    "@aic_rt_library_releases = weak thread_local global [2 x i64] zeroinitializer\n";

/// The same for the comparisons of values that contain themselves.
const LIBRARY_EQ_STATE: &str =
    "@aic_rt_library_equals = weak thread_local global [2 x i64] zeroinitializer\n";

/// Gives an `obj` or `lib` artifact weak definitions of the reference
/// counting functions it calls, so that a C program can still link a module
/// that only passes strings, closures or values with `Drop` around without
/// the Liyana runtime. A linked runtime replaces them (see
/// `add_library_panic_fallback`).
fn add_library_memory_fallback(llvm_ir: &str) -> String {
    let uses = |signature: &str| {
        // The records of the routines of a type refer to these two.
        let word = if signature.contains("_hand_over(") {
            "declare"
        } else {
            "call"
        };
        llvm_ir.contains(&format!("{word} {signature}"))
    };
    let mut needed: Vec<bool> = LIBRARY_MEMORY_FALLBACKS
        .iter()
        .map(|(signature, _)| uses(signature))
        .collect();
    // A copy, a box and a comparison that waits allocate.
    needed[2] |= needed[3] || needed[9] || needed[14];
    if !needed.contains(&true) {
        return llvm_ir.to_string();
    }
    let mut out = String::with_capacity(llvm_ir.len() + 4096);
    for line in llvm_ir.lines() {
        let declared = line.trim_start().strip_prefix("declare ");
        let replaced =
            LIBRARY_MEMORY_FALLBACKS
                .iter()
                .zip(&needed)
                .any(|((signature, _), needed)| {
                    *needed && declared.is_some_and(|rest| rest.starts_with(signature))
                });
        if !replaced {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str(
        "\n; Weak fallbacks for `obj`/`lib` artifacts linked without the Liyana runtime.\n",
    );
    // An `extern "C"` declaration of `malloc`/`free` in the module is reused.
    for (symbol, declaration, used) in [
        ("malloc", "declare i8* @malloc(i64)\n", needed[2]),
        ("_Exit", "declare void @_Exit(i32)\n", needed[2]),
        (
            "free",
            "declare void @free(i8*)\n",
            needed[1] || needed[4] || needed[14],
        ),
    ] {
        let declared = llvm_ir.lines().any(|line| {
            line.trim_start().starts_with("declare ") && line.contains(&format!(" @{symbol}("))
        });
        if used && !declared {
            out.push_str(declaration);
        }
    }
    if needed[4] || needed[6..9].contains(&true) {
        out.push_str(LIBRARY_RELEASE_STATE);
    }
    if needed[14..].contains(&true) {
        out.push_str(LIBRARY_EQ_STATE);
    }
    for ((_, definition), needed) in LIBRARY_MEMORY_FALLBACKS.iter().zip(&needed) {
        if *needed {
            out.push('\n');
            out.push_str(definition);
        }
    }
    out
}

fn rewrite_wasm_entry_wrapper(llvm_ir: &str) -> String {
    let mut text = llvm_ir
        .replace("  call void @aic_rt_stack_ensure_min(i64 67108864)\n", "")
        .replace(
            "  call void @aic_rt_env_set_args(i32 %argc, i8** %argv)\n",
            "",
        );
    // The host can call it.
    let main = text
        .lines()
        .find(|line| line.starts_with("define internal ") && line.contains(" @aic_main("))
        .map(str::to_string);
    if let Some(line) = main {
        text = text.replacen(&line, &line.replacen("internal ", "", 1), 1);
    }
    if text.contains(" call i64 @aic_rt_conc_spawn_fn_stack(") {
        text = text.replacen(
            "declare i64 @aic_rt_conc_spawn_fn_stack(i64, i64, i64, i64*)\n",
            WASM_SPAWN_WITH_STACK,
            1,
        );
    }
    text
}

/// WebAssembly has one stack, and the build fixes its size. So no host can start such a task,
/// and the program does not ask for it: the closure ends, and 7 is `Io`.
const WASM_SPAWN_WITH_STACK: &str = r"define internal i64 @aic_rt_conc_spawn_fn_stack(i64 %entry, i64 %env, i64 %stack_bytes, i64* %task) {
  store i64 0, i64* %task
  %closure = inttoptr i64 %env to i8*
  call void @aic_rt_box_release(i8* %closure)
  ret i64 7
}
";

/// Stops a build whose output is a folder. The linker, `ar` and the copy of an object
/// would each fail with another text.
fn check_output_is_no_folder(
    output: &Path,
    artifact: ArtifactKind,
    is_wasm: bool,
) -> Result<(), DiagnosticError> {
    // `ar` and the linker of macOS write their file in place of a link to a folder.
    let replaces_link = artifact != ArtifactKind::Obj && !is_wasm;
    let is_folder = output.is_dir() && !(replaces_link && output.is_symlink());
    let ends_as_folder = (output.to_string_lossy()).ends_with(std::path::is_separator);
    if !is_folder && !ends_as_folder {
        return Ok(());
    }
    // The names that a build in the folder of a package gives.
    let file = match artifact {
        ArtifactKind::Exe if is_wasm => "main.wasm",
        ArtifactKind::Exe => "main",
        ArtifactKind::Obj => "main.o",
        ArtifactKind::Lib => "libmain.a",
    };
    let message = format!(
        "the output `{}` is the name of a folder, and a build writes a file",
        output.display()
    );
    let help = format!(
        "name a file with `-o`, for example `-o {}`; without `-o`, the output has the name of the input",
        output.join(file).display()
    );
    let mut diagnostic =
        Diagnostic::error("E5042", message, "", crate::span::Span::new(0, 0)).with_help(help);
    // It is about the command and not about a place in the program.
    diagnostic.spans.clear();
    Err(diagnostic.into())
}

fn ensure_parent_dir(path: &Path) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    Ok(())
}

fn probe_toolchain(clang_bin: &str) -> anyhow::Result<ToolchainInfo> {
    let mut command = Command::new(clang_bin);
    command.arg("--version");
    let output = command
        .output()
        .with_context(|| format!("failed to execute {clang_bin} --version"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("{clang_bin} --version failed: {}", stderr.trim());
    }
    let raw = String::from_utf8_lossy(&output.stdout).to_string();
    let Some(major) = parse_llvm_major(&raw) else {
        anyhow::bail!(
            "could not parse LLVM major version from clang --version output; output was: {}",
            raw.lines().next().unwrap_or("<empty>")
        );
    };
    Ok(ToolchainInfo {
        clang_version: raw,
        llvm_major: major,
    })
}

/// The `clang` for this build and its version.
fn resolve_clang_binary() -> anyhow::Result<(String, ToolchainInfo)> {
    let working = |path: String| probe_toolchain(&path).ok().map(|info| (path, info));
    let explicit = crate::settings::var("LIYANA_CLANG").ok();
    let explicit = explicit.filter(|path| !path.trim().is_empty());
    let mut found = explicit.and_then(working);
    found = found.or_else(|| working("clang".to_string()));
    if cfg!(target_os = "macos") {
        found = found
            .or_else(|| working("/usr/bin/clang".to_string()))
            .or_else(|| resolve_xcrun_clang_path().and_then(working));
    }
    found.context(
        "failed to locate a working clang toolchain. Set LIYANA_CLANG to a valid clang binary",
    )
}

fn resolve_xcrun_clang_path() -> Option<String> {
    let output = Command::new("xcrun")
        .arg("--find")
        .arg("clang")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() {
        None
    } else {
        Some(path)
    }
}

fn ensure_supported_toolchain(info: &ToolchainInfo) -> anyhow::Result<()> {
    let pinned_major = crate::settings::var("LIYANA_LLVM_PIN_MAJOR")
        .ok()
        .map(|value| {
            value.parse::<u32>().with_context(|| {
                let name = crate::settings::name_in_use("LIYANA_LLVM_PIN_MAJOR");
                format!("{name} must be an integer major version, got '{value}'")
            })
        })
        .transpose()?;

    ensure_supported_toolchain_with_pin(info, pinned_major)
}

fn ensure_supported_toolchain_with_pin(
    info: &ToolchainInfo,
    pinned_major: Option<u32>,
) -> anyhow::Result<()> {
    if info.llvm_major < MIN_SUPPORTED_LLVM_MAJOR {
        anyhow::bail!(
            "unsupported LLVM/clang major version {}. Minimum supported major is {}. \
Install a newer clang or set LIYANA_LLVM_PIN_MAJOR to a supported major for reproducible builds.",
            info.llvm_major,
            MIN_SUPPORTED_LLVM_MAJOR
        );
    }

    if let Some(expected) = pinned_major {
        if info.llvm_major != expected {
            anyhow::bail!(
                "toolchain pin mismatch: LIYANA_LLVM_PIN_MAJOR={} but detected clang major {}. \
Install a matching clang or adjust LIYANA_LLVM_PIN_MAJOR.",
                expected,
                info.llvm_major
            );
        }
    }

    Ok(())
}

fn parse_llvm_major(version_output: &str) -> Option<u32> {
    for line in version_output.lines() {
        let marker = "version ";
        let Some(idx) = line.find(marker) else {
            continue;
        };
        let tail = &line[idx + marker.len()..];
        let digits = tail
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect::<String>();
        if digits.is_empty() {
            continue;
        }
        if let Ok(major) = digits.parse::<u32>() {
            return Some(major);
        }
    }
    None
}

fn run_checked_command(mut command: Command, tool: &str, action: &str) -> anyhow::Result<()> {
    let rendered = render_command(&command);
    let output = command.output().with_context(|| {
        format!("failed to execute {tool} while {action}; ensure `{tool}` is installed and in PATH")
    })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        format!("stderr: {stderr}")
    } else if !stdout.is_empty() {
        format!("stdout: {stdout}")
    } else {
        "no compiler output".to_string()
    };
    anyhow::bail!("{tool} failed while {action} ({rendered}); {detail}");
}

fn render_command(command: &Command) -> String {
    let mut out = command.get_program().to_string_lossy().to_string();
    for arg in command.get_args() {
        out.push(' ');
        out.push_str(&arg.to_string_lossy());
    }
    out
}

fn append_link_options(command: &mut Command, link: &LinkOptions) {
    for path in &link.search_paths {
        command.arg("-L").arg(path);
    }
    for object in &link.objects {
        command.arg(object);
    }
    for lib in &link.libs {
        command.arg(format!("-l{lib}"));
    }
}

fn target_flag(target_triple: Option<&str>) -> Vec<String> {
    let target = target_triple.map(|target| format!("--target={target}"));
    target.into_iter().collect()
}

fn target_is_wasm(target_triple: Option<&str>) -> bool {
    matches!(target_triple, Some(target) if target.starts_with("wasm32"))
}

fn target_supports_static_link(target_triple: Option<&str>) -> bool {
    match target_triple {
        Some(target) => target.contains("linux"),
        None => cfg!(target_os = "linux"),
    }
}

fn target_is_macos(target_triple: Option<&str>) -> bool {
    match target_triple {
        Some(target) => target.contains("apple-darwin"),
        None => cfg!(target_os = "macos"),
    }
}

fn target_is_linux(target_triple: Option<&str>) -> bool {
    match target_triple {
        Some(target) => target.contains("linux"),
        None => cfg!(target_os = "linux"),
    }
}

fn target_is_windows(target_triple: Option<&str>) -> bool {
    match target_triple {
        Some(target) => target.contains("windows"),
        None => cfg!(target_os = "windows"),
    }
}

fn normalize_macos_uuid_and_codesign(path: &Path, debug_info: bool) -> anyhow::Result<()> {
    let _sign = telemetry::work::phase("sign");
    remove_macos_signature(path)?;
    let uuid = normalize_macos_uuid(path)?;
    // Otherwise the folder is there from an older build, and a debugger must ignore it.
    if debug_info {
        set_uuid_of_debug_symbols(path, uuid)?;
        debug_printers::write_for_lldb(path)?;
    }
    codesign_macos_binary(path)?;
    Ok(())
}

const MACOS_UUID_BYTES: usize = 16;

/// The file with the debug information of a program for macOS.
fn debug_symbols_of(program: &Path) -> Option<PathBuf> {
    let name = program.file_name()?;
    let mut folder = name.to_os_string();
    folder.push(".dSYM");
    let symbols = program
        .with_file_name(folder)
        .join("Contents/Resources/DWARF")
        .join(name);
    symbols.is_file().then_some(symbols)
}

/// Makes the `.dSYM` of a program. The program only names the objects of the build, which
/// go away. `clang` does this alone when it links a source.
fn collect_debug_info(clang_bin: &str, program: &Path) -> anyhow::Result<()> {
    let _debug = telemetry::work::phase("debug");
    let name = Command::new(clang_bin)
        .arg("-print-prog-name=dsymutil")
        .output();
    let name = name.with_context(|| format!("failed to execute {clang_bin}"))?;
    let name = String::from_utf8_lossy(&name.stdout).trim().to_string();
    let mut folder = program.as_os_str().to_os_string();
    folder.push(".dSYM");
    let mut command = Command::new(&name);
    command.arg("-o").arg(folder).arg(program);
    run_checked_command(command, &name, "collecting the debug information")
}

/// Debuggers only use a `.dSYM` with the UUID of the program next to it.
fn set_uuid_of_debug_symbols(program: &Path, uuid: [u8; MACOS_UUID_BYTES]) -> anyhow::Result<()> {
    let Some(symbols) = debug_symbols_of(program) else {
        return Ok(());
    };
    let (mut bytes, uuid_range) = read_macos_uuid(&symbols)?;
    bytes[uuid_range].copy_from_slice(&uuid);
    fs::write(&symbols, bytes)
        .with_context(|| format!("failed to write debug symbols {}", symbols.display()))
}

/// The bytes of a Mach-O file, and the range of its UUID in them.
fn read_macos_uuid(path: &Path) -> anyhow::Result<(Vec<u8>, std::ops::Range<usize>)> {
    const LC_UUID: u32 = 0x1b;
    const MH_MAGIC_64: u32 = 0xfeed_facf;
    const MACH_HEADER_64_SIZE: usize = 32;
    const NCMDS_OFFSET: usize = 16;
    const LOAD_COMMAND_SIZE: usize = 8;

    let bytes = fs::read(path)
        .with_context(|| format!("failed to read macOS artifact {}", path.display()))?;
    if bytes.len() < MACH_HEADER_64_SIZE {
        anyhow::bail!(
            "macOS artifact is too small to contain mach header: {}",
            path.display()
        );
    }
    let magic = read_u32_le(&bytes, 0).context("reading mach header magic")?;
    if magic != MH_MAGIC_64 {
        anyhow::bail!(
            "unsupported mach-o header magic {magic:#x} for {}",
            path.display()
        );
    }
    let ncmds = read_u32_le(&bytes, NCMDS_OFFSET).context("reading mach header ncmds")? as usize;
    let mut command_offset = MACH_HEADER_64_SIZE;
    let mut uuid_range: Option<std::ops::Range<usize>> = None;

    for _ in 0..ncmds {
        let cmd = read_u32_le(&bytes, command_offset).with_context(|| {
            format!(
                "reading load command id at offset {command_offset} in {}",
                path.display()
            )
        })?;
        let cmdsize = read_u32_le(&bytes, command_offset + 4).with_context(|| {
            format!(
                "reading load command size at offset {} in {}",
                command_offset + 4,
                path.display()
            )
        })? as usize;
        if cmdsize < LOAD_COMMAND_SIZE {
            anyhow::bail!(
                "invalid load command size {cmdsize} at offset {command_offset} in {}",
                path.display()
            );
        }
        let command_end = command_offset
            .checked_add(cmdsize)
            .context("load command size overflow")?;
        if command_end > bytes.len() {
            anyhow::bail!(
                "load command exceeds file bounds at offset {command_offset} in {}",
                path.display()
            );
        }

        if cmd == LC_UUID {
            if cmdsize < LOAD_COMMAND_SIZE + MACOS_UUID_BYTES {
                anyhow::bail!(
                    "LC_UUID command is truncated at offset {command_offset} in {}",
                    path.display()
                );
            }
            let uuid_start = command_offset + LOAD_COMMAND_SIZE;
            let uuid_end = uuid_start + MACOS_UUID_BYTES;
            uuid_range = Some(uuid_start..uuid_end);
            break;
        }

        command_offset = command_end;
    }

    let uuid_range = uuid_range.context(format!(
        "missing LC_UUID load command in macOS artifact {}",
        path.display()
    ))?;
    Ok((bytes, uuid_range))
}

/// Gives a program a UUID that only depends on its content, and returns it.
fn normalize_macos_uuid(path: &Path) -> anyhow::Result<[u8; MACOS_UUID_BYTES]> {
    let (mut bytes, uuid_range) = read_macos_uuid(path)?;
    let mut normalized = bytes.clone();
    normalized[uuid_range.clone()].fill(0);
    let digest = Sha256::digest(&normalized);
    let mut deterministic_uuid = [0u8; MACOS_UUID_BYTES];
    deterministic_uuid.copy_from_slice(&digest[..MACOS_UUID_BYTES]);
    deterministic_uuid[6] = (deterministic_uuid[6] & 0x0f) | 0x40;
    deterministic_uuid[8] = (deterministic_uuid[8] & 0x3f) | 0x80;
    bytes[uuid_range].copy_from_slice(&deterministic_uuid);
    fs::write(path, bytes).with_context(|| {
        format!(
            "failed to write normalized macOS artifact {}",
            path.display()
        )
    })?;
    Ok(deterministic_uuid)
}

fn remove_macos_signature(path: &Path) -> anyhow::Result<()> {
    let codesign_bin = resolve_codesign_binary();
    let rendered = format!(
        "{} --remove-signature {}",
        codesign_bin.to_string_lossy(),
        path.display()
    );
    let output = Command::new(&codesign_bin)
        .arg("--remove-signature")
        .arg(path)
        .output()
        .with_context(|| format!("failed to execute {rendered}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if stderr.contains("code object is not signed at all") {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        format!("stderr: {stderr}")
    } else if !stdout.is_empty() {
        format!("stdout: {stdout}")
    } else {
        "no tool output".to_string()
    };
    anyhow::bail!("failed to remove signature ({rendered}); {detail}");
}

fn codesign_macos_binary(path: &Path) -> anyhow::Result<()> {
    let codesign_bin = resolve_codesign_binary();
    let rendered = format!(
        "{} --force --sign - {}",
        codesign_bin.to_string_lossy(),
        path.display()
    );
    let output = Command::new(&codesign_bin)
        .arg("--force")
        .arg("--sign")
        .arg("-")
        .arg(path)
        .output()
        .with_context(|| format!("failed to execute {rendered}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        format!("stderr: {stderr}")
    } else if !stdout.is_empty() {
        format!("stdout: {stdout}")
    } else {
        "no tool output".to_string()
    };
    anyhow::bail!("codesign failed ({rendered}); {detail}");
}

fn resolve_codesign_binary() -> PathBuf {
    if let Ok(path) = crate::settings::var("LIYANA_CODESIGN") {
        if !path.trim().is_empty() {
            return PathBuf::from(path);
        }
    }
    let default = PathBuf::from("/usr/bin/codesign");
    if default.exists() {
        return default;
    }
    PathBuf::from("codesign")
}

fn read_u32_le(bytes: &[u8], offset: usize) -> anyhow::Result<u32> {
    let end = offset
        .checked_add(std::mem::size_of::<u32>())
        .context("offset overflow")?;
    let slice = bytes.get(offset..end).context("u32 read out of bounds")?;
    let mut word = [0u8; 4];
    word.copy_from_slice(slice);
    Ok(u32::from_le_bytes(word))
}

fn collect_type_templates(
    program: &ir::Program,
    type_map: &BTreeMap<ir::TypeId, String>,
    resolution: Option<&crate::resolver::Resolution>,
) -> (
    BTreeMap<String, StructTemplate>,
    BTreeMap<(String, String), StructTemplate>,
    BTreeMap<String, EnumTemplate>,
    BTreeMap<(String, String), EnumTemplate>,
    BTreeMap<String, Vec<VariantCtor>>,
) {
    let mut struct_templates = BTreeMap::new();
    let mut struct_templates_by_module = BTreeMap::new();
    let mut enum_templates = BTreeMap::new();
    let mut enum_templates_by_module = BTreeMap::new();
    let struct_modules_by_symbol = resolution
        .map(|resolution| {
            resolution
                .module_struct_infos
                .iter()
                .map(|((module, _), info)| (info.symbol, module.clone()))
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();
    let enum_modules_by_symbol = resolution
        .map(|resolution| {
            resolution
                .module_enum_infos
                .iter()
                .map(|((module, _), info)| (info.symbol, module.clone()))
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();

    for item in &program.items {
        match item {
            ir::Item::Struct(strukt) => {
                let fields = strukt
                    .fields
                    .iter()
                    .map(|field| {
                        let ty = type_map
                            .get(&field.ty)
                            .cloned()
                            .unwrap_or_else(|| "<?>".to_string());
                        (field.name.clone(), ty)
                    })
                    .collect::<Vec<_>>();
                let field_defaults = strukt
                    .fields
                    .iter()
                    .filter_map(|field| {
                        field
                            .default_value
                            .as_ref()
                            .map(|expr| (field.name.clone(), expr.clone()))
                    })
                    .collect::<BTreeMap<_, _>>();
                let template = StructTemplate {
                    shape: strukt.shape,
                    generics: strukt.generics.iter().map(|g| g.name.clone()).collect(),
                    fields,
                    written_names: (strukt.fields.iter())
                        .map(|field| field_names::written(&field.name, &field.attrs).to_string())
                        .collect(),
                    field_defaults,
                    has_condition: strukt.invariant.is_some(),
                    allowed: program.allowed_values.get(&strukt.symbol).cloned(),
                };
                if let Some(module) = struct_modules_by_symbol.get(&strukt.symbol) {
                    struct_templates_by_module
                        .insert((module.clone(), strukt.name.clone()), template.clone());
                }
                struct_templates.insert(strukt.name.clone(), template);
            }
            ir::Item::Enum(enm) => {
                let variants = enm
                    .variants
                    .iter()
                    .map(|variant| {
                        let payload = variant.payload.and_then(|id| type_map.get(&id).cloned());
                        (variant.name.clone(), payload)
                    })
                    .collect::<Vec<_>>();
                let template = EnumTemplate {
                    generics: enm.generics.iter().map(|g| g.name.clone()).collect(),
                    variants,
                };
                if let Some(module) = enum_modules_by_symbol.get(&enm.symbol) {
                    enum_templates_by_module
                        .insert((module.clone(), enm.name.clone()), template.clone());
                }
                enum_templates.insert(enm.name.clone(), template);
            }
            _ => {}
        }
    }

    enum_templates
        .entry("Option".to_string())
        .or_insert_with(|| EnumTemplate {
            generics: vec!["T".to_string()],
            variants: vec![
                ("None".to_string(), None),
                ("Some".to_string(), Some("T".to_string())),
            ],
        });
    enum_templates
        .entry("Result".to_string())
        .or_insert_with(|| EnumTemplate {
            generics: vec!["T".to_string(), "E".to_string()],
            variants: vec![
                ("Ok".to_string(), Some("T".to_string())),
                ("Err".to_string(), Some("E".to_string())),
            ],
        });

    let mut variant_ctors: BTreeMap<String, Vec<VariantCtor>> = BTreeMap::new();
    for (enum_name, template) in &enum_templates {
        for (idx, (variant_name, _)) in template.variants.iter().enumerate() {
            variant_ctors
                .entry(variant_name.clone())
                .or_default()
                .push(VariantCtor {
                    enum_name: enum_name.clone(),
                    variant_index: idx,
                });
        }
    }
    for ctors in variant_ctors.values_mut() {
        ctors.sort_by(|a, b| {
            a.enum_name
                .cmp(&b.enum_name)
                .then(a.variant_index.cmp(&b.variant_index))
        });
    }

    (
        struct_templates,
        struct_templates_by_module,
        enum_templates,
        enum_templates_by_module,
        variant_ctors,
    )
}

fn collect_internal_aliases_and_consts(
    program: &ir::Program,
    type_map: &BTreeMap<ir::TypeId, String>,
) -> (BTreeMap<String, AliasDef>, BTreeMap<String, ConstDef>) {
    let mut aliases = BTreeMap::new();
    let mut consts = BTreeMap::new();

    for item in &program.items {
        let ir::Item::Function(func) = item else {
            continue;
        };

        if let Some(alias_name) = decode_internal_type_alias(&func.name) {
            aliases.insert(
                alias_name.to_string(),
                AliasDef {
                    generics: func.generics.iter().map(|g| g.name.clone()).collect(),
                    target: type_map
                        .get(&func.ret_type)
                        .cloned()
                        .unwrap_or_else(|| "<?>".to_string()),
                    span: func.span,
                },
            );
            continue;
        }

        if let Some(const_name) = decode_internal_const(&func.name) {
            consts.insert(
                const_name.to_string(),
                ConstDef {
                    declared_ty: type_map
                        .get(&func.ret_type)
                        .cloned()
                        .unwrap_or_else(|| "<?>".to_string()),
                    init: func.body.tail.as_ref().map(|expr| (**expr).clone()),
                    span: func.span,
                },
            );
        }
    }

    (aliases, consts)
}
/// The `drop` methods of the program.
#[derive(Default)]
struct DropMethods {
    /// Those of an `impl` for one type, by the type.
    of_types: BTreeMap<String, ir::SymbolId>,
    /// Those of an `impl` with type parameters, with its type and its parameters.
    generic: Vec<(String, Vec<ir::GenericParam>, ir::SymbolId)>,
}

impl DropMethods {
    fn collect(program: &ir::Program, type_map: &BTreeMap<ir::TypeId, String>) -> Self {
        let mut found = Self::default();
        for item in &program.items {
            let ir::Item::Impl(def) = item else {
                continue;
            };
            if def.is_inherent || def.trait_name != "Drop" {
                continue;
            }
            let target = def.trait_args.first().and_then(|ty| type_map.get(ty));
            let mut methods = def.methods.iter();
            let method = methods.find(|method| method_base_name(&method.name) == "drop");
            let (Some(target), Some(method)) = (target.cloned(), method) else {
                continue;
            };
            if def.generics.is_empty() {
                found.of_types.entry(target).or_insert(method.symbol);
            } else {
                let generics = def.generics.clone();
                found.generic.push((target, generics, method.symbol));
            }
        }
        found
    }

    fn has(&self, method: ir::SymbolId) -> bool {
        let mut generic = self.generic.iter();
        self.of_types.values().any(|it| *it == method) || generic.any(|(.., it)| *it == method)
    }

    /// The method for a value of the type `ty`, with its type arguments.
    fn find(&self, ty: &LType) -> Option<ir::CallTypeArgs> {
        if self.of_types.is_empty() && self.generic.is_empty() {
            return None;
        }
        let ty = render_type(ty);
        if let Some(method) = self.of_types.get(&ty) {
            return Some(ir::CallTypeArgs::of(*method, Vec::new()));
        }
        if self.generic.is_empty() {
            return None;
        }
        let ty = crate::typecheck::impl_type_key(&ty);
        self.generic.iter().find_map(|(target, generics, method)| {
            let types = crate::typecheck::types_of_impl(target, generics, &ty)?;
            Some(ir::CallTypeArgs::of(*method, types))
        })
    }
}

fn collect_direct_calls_in_block(block: &ir::Block, out: &mut BTreeSet<ir::SymbolId>) {
    for stmt in &block.stmts {
        match stmt {
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Assign { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => collect_direct_calls_in_expr(expr, out),
            ir::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    collect_direct_calls_in_expr(expr, out);
                }
            }
        }
    }
    if let Some(tail) = &block.tail {
        collect_direct_calls_in_expr(tail, out);
    }
}

fn collect_direct_calls_in_expr(expr: &ir::Expr, out: &mut BTreeSet<ir::SymbolId>) {
    match &expr.kind {
        ir::ExprKind::Call {
            callee,
            args,
            symbol,
            ..
        } => {
            out.extend(*symbol);
            collect_direct_calls_in_expr(callee, out);
            for arg in args {
                collect_direct_calls_in_expr(arg, out);
            }
        }
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                collect_direct_calls_in_expr(value, out);
            }
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                collect_direct_calls_in_expr(arg, out);
            }
        }
        ir::ExprKind::FieldAccess { base, .. }
        | ir::ExprKind::Unary { expr: base, .. }
        | ir::ExprKind::Borrow { expr: base, .. }
        | ir::ExprKind::Await { expr: base }
        | ir::ExprKind::Try { expr: base } => collect_direct_calls_in_expr(base, out),
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            collect_direct_calls_in_expr(lhs, out);
            collect_direct_calls_in_expr(rhs, out);
        }
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            collect_direct_calls_in_expr(cond, out);
            collect_direct_calls_in_block(then_block, out);
            collect_direct_calls_in_block(else_block, out);
        }
        ir::ExprKind::Match { expr, arms } => {
            collect_direct_calls_in_expr(expr, out);
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    collect_direct_calls_in_expr(guard, out);
                }
                collect_direct_calls_in_expr(&arm.body, out);
            }
        }
        ir::ExprKind::While { cond, body, .. } => {
            collect_direct_calls_in_expr(cond, out);
            collect_direct_calls_in_block(body, out);
        }
        ir::ExprKind::Loop { body, .. }
        | ir::ExprKind::UnsafeBlock { block: body }
        | ir::ExprKind::Block { block: body } => {
            collect_direct_calls_in_block(body, out);
        }
        ir::ExprKind::Break { expr, .. } => {
            if let Some(expr) = expr {
                collect_direct_calls_in_expr(expr, out);
            }
        }
        ir::ExprKind::Closure { body, .. } => collect_direct_calls_in_block(body, out),
        _ => {}
    }
}

/// The functions that each function calls and that can call it back. The checker
/// chose the callees: modules can have functions with equal names.
fn collect_recursive_call_targets(
    program: &ir::Program,
) -> BTreeMap<ir::SymbolId, BTreeSet<ir::SymbolId>> {
    let mut direct_calls = BTreeMap::<ir::SymbolId, BTreeSet<ir::SymbolId>>::new();
    for item in &program.items {
        let ir::Item::Function(func) = item else {
            continue;
        };
        let mut calls = BTreeSet::new();
        collect_direct_calls_in_block(&func.body, &mut calls);
        direct_calls.insert(func.symbol, calls);
    }

    let calls_back = |caller: ir::SymbolId, callee: ir::SymbolId| {
        callee == caller
            || direct_calls
                .get(&callee)
                .is_some_and(|targets| targets.contains(&caller))
    };
    direct_calls
        .iter()
        .map(|(caller, callees)| {
            let callees = callees.iter().copied();
            let recursive = callees.filter(|callee| calls_back(*caller, *callee));
            (*caller, recursive.collect())
        })
        .collect()
}

struct Generator<'a> {
    program: &'a ir::Program,
    resolution: Option<&'a crate::resolver::Resolution>,
    file: &'a str,
    source_files: SourceFiles,
    callers: Callers,
    debug: Option<debug_info::DebugInfo>,
    instances: BTreeMap<String, Instance>,
    closures: BTreeMap<String, ClosureCode>,
    functions: FunctionSet,
    diagnostics: Vec<Diagnostic>,
    out: Vec<String>,
    globals: Vec<String>,
    string_counter: usize,
    temp_counter: usize,
    label_counter: usize,
    fn_sigs: BTreeMap<String, FnSig>,
    fn_sigs_by_symbol: BTreeMap<ir::SymbolId, FnSig>,
    fn_llvm_names: BTreeMap<ir::SymbolId, String>,
    /// The exported function that has the name without its module.
    exported_names: BTreeMap<String, ir::SymbolId>,
    /// The function behind each LLVM name, except for generic instances.
    fn_symbols: BTreeMap<String, ir::SymbolId>,
    /// The checked declaration, including impl methods, in this program.
    functions_by_symbol: BTreeMap<ir::SymbolId, &'a ir::Function>,
    /// The functions that check a clause when they start or end.
    functions_with_contract: BTreeSet<ir::SymbolId>,
    extern_decls: BTreeSet<String>,
    type_map: BTreeMap<ir::TypeId, String>,
    type_aliases: BTreeMap<String, AliasDef>,
    const_defs: BTreeMap<String, ConstDef>,
    const_values: BTreeMap<String, ConstValue>,
    /// The pointer to the elements of each constant list, by the place of the elements in the
    /// compiler and their type. The list stays here, so no other one gets the same place.
    const_lists: BTreeMap<(usize, String), (Arc<[ConstValue]>, String)>,
    const_failures: BTreeSet<String>,
    struct_templates: BTreeMap<String, StructTemplate>,
    struct_templates_by_module: BTreeMap<(String, String), StructTemplate>,
    enum_templates: BTreeMap<String, EnumTemplate>,
    enum_templates_by_module: BTreeMap<(String, String), EnumTemplate>,
    variant_ctors: BTreeMap<String, Vec<VariantCtor>>,
    /// The `drop` methods. They take `self` by address, so that the release that runs
    /// one can release what it leaves.
    drop_methods: DropMethods,
    /// Whether `==` on a type compares a type that contains itself.
    recursive_core_types: BTreeMap<String, bool>,
    /// Whether the JSON of a type can contain the JSON of another value of it.
    recursive_json_types: BTreeMap<String, bool>,
    /// Whether any type of the program names a trait object.
    uses_dyn: bool,
    /// Calls without a symbol still need every candidate with this bare name.
    generic_fn_instances: BTreeMap<String, BTreeMap<String, Rc<GenericFnInstance>>>,
    /// A symbol identifies one declaration here. Its ordered, concrete type
    /// arguments include those of the impl and the method after resolution.
    specializations: BTreeMap<ir::SymbolId, BTreeMap<Vec<String>, Rc<GenericFnInstance>>>,
    #[cfg(test)]
    specialization_hits: usize,
    /// For each call that is lowered now, the innermost last: the type
    /// arguments that the checker chose, with the types of the current instance.
    call_type_args: Vec<Option<ir::CallTypeArgs>>,
    /// For the same calls: the measure that the call hands over.
    call_measures: Vec<Option<generator_measures::HandedMeasure>>,
    /// The calls whose clauses are proved, in a build that checks the proofs.
    proved_calls: ProvedCalls,
    /// Bare function names that more than one function declares (a user
    /// `first` next to std `first`).
    shared_fn_names: BTreeSet<String>,
    active_type_bindings: Option<BTreeMap<String, String>>,
    closure_counter: usize,
    async_counter: usize,
    deferred_fn_defs: Vec<Vec<String>>,
    /// Functions whose first parameter is a `&mut self` receiver. They take
    /// the receiver as a pointer to the caller's storage.
    mutable_receiver_fns: BTreeSet<String>,
    /// Symbols of the functions in `mutable_receiver_fns`, so a call the
    /// checker resolved is not confused with a same-named function.
    mutable_receiver_symbols: BTreeSet<ir::SymbolId>,
    /// Declarations of LLVM intrinsics used by the module (for example
    /// `llvm.fptosi.sat.i8.f64`), emitted once in the header.
    llvm_intrinsic_decls: BTreeSet<String>,
    async_ready_helpers: BTreeMap<String, (String, String, String)>,
    fn_value_adapters: BTreeMap<String, String>,
    function_modules_by_symbol: BTreeMap<ir::SymbolId, String>,
    recursive_call_targets: BTreeMap<ir::SymbolId, BTreeSet<ir::SymbolId>>,
    dyn_traits: BTreeMap<String, DynTraitInfo>,
    dyn_vtable_globals: BTreeMap<String, String>,
    generated_dyn_wrappers: BTreeSet<String>,
    call_sig_overrides: Vec<CallSigOverride>,
    type_module_stack: Vec<String>,
    /// The types that `parse_type_repr` has read, for each module.
    known_types: HashMap<String, HashMap<String, LType>>,
    /// Numeric parameter types of the arguments of the call being lowered,
    /// by argument node, while a builtin lowering may consume them. An
    /// argument generated without an expected type takes its parameter's
    /// type, as the argument of a user call does (see `gen_call`).
    builtin_call_arg_types: BTreeMap<ir::NodeId, LType>,
    /// For each generic function, the parameters whose declared type is a
    /// numeric primitive (`index: Int`), which every instance shares.
    generic_fn_numeric_params: BTreeMap<ir::SymbolId, Vec<Option<LType>>>,
    /// Retain, release and deep-copy functions, by kind and type.
    memory_glue_fns: BTreeMap<(generator_memory::GlueKind, String), String>,
    /// The functions of the core traits, by type (`generator_traits`).
    core_fns: BTreeMap<(crate::core_traits::CoreTrait, String), String>,
    /// The functions that return the text of `debug()`, by type.
    core_text_fns: BTreeMap<String, String>,
    /// What the elements of a `Vec` type contain, by the module that names it.
    vec_contents: BTreeMap<(generator_memory::Content, Option<String>, String), bool>,
    /// The null-checked functions around the runtime's reference counting that
    /// are generated so far.
    null_checked_fns: BTreeSet<&'static str>,
    /// Element and box operation records the runtime calls back through.
    memory_ops_globals: BTreeMap<String, String>,
    /// The type of the elements and their operations, for each function for a write, and for
    /// each function for a push that generated code can do. The name is in the set when the
    /// function has a version with a mark, see `owner_marks`.
    element_writes: BTreeMap<String, (String, String)>,
    element_pushes: BTreeMap<String, (String, String)>,
    marked_accesses: BTreeSet<String>,
    /// Expressions known to contain (or not) an assignment to a local.
    assigning_exprs: BTreeMap<ir::NodeId, bool>,
    last_uses: crate::last_use::LastUses,
}

#[derive(Debug, Clone)]
struct CallSigOverride {
    name: String,
    sig: FnSig,
}

#[derive(Debug, Clone)]
struct FnCtx {
    lines: Vec<String>,
    vars: Vec<BTreeMap<String, Local>>,
    drop_scopes: Vec<DropScope>,
    terminated: bool,
    current_label: String,
    ret_ty: LType,
    async_inner_ret: Option<LType>,
    /// The function in the debug information, and the place in its file that the
    /// code is for.
    debug_scope: Option<usize>,
    debug_place: Option<debug_info::Place>,
    loop_stack: Vec<LoopFrame>,
    current_fn_llvm_name: String,
    current_fn_sig: FnSig,
    tail_return_mode: bool,
    async_poll_ctx: Option<AsyncPollCtx>,
    // Parameters whose `requires` clause proves them safe as divisors.
    divisor_facts: BTreeMap<String, DivisorFact>,
    // Parameter ranges proven by the `requires` clause; they let integer
    // arithmetic skip its overflow check.
    range_facts: BTreeMap<String, overflow_facts::Range>,
    // Ranges of immutable integer `let` bindings, keyed by their slot.
    local_ranges: BTreeMap<String, overflow_facts::Range>,
    mem: generator_memory::MemCtx,
}

impl FnCtx {
    /// The code from here on is for this place in the file.
    fn set_place(&mut self, place: Option<debug_info::Place>) {
        if let Some(place) = place.filter(|place| self.debug_place != Some(*place)) {
            self.debug_place = Some(place);
            self.lines.push(debug_info::DebugInfo::mark(place));
        }
    }

    /// The context of a function that the compiler writes itself, before its
    /// first line of code.
    fn of_helper(name: &str, params: Vec<LType>, ret: LType) -> Self {
        FnCtx {
            lines: vec!["entry:".to_string()],
            vars: vec![BTreeMap::new()],
            drop_scopes: vec![DropScope::default()],
            terminated: false,
            current_label: "entry".to_string(),
            ret_ty: ret.clone(),
            async_inner_ret: None,
            debug_scope: None,
            debug_place: None,
            loop_stack: Vec::new(),
            current_fn_llvm_name: name.to_string(),
            current_fn_sig: FnSig {
                is_extern: false,
                extern_symbol: None,
                extern_abi: None,
                is_intrinsic: false,
                intrinsic_abi: None,
                params,
                ret,
            },
            tail_return_mode: false,
            async_poll_ctx: None,
            divisor_facts: BTreeMap::new(),
            range_facts: BTreeMap::new(),
            local_ranges: BTreeMap::new(),
            mem: Default::default(),
        }
    }
}

#[derive(Debug, Clone)]
struct AsyncFramePlan {
    frame_llvm: String,
    /// Type and index of the frame field that holds the temporaries.
    spill_llvm: String,
    spill_index: usize,
    state_index: usize,
    await_storage_index: usize,
    param_indices: Vec<usize>,
    local_indices: BTreeMap<ir::SymbolId, usize>,
    local_types: BTreeMap<ir::SymbolId, LType>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AsyncPendingKind {
    Future,
    NetInt,
    NetString,
    TlsInt,
    TlsString,
    FsTask,
}

#[derive(Debug, Clone)]
struct AsyncPendingState {
    state_id: i32,
    label: String,
    kind: AsyncPendingKind,
}

#[derive(Debug, Clone)]
struct AsyncPollCtx {
    state_ptr: String,
    await_storage_ptr: String,
    local_ptrs: BTreeMap<ir::SymbolId, String>,
    state_labels: Vec<(i32, String)>,
    pending_states: Vec<AsyncPendingState>,
    next_state_id: i32,
    dispatch_placeholder: String,
    completed_label: String,
    invalid_label: String,
    /// The frame's storage for temporaries: its LLVM type, a pointer to it,
    /// and the types of its slots so far.
    spill_llvm: String,
    spill_ptr: String,
    spill_types: Vec<LType>,
    /// The slots of names that borrow: nobody releases what they hold.
    borrowed_spills: BTreeSet<usize>,
}

/// Takes the entry of a call from the stack, also when `gen_call` returns early.
struct CallSigOverrideGuard {
    stack: *mut Vec<CallSigOverride>,
    pushed: bool,
}

#[allow(unsafe_code)]
impl Drop for CallSigOverrideGuard {
    fn drop(&mut self) {
        if self.pushed {
            // SAFETY: `stack` is a field of the generator. The guard is a variable of a
            // method of the generator, so the generator is still there, and no reference
            // to the field is in use.
            unsafe {
                (*self.stack).pop();
            }
        }
    }
}

/// Takes the module of a function from the stack when the work on the function is over.
struct TypeModuleGuard {
    stack: *mut Vec<String>,
    pushed: bool,
}

#[allow(unsafe_code)]
impl Drop for TypeModuleGuard {
    fn drop(&mut self) {
        if self.pushed && !self.stack.is_null() {
            // SAFETY: as for `CallSigOverrideGuard`.
            unsafe {
                (*self.stack).pop();
            }
        }
    }
}

#[derive(Debug, Clone)]
struct LoopFrame {
    /// Source label (`'outer`, without the quote) of a labeled loop.
    source_label: Option<String>,
    break_label: String,
    continue_label: String,
    /// The type that the context expects of the loop.
    expected_ty: Option<LType>,
    result_ty: Option<LType>,
    result_slot: Option<String>,
    scope_depth: usize,
    // Set when a `break` targets this loop; a `loop` without one never exits.
    broken: bool,
}

#[derive(Debug, Clone, Default)]
struct DropScope {
    lexical_order: Vec<ir::SymbolId>,
    locals: BTreeMap<ir::SymbolId, DropSlot>,
    /// Parameters, captures and pattern bindings.
    bindings: Vec<DropSlot>,
    /// Owned temporaries.
    temps: Vec<generator_memory::TempSlot>,
    /// For code that runs conditionally: `MemCtx::empty_slots` before it.
    empty_before: Option<BTreeSet<String>>,
}

#[derive(Debug, Clone)]
struct DropSlot {
    ty: LType,
    ptr: String,
}

/// A local that a `let` statement creates.
#[derive(Debug, Clone)]
struct LetBinding {
    symbol: ir::SymbolId,
    name: String,
    local: Local,
    /// What the scope releases. A name that borrows has nothing.
    slot: Option<DropSlot>,
}

impl LetBinding {
    fn new(symbol: ir::SymbolId, name: &str, ty: LType, ptr: String) -> Self {
        LetBinding {
            symbol,
            name: name.to_string(),
            local: Local {
                ty: ty.clone(),
                ptr: ptr.clone(),
                indirect: false,
            },
            slot: Some(DropSlot { ty, ptr }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResourceDropAction {
    FsFileClose,
    MapClose,
    SetCloseInnerMap,
    NetTcpClose,
    NetUdpClose,
    NetTlsClose,
    NetTlsServerClose,
    SecretErase,
    NetAsyncSetClose,
    ProcClose,
    BufferClose,
    ConcurrencyCloseMutex,
    ConcurrencyCloseRwLock,
    ConcurrencyArcRelease,
}

fn find_local(scopes: &[BTreeMap<String, Local>], name: &str) -> Option<Local> {
    for scope in scopes.iter().rev() {
        if let Some(local) = scope.get(name) {
            return Some(local.clone());
        }
    }
    None
}

fn lexical_block_drop_order(block: &ir::Block) -> Vec<ir::SymbolId> {
    block.lexical_drop_order()
}

fn extract_callee_path(callee: &ir::Expr) -> Option<Vec<String>> {
    fn walk(expr: &ir::Expr, out: &mut Vec<String>) -> bool {
        match &expr.kind {
            ir::ExprKind::Var(name) => {
                out.push(name.clone());
                true
            }
            ir::ExprKind::FieldAccess { base, field } => {
                if is_dereference(field) || !walk(base, out) {
                    return false;
                }
                out.push(field.clone());
                true
            }
            _ => false,
        }
    }

    let mut out = Vec::new();
    if walk(callee, &mut out) {
        Some(out)
    } else {
        None
    }
}

fn is_declared_in_scopes(scopes: &[BTreeSet<String>], name: &str) -> bool {
    scopes.iter().rev().any(|scope| scope.contains(name))
}

fn collect_closure_captures_block(
    block: &ir::Block,
    scopes: &mut Vec<BTreeSet<String>>,
    captures: &mut BTreeSet<String>,
    known_functions: &BTreeSet<String>,
) {
    scopes.push(BTreeSet::new());
    for stmt in &block.stmts {
        match stmt {
            ir::Stmt::Let { name, expr, .. } => {
                collect_closure_captures_expr(expr, scopes, captures, known_functions);
                if let Some(scope) = scopes.last_mut() {
                    scope.insert(name.clone());
                }
            }
            ir::Stmt::Assign { target, expr, .. } => {
                if !is_declared_in_scopes(scopes, target) && !known_functions.contains(target) {
                    captures.insert(target.clone());
                }
                collect_closure_captures_expr(expr, scopes, captures, known_functions);
            }
            ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => {
                collect_closure_captures_expr(expr, scopes, captures, known_functions);
            }
            ir::Stmt::Return {
                expr: Some(expr), ..
            } => collect_closure_captures_expr(expr, scopes, captures, known_functions),
            ir::Stmt::Return { expr: None, .. } => {}
        }
    }
    if let Some(tail) = &block.tail {
        collect_closure_captures_expr(tail, scopes, captures, known_functions);
    }
    scopes.pop();
}

/// Prefix for capture candidates seen only as a callee (`f(x)`) or as the
/// root of a callee path (`m.get(k)`): such a name is a captured value when
/// it is a local, else a function or a module (`map.get(k)`).
const CALLEE_CAPTURE_MARK: &str = "\u{0}callee:";

fn collect_closure_captures_expr(
    expr: &ir::Expr,
    scopes: &mut Vec<BTreeSet<String>>,
    captures: &mut BTreeSet<String>,
    known_functions: &BTreeSet<String>,
) {
    match &expr.kind {
        ir::ExprKind::Var(name) => {
            if !is_declared_in_scopes(scopes, name) && !known_functions.contains(name) {
                captures.insert(name.clone());
            }
        }
        ir::ExprKind::Call {
            callee,
            args,
            symbol,
            ..
        } => {
            if ir::names_function(callee, *symbol) {
                // A local with the same name stays outside.
            } else if let Some(path) = extract_callee_path(callee) {
                // A callee name from outside the closure that is not a
                // function is a captured `Fn` value (`|x| f(x)`). The root of
                // a longer path is a captured local (`s.f(x)`) or a module
                // (`map.get(m, k)`); only a local can be captured.
                let name = &path[0];
                if !is_declared_in_scopes(scopes, name) && !known_functions.contains(name) {
                    captures.insert(format!("{CALLEE_CAPTURE_MARK}{name}"));
                }
            } else {
                collect_closure_captures_expr(callee, scopes, captures, known_functions);
            }
            for arg in args {
                collect_closure_captures_expr(arg, scopes, captures, known_functions);
            }
        }
        ir::ExprKind::Closure { params, body, .. } => {
            let mut param_scope = BTreeSet::new();
            for param in params {
                param_scope.insert(param.name.clone());
            }
            scopes.push(param_scope);
            collect_closure_captures_block(body, scopes, captures, known_functions);
            scopes.pop();
        }
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            collect_closure_captures_expr(cond, scopes, captures, known_functions);
            collect_closure_captures_block(then_block, scopes, captures, known_functions);
            collect_closure_captures_block(else_block, scopes, captures, known_functions);
        }
        ir::ExprKind::While { cond, body, .. } => {
            collect_closure_captures_expr(cond, scopes, captures, known_functions);
            collect_closure_captures_block(body, scopes, captures, known_functions);
        }
        ir::ExprKind::Loop { body, .. } => {
            collect_closure_captures_block(body, scopes, captures, known_functions);
        }
        ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => {
            if let Some(expr) = expr {
                collect_closure_captures_expr(expr, scopes, captures, known_functions);
            }
        }
        ir::ExprKind::Continue { .. } => {}
        ir::ExprKind::Match { expr, arms } => {
            collect_closure_captures_expr(expr, scopes, captures, known_functions);
            for arm in arms {
                // The arm's pattern bindings (`Some(g)`, `(a, b)`, `S { x }`,
                // `n @ ...`, also from `if let`) are locals of the guard and
                // the body; they shadow outer names and are never captures.
                let mut bindings = BTreeSet::new();
                divisor_facts::collect_bound_names_in_pattern(&arm.pattern, &mut bindings);
                scopes.push(bindings);
                if let Some(guard) = &arm.guard {
                    collect_closure_captures_expr(guard, scopes, captures, known_functions);
                }
                collect_closure_captures_expr(&arm.body, scopes, captures, known_functions);
                scopes.pop();
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            collect_closure_captures_expr(lhs, scopes, captures, known_functions);
            collect_closure_captures_expr(rhs, scopes, captures, known_functions);
        }
        ir::ExprKind::Unary { expr, .. }
        | ir::ExprKind::Borrow { expr, .. }
        | ir::ExprKind::Await { expr }
        | ir::ExprKind::Try { expr } => {
            collect_closure_captures_expr(expr, scopes, captures, known_functions);
        }
        ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
            collect_closure_captures_block(block, scopes, captures, known_functions);
        }
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                collect_closure_captures_expr(value, scopes, captures, known_functions);
            }
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                collect_closure_captures_expr(arg, scopes, captures, known_functions);
            }
        }
        ir::ExprKind::FieldAccess { base, .. } => {
            collect_closure_captures_expr(base, scopes, captures, known_functions);
        }
        ir::ExprKind::Int(_, ..)
        | ir::ExprKind::Float(_, ..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit => {}
    }
}

/// The intrinsic that has the work of a function of `std`, for a call with the name of its module.
///
/// A function that is not generic is compared with the intrinsic, so an entry with other
/// parameters does no harm. For a generic function nothing is compared: leave it out when it
/// converts an argument or the result, as `concurrent.tl_get` does.
fn qualified_builtin_intrinsic(call_path: &[String]) -> Option<&'static str> {
    if call_path.len() < 2 {
        return None;
    }
    let name = call_path.last().map(String::as_str)?;
    let qualifier = call_path
        .get(call_path.len().saturating_sub(2))
        .map(String::as_str)?;
    let qualifier = match qualifier {
        "concurrent" => "conc",
        other => other,
    };
    match (qualifier, name) {
        ("io", "print_int") => Some("aic_io_print_int_intrinsic"),
        ("io", "print_str") => Some("aic_io_print_str_intrinsic"),
        ("io", "print_float") => Some("aic_io_print_float_intrinsic"),
        ("io", "read_line") => Some("aic_io_read_line_intrinsic"),
        ("io", "read_int") => Some("aic_io_read_int_intrinsic"),
        ("io", "read_char") => Some("aic_io_read_char_intrinsic"),
        ("io", "prompt") => Some("aic_io_prompt_intrinsic"),
        ("io", "eprint_str") => Some("aic_io_eprint_str_intrinsic"),
        ("io", "eprint_int") => Some("aic_io_eprint_int_intrinsic"),
        ("io", "println_str") => Some("aic_io_println_str_intrinsic"),
        ("io", "println_int") => Some("aic_io_println_int_intrinsic"),
        ("io", "print_bool") => Some("aic_io_print_bool_intrinsic"),
        ("io", "println_bool") => Some("aic_io_println_bool_intrinsic"),
        ("io", "flush_stdout") => Some("aic_io_flush_stdout_intrinsic"),
        ("io", "flush_stderr") => Some("aic_io_flush_stderr_intrinsic"),
        ("io", "panic") => Some("aic_io_panic_intrinsic"),
        ("time", "now_ms") => Some("aic_time_now_ms_intrinsic"),
        ("time", "monotonic_ms") => Some("aic_time_monotonic_ms_intrinsic"),
        ("time", "sleep_ms") => Some("aic_time_sleep_ms_intrinsic"),
        ("time", "parse_rfc3339") => Some("aic_time_parse_rfc3339_intrinsic"),
        ("time", "parse_iso8601") => Some("aic_time_parse_iso8601_intrinsic"),
        ("time", "format_rfc3339") => Some("aic_time_format_rfc3339_intrinsic"),
        ("time", "format_iso8601") => Some("aic_time_format_iso8601_intrinsic"),
        ("rand", "seed") => Some("aic_rand_seed_intrinsic"),
        ("rand", "random_int") => Some("aic_rand_int_intrinsic"),
        ("rand", "random_range") => Some("aic_rand_range_intrinsic"),
        ("conc", "join_task") => Some("aic_conc_join_intrinsic"),
        ("conc", "timeout_task") => Some("aic_conc_join_timeout_intrinsic"),
        ("conc", "cancel_task") => Some("aic_conc_cancel_intrinsic"),
        ("conc", "spawn_fn") => Some("aic_conc_spawn_fn_intrinsic"),
        ("conc", "join_value") => Some("aic_conc_join_value_intrinsic"),
        ("conc", "poll_value_task") => Some("aic_conc_poll_value_intrinsic"),
        ("conc", "cancel_value_task") => Some("aic_conc_cancel_value_intrinsic"),
        ("conc", "mutex_int") => Some("aic_conc_mutex_int_intrinsic"),
        ("conc", "lock_int") => Some("aic_conc_mutex_lock_intrinsic"),
        ("conc", "unlock_int") => Some("aic_conc_mutex_unlock_intrinsic"),
        ("conc", "close_mutex") => Some("aic_conc_mutex_close_intrinsic"),
        ("conc", "rwlock_int") => Some("aic_conc_rwlock_int_intrinsic"),
        ("conc", "read_lock_int") => Some("aic_conc_rwlock_read_intrinsic"),
        ("conc", "write_lock_int") => Some("aic_conc_rwlock_write_lock_intrinsic"),
        ("conc", "write_unlock_int") => Some("aic_conc_rwlock_write_unlock_intrinsic"),
        ("conc", "close_rwlock") => Some("aic_conc_rwlock_close_intrinsic"),
        ("conc", "arc_new") => Some("aic_conc_arc_new_intrinsic"),
        ("conc", "arc_clone") => Some("aic_conc_arc_clone_intrinsic"),
        ("conc", "arc_get") => Some("aic_conc_arc_get_intrinsic"),
        ("conc", "arc_strong_count") => Some("aic_conc_arc_strong_count_intrinsic"),
        ("conc", "atomic_int") => Some("aic_conc_atomic_int_intrinsic"),
        ("conc", "atomic_load") => Some("aic_conc_atomic_load_intrinsic"),
        ("conc", "atomic_store") => Some("aic_conc_atomic_store_intrinsic"),
        ("conc", "atomic_add") => Some("aic_conc_atomic_add_intrinsic"),
        ("conc", "atomic_sub") => Some("aic_conc_atomic_sub_intrinsic"),
        ("conc", "atomic_cas") => Some("aic_conc_atomic_cas_intrinsic"),
        ("conc", "atomic_bool") => Some("aic_conc_atomic_bool_intrinsic"),
        ("conc", "atomic_load_bool") => Some("aic_conc_atomic_load_bool_intrinsic"),
        ("conc", "atomic_store_bool") => Some("aic_conc_atomic_store_bool_intrinsic"),
        ("conc", "atomic_swap_bool") => Some("aic_conc_atomic_swap_bool_intrinsic"),
        ("fs", "exists") => Some("aic_fs_exists_intrinsic"),
        ("fs", "read_text") => Some("aic_fs_read_text_intrinsic"),
        ("fs", "write_text") => Some("aic_fs_write_text_intrinsic"),
        ("fs", "append_text") => Some("aic_fs_append_text_intrinsic"),
        ("fs", "copy") => Some("aic_fs_copy_intrinsic"),
        ("fs", "move") => Some("aic_fs_move_intrinsic"),
        ("fs", "delete") => Some("aic_fs_delete_intrinsic"),
        ("fs", "metadata") => Some("aic_fs_metadata_intrinsic"),
        ("fs", "walk_dir") => Some("aic_fs_walk_dir_intrinsic"),
        ("fs", "temp_file") => Some("aic_fs_temp_file_intrinsic"),
        ("fs", "temp_dir") => Some("aic_fs_temp_dir_intrinsic"),
        ("fs", "read_bytes") => Some("aic_fs_read_bytes_intrinsic"),
        ("fs", "write_bytes") => Some("aic_fs_write_bytes_intrinsic"),
        ("fs", "append_bytes") => Some("aic_fs_append_bytes_intrinsic"),
        ("fs", "open_read") => Some("aic_fs_open_read_intrinsic"),
        ("fs", "open_write") => Some("aic_fs_open_write_intrinsic"),
        ("fs", "open_append") => Some("aic_fs_open_append_intrinsic"),
        ("fs", "file_read_line") => Some("aic_fs_file_read_line_intrinsic"),
        ("fs", "file_write_str") => Some("aic_fs_file_write_str_intrinsic"),
        ("fs", "file_flush") => Some("aic_fs_file_flush_intrinsic"),
        ("fs", "file_close") => Some("aic_fs_file_close_intrinsic"),
        ("fs", "mkdir") => Some("aic_fs_mkdir_intrinsic"),
        ("fs", "mkdir_all") => Some("aic_fs_mkdir_all_intrinsic"),
        ("fs", "rmdir") => Some("aic_fs_rmdir_intrinsic"),
        ("fs", "list_dir") => Some("aic_fs_list_dir_intrinsic"),
        ("fs", "create_symlink") => Some("aic_fs_create_symlink_intrinsic"),
        ("fs", "read_symlink") => Some("aic_fs_read_symlink_intrinsic"),
        ("fs", "set_readonly") => Some("aic_fs_set_readonly_intrinsic"),
        ("fs", "async_shutdown") => Some("aic_fs_async_shutdown_intrinsic"),
        ("fs", "async_runtime_pressure") => Some("aic_fs_async_pressure_intrinsic"),
        ("env", "get") => Some("aic_env_get_intrinsic"),
        ("env", "set") => Some("aic_env_set_intrinsic"),
        ("env", "remove") => Some("aic_env_remove_intrinsic"),
        ("env", "cwd") => Some("aic_env_cwd_intrinsic"),
        ("env", "set_cwd") => Some("aic_env_set_cwd_intrinsic"),
        ("env", "args") => Some("aic_env_args_intrinsic"),
        ("env", "arg_count") => Some("aic_env_arg_count_intrinsic"),
        ("env", "arg_at") => Some("aic_env_arg_at_intrinsic"),
        ("env", "exit") => Some("aic_env_exit_intrinsic"),
        ("env", "all_vars") => Some("aic_env_all_vars_intrinsic"),
        ("env", "home_dir") => Some("aic_env_home_dir_intrinsic"),
        ("env", "temp_dir") => Some("aic_env_temp_dir_intrinsic"),
        ("env", "os_name") => Some("aic_env_os_name_intrinsic"),
        ("env", "arch") => Some("aic_env_arch_intrinsic"),
        ("map", "new_map") => Some("aic_map_new_intrinsic"),
        ("map", "close_map") => Some("aic_map_close_intrinsic"),
        ("map", "insert") => Some("aic_map_insert_intrinsic"),
        ("map", "get") => Some("aic_map_get_intrinsic"),
        ("map", "contains_key") => Some("aic_map_contains_key_intrinsic"),
        ("map", "remove") => Some("aic_map_remove_intrinsic"),
        ("map", "clear") => Some("aic_map_clear_intrinsic"),
        ("map", "size") => Some("aic_map_size_intrinsic"),
        ("map", "keys") => Some("aic_map_keys_intrinsic"),
        ("map", "values") => Some("aic_map_values_intrinsic"),
        ("map", "entries") => Some("aic_map_entries_intrinsic"),
        ("vec", "new_vec") => Some("aic_vec_new_intrinsic"),
        ("vec", "new_vec_with_capacity") => Some("aic_vec_new_with_capacity_intrinsic"),
        ("vec", "vec_of") => Some("aic_vec_of_intrinsic"),
        ("vec", "get") => Some("aic_vec_get_intrinsic"),
        ("vec", "first") => Some("aic_vec_first_intrinsic"),
        ("vec", "last") => Some("aic_vec_last_intrinsic"),
        ("vec", "push") => Some("aic_vec_push_intrinsic"),
        ("vec", "pop") => Some("aic_vec_pop_intrinsic"),
        ("vec", "set") => Some("aic_vec_set_intrinsic"),
        ("vec", "insert") => Some("aic_vec_insert_intrinsic"),
        ("vec", "remove_at") => Some("aic_vec_remove_at_intrinsic"),
        ("vec", "contains") => Some("aic_vec_contains_intrinsic"),
        ("vec", "index_of") => Some("aic_vec_index_of_intrinsic"),
        ("vec", "reverse") => Some("aic_vec_reverse_intrinsic"),
        ("vec", "slice") => Some("aic_vec_slice_intrinsic"),
        ("vec", "append") => Some("aic_vec_append_intrinsic"),
        ("vec", "clear") => Some("aic_vec_clear_intrinsic"),
        ("vec", "reserve") => Some("aic_vec_reserve_intrinsic"),
        ("vec", "shrink_to_fit") => Some("aic_vec_shrink_to_fit_intrinsic"),
        ("string", "len") => Some("aic_string_len_intrinsic"),
        ("string", "contains") => Some("aic_string_contains_intrinsic"),
        ("string", "starts_with") => Some("aic_string_starts_with_intrinsic"),
        ("string", "ends_with") => Some("aic_string_ends_with_intrinsic"),
        ("string", "index_of") => Some("aic_string_index_of_intrinsic"),
        ("string", "last_index_of") => Some("aic_string_last_index_of_intrinsic"),
        ("string", "substring") => Some("aic_string_substring_intrinsic"),
        ("string", "char_at") => Some("aic_string_char_at_intrinsic"),
        ("string", "split") => Some("aic_string_split_intrinsic"),
        ("string", "split_first") => Some("aic_string_split_first_intrinsic"),
        ("string", "trim") => Some("aic_string_trim_intrinsic"),
        ("string", "trim_start") => Some("aic_string_trim_start_intrinsic"),
        ("string", "trim_end") => Some("aic_string_trim_end_intrinsic"),
        ("string", "to_upper") => Some("aic_string_to_upper_intrinsic"),
        ("string", "to_lower") => Some("aic_string_to_lower_intrinsic"),
        ("string", "replace") => Some("aic_string_replace_intrinsic"),
        ("string", "repeat") => Some("aic_string_repeat_intrinsic"),
        ("string", "parse_int") => Some("aic_string_parse_int_intrinsic"),
        ("string", "parse_float") => Some("aic_string_parse_float_intrinsic"),
        ("string", "int_to_string") => Some("aic_string_int_to_string_intrinsic"),
        ("string", "float_to_string") => Some("aic_string_float_to_string_intrinsic"),
        ("string", "float_to_fixed") => Some("aic_string_float_to_fixed_intrinsic"),
        ("string", "float_to_precision") => Some("aic_string_float_to_precision_intrinsic"),
        ("string", "float_to_exponent") => Some("aic_string_float_to_exponent_intrinsic"),
        ("string", "bool_to_string") => Some("aic_string_bool_to_string_intrinsic"),
        ("string", "join") => Some("aic_string_join_intrinsic"),
        ("string", "format") => Some("aic_string_format_intrinsic"),
        ("char", "is_digit") => Some("aic_char_is_digit_intrinsic"),
        ("char", "is_alpha") => Some("aic_char_is_alpha_intrinsic"),
        ("char", "is_whitespace") => Some("aic_char_is_whitespace_intrinsic"),
        ("char", "char_to_int") => Some("aic_char_to_int_intrinsic"),
        ("char", "int_to_char") => Some("aic_char_int_to_char_intrinsic"),
        ("char", "chars") => Some("aic_char_chars_intrinsic"),
        ("char", "from_chars") => Some("aic_char_from_chars_intrinsic"),
        ("math", "abs") => Some("aic_math_abs_intrinsic"),
        ("math", "abs_float") => Some("aic_math_abs_float_intrinsic"),
        ("math", "min") => Some("aic_math_min_intrinsic"),
        ("math", "max") => Some("aic_math_max_intrinsic"),
        ("math", "pow") => Some("aic_math_pow_intrinsic"),
        ("math", "sqrt") => Some("aic_math_sqrt_intrinsic"),
        ("math", "floor") => Some("aic_math_floor_intrinsic"),
        ("math", "ceil") => Some("aic_math_ceil_intrinsic"),
        ("math", "round") => Some("aic_math_round_intrinsic"),
        ("math", "log") => Some("aic_math_log_intrinsic"),
        ("math", "sin") => Some("aic_math_sin_intrinsic"),
        ("math", "cos") => Some("aic_math_cos_intrinsic"),
        ("math", "tan") => Some("aic_math_tan_intrinsic"),
        ("math", "asin") => Some("aic_math_asin_intrinsic"),
        ("math", "acos") => Some("aic_math_acos_intrinsic"),
        ("math", "atan") => Some("aic_math_atan_intrinsic"),
        ("math", "sinh") => Some("aic_math_sinh_intrinsic"),
        ("math", "cosh") => Some("aic_math_cosh_intrinsic"),
        ("math", "tanh") => Some("aic_math_tanh_intrinsic"),
        ("math", "asinh") => Some("aic_math_asinh_intrinsic"),
        ("math", "acosh") => Some("aic_math_acosh_intrinsic"),
        ("math", "atanh") => Some("aic_math_atanh_intrinsic"),
        ("math", "expm1") => Some("aic_math_expm1_intrinsic"),
        ("math", "log1p") => Some("aic_math_log1p_intrinsic"),
        ("math", "exp") => Some("aic_math_exp_intrinsic"),
        ("math", "log10") => Some("aic_math_log10_intrinsic"),
        ("math", "log2") => Some("aic_math_log2_intrinsic"),
        ("math", "cbrt") => Some("aic_math_cbrt_intrinsic"),
        ("math", "trunc") => Some("aic_math_trunc_intrinsic"),
        ("math", "floor_float") => Some("aic_math_floor_float_intrinsic"),
        ("math", "ceil_float") => Some("aic_math_ceil_float_intrinsic"),
        ("math", "round_float") => Some("aic_math_round_float_intrinsic"),
        ("math", "atan2") => Some("aic_math_atan2_intrinsic"),
        ("math", "hypot") => Some("aic_math_hypot_intrinsic"),
        ("math", "rem") => Some("aic_math_rem_intrinsic"),
        ("math", "min_float") => Some("aic_math_min_float_intrinsic"),
        ("math", "max_float") => Some("aic_math_max_float_intrinsic"),
        ("path", "join") => Some("aic_path_join_intrinsic"),
        ("path", "basename") => Some("aic_path_basename_intrinsic"),
        ("path", "dirname") => Some("aic_path_dirname_intrinsic"),
        ("path", "extension") => Some("aic_path_extension_intrinsic"),
        ("path", "is_abs") => Some("aic_path_is_abs_intrinsic"),
        ("proc", "spawn") => Some("aic_proc_spawn_intrinsic"),
        ("proc", "wait") => Some("aic_proc_wait_intrinsic"),
        ("proc", "kill") => Some("aic_proc_kill_intrinsic"),
        ("proc", "run") => Some("aic_proc_run_intrinsic"),
        ("proc", "pipe") => Some("aic_proc_pipe_intrinsic"),
        ("proc", "run_with") => Some("aic_proc_run_with_intrinsic"),
        ("proc", "is_running") => Some("aic_proc_is_running_intrinsic"),
        ("proc", "current_pid") => Some("aic_proc_current_pid_intrinsic"),
        ("proc", "run_timeout") => Some("aic_proc_run_timeout_intrinsic"),
        ("proc", "pipe_chain") => Some("aic_proc_pipe_chain_intrinsic"),
        ("net", "tcp_listen") => Some("aic_net_tcp_listen_intrinsic"),
        ("net", "tcp_accept") => Some("aic_net_tcp_accept_intrinsic"),
        ("net", "tcp_connect") => Some("aic_net_tcp_connect_intrinsic"),
        ("net", "tcp_send") => Some("aic_net_tcp_send_intrinsic"),
        ("net", "tcp_send_timeout") => Some("aic_net_tcp_send_timeout_intrinsic"),
        ("net", "tcp_recv") => Some("aic_net_tcp_recv_intrinsic"),
        ("net", "tcp_set_nodelay") => Some("aic_net_tcp_set_nodelay_intrinsic"),
        ("net", "tcp_get_nodelay") => Some("aic_net_tcp_get_nodelay_intrinsic"),
        ("net", "tcp_set_keepalive") => Some("aic_net_tcp_set_keepalive_intrinsic"),
        ("net", "tcp_get_keepalive") => Some("aic_net_tcp_get_keepalive_intrinsic"),
        ("net", "tcp_set_keepalive_idle_secs") => {
            Some("aic_net_tcp_set_keepalive_idle_secs_intrinsic")
        }
        ("net", "tcp_get_keepalive_idle_secs") => {
            Some("aic_net_tcp_get_keepalive_idle_secs_intrinsic")
        }
        ("net", "tcp_set_keepalive_interval_secs") => {
            Some("aic_net_tcp_set_keepalive_interval_secs_intrinsic")
        }
        ("net", "tcp_get_keepalive_interval_secs") => {
            Some("aic_net_tcp_get_keepalive_interval_secs_intrinsic")
        }
        ("net", "tcp_set_keepalive_count") => Some("aic_net_tcp_set_keepalive_count_intrinsic"),
        ("net", "tcp_get_keepalive_count") => Some("aic_net_tcp_get_keepalive_count_intrinsic"),
        ("net", "tcp_peer_addr") => Some("aic_net_tcp_peer_addr_intrinsic"),
        ("net", "tcp_shutdown") => Some("aic_net_tcp_shutdown_intrinsic"),
        ("net", "tcp_shutdown_read") => Some("aic_net_tcp_shutdown_read_intrinsic"),
        ("net", "tcp_shutdown_write") => Some("aic_net_tcp_shutdown_write_intrinsic"),
        ("net", "tcp_set_send_buffer_size") => Some("aic_net_tcp_set_send_buffer_size_intrinsic"),
        ("net", "tcp_get_send_buffer_size") => Some("aic_net_tcp_get_send_buffer_size_intrinsic"),
        ("net", "tcp_set_recv_buffer_size") => Some("aic_net_tcp_set_recv_buffer_size_intrinsic"),
        ("net", "tcp_get_recv_buffer_size") => Some("aic_net_tcp_get_recv_buffer_size_intrinsic"),
        ("net", "udp_bind") => Some("aic_net_udp_bind_intrinsic"),
        ("net", "udp_local_addr") => Some("aic_net_udp_local_addr_intrinsic"),
        ("net", "udp_send_to") => Some("aic_net_udp_send_to_intrinsic"),
        ("net", "udp_recv_from") => Some("aic_net_udp_recv_from_intrinsic"),
        ("net", "udp_close") => Some("aic_net_udp_close_intrinsic"),
        ("net", "dns_lookup") => Some("aic_net_dns_lookup_intrinsic"),
        ("net", "dns_lookup_all") => Some("aic_net_dns_lookup_all_intrinsic"),
        ("net", "dns_reverse") => Some("aic_net_dns_reverse_intrinsic"),
        ("net", "async_accept_submit") => Some("aic_net_async_accept_submit_intrinsic"),
        ("net", "async_tcp_send_submit") => Some("aic_net_async_send_submit_intrinsic"),
        ("net", "async_tcp_recv_submit") => Some("aic_net_async_recv_submit_intrinsic"),
        ("net", "async_wait_int") => Some("aic_net_async_wait_int_intrinsic"),
        ("net", "async_wait_string") => Some("aic_net_async_wait_string_intrinsic"),
        ("net", "async_cancel_int") => Some("aic_net_async_cancel_int_intrinsic"),
        ("net", "async_cancel_string") => Some("aic_net_async_cancel_string_intrinsic"),
        ("net", "async_shutdown") => Some("aic_net_async_shutdown_intrinsic"),
        ("net", "async_runtime_pressure") => Some("aic_net_async_pressure_intrinsic"),
        ("tls", "tls_send_timeout") => Some("aic_tls_send_timeout_intrinsic"),
        ("tls", "tls_async_send_submit") => Some("aic_tls_async_send_submit_intrinsic"),
        ("tls", "tls_async_recv_submit") => Some("aic_tls_async_recv_submit_intrinsic"),
        ("tls", "tls_async_wait_int") => Some("aic_tls_async_wait_int_intrinsic"),
        ("tls", "tls_async_wait_string") => Some("aic_tls_async_wait_string_intrinsic"),
        ("tls", "tls_async_cancel_int") => Some("aic_tls_async_cancel_int_intrinsic"),
        ("tls", "tls_async_cancel_string") => Some("aic_tls_async_cancel_string_intrinsic"),
        ("tls", "tls_async_shutdown") => Some("aic_tls_async_shutdown_intrinsic"),
        ("buffer", "new_buffer") => Some("aic_buffer_new_intrinsic"),
        ("buffer", "new_growable_buffer") => Some("aic_buffer_new_growable_intrinsic"),
        ("buffer", "buffer_from_bytes") => Some("aic_buffer_from_bytes_intrinsic"),
        ("buffer", "buffer_to_bytes") => Some("aic_buffer_to_bytes_intrinsic"),
        ("buffer", "buf_position") => Some("aic_buffer_position_intrinsic"),
        ("buffer", "buf_remaining") => Some("aic_buffer_remaining_intrinsic"),
        ("buffer", "buf_seek") => Some("aic_buffer_seek_intrinsic"),
        ("buffer", "buf_reset") => Some("aic_buffer_reset_intrinsic"),
        ("buffer", "buf_close") => Some("aic_buffer_close_intrinsic"),
        ("buffer", "buf_read_u8") => Some("aic_buffer_read_u8_intrinsic"),
        ("buffer", "buf_read_i16_be") => Some("aic_buffer_read_i16_be_intrinsic"),
        ("buffer", "buf_read_u16_be") => Some("aic_buffer_read_u16_be_intrinsic"),
        ("buffer", "buf_read_i32_be") => Some("aic_buffer_read_i32_be_intrinsic"),
        ("buffer", "buf_read_u32_be") => Some("aic_buffer_read_u32_be_intrinsic"),
        ("buffer", "buf_read_i64_be") => Some("aic_buffer_read_i64_be_intrinsic"),
        ("buffer", "buf_read_u64_be") => Some("aic_buffer_read_u64_be_intrinsic"),
        ("buffer", "buf_read_i16_le") => Some("aic_buffer_read_i16_le_intrinsic"),
        ("buffer", "buf_read_u16_le") => Some("aic_buffer_read_u16_le_intrinsic"),
        ("buffer", "buf_read_i32_le") => Some("aic_buffer_read_i32_le_intrinsic"),
        ("buffer", "buf_read_u32_le") => Some("aic_buffer_read_u32_le_intrinsic"),
        ("buffer", "buf_read_i64_le") => Some("aic_buffer_read_i64_le_intrinsic"),
        ("buffer", "buf_read_u64_le") => Some("aic_buffer_read_u64_le_intrinsic"),
        ("buffer", "buf_read_bytes") => Some("aic_buffer_read_bytes_intrinsic"),
        ("buffer", "buf_read_cstring") => Some("aic_buffer_read_cstring_intrinsic"),
        ("buffer", "buf_read_length_prefixed") => Some("aic_buffer_read_length_prefixed_intrinsic"),
        ("buffer", "buf_write_u8") => Some("aic_buffer_write_u8_intrinsic"),
        ("buffer", "buf_write_i16_be") => Some("aic_buffer_write_i16_be_intrinsic"),
        ("buffer", "buf_write_u16_be") => Some("aic_buffer_write_u16_be_intrinsic"),
        ("buffer", "buf_write_i32_be") => Some("aic_buffer_write_i32_be_intrinsic"),
        ("buffer", "buf_write_u32_be") => Some("aic_buffer_write_u32_be_intrinsic"),
        ("buffer", "buf_write_i64_be") => Some("aic_buffer_write_i64_be_intrinsic"),
        ("buffer", "buf_write_u64_be") => Some("aic_buffer_write_u64_be_intrinsic"),
        ("buffer", "buf_write_i16_le") => Some("aic_buffer_write_i16_le_intrinsic"),
        ("buffer", "buf_write_u16_le") => Some("aic_buffer_write_u16_le_intrinsic"),
        ("buffer", "buf_write_i32_le") => Some("aic_buffer_write_i32_le_intrinsic"),
        ("buffer", "buf_write_u32_le") => Some("aic_buffer_write_u32_le_intrinsic"),
        ("buffer", "buf_write_i64_le") => Some("aic_buffer_write_i64_le_intrinsic"),
        ("buffer", "buf_write_u64_le") => Some("aic_buffer_write_u64_le_intrinsic"),
        ("buffer", "buf_write_bytes") => Some("aic_buffer_write_bytes_intrinsic"),
        ("buffer", "buf_write_cstring") => Some("aic_buffer_write_cstring_intrinsic"),
        ("buffer", "buf_write_string_prefixed") => {
            Some("aic_buffer_write_string_prefixed_intrinsic")
        }
        ("buffer", "buf_patch_u16_be") => Some("aic_buffer_patch_u16_be_intrinsic"),
        ("buffer", "buf_patch_u32_be") => Some("aic_buffer_patch_u32_be_intrinsic"),
        ("buffer", "buf_patch_u64_be") => Some("aic_buffer_patch_u64_be_intrinsic"),
        ("buffer", "buf_patch_u16_le") => Some("aic_buffer_patch_u16_le_intrinsic"),
        ("buffer", "buf_patch_u32_le") => Some("aic_buffer_patch_u32_le_intrinsic"),
        ("buffer", "buf_patch_u64_le") => Some("aic_buffer_patch_u64_le_intrinsic"),
        ("crypto", "md5") => Some("aic_crypto_md5_intrinsic"),
        ("crypto", "md5_bytes") => Some("aic_crypto_md5_intrinsic"),
        ("crypto", "sha256") => Some("aic_crypto_sha256_intrinsic"),
        ("crypto", "sha256_raw") => Some("aic_crypto_sha256_raw_intrinsic"),
        ("crypto", "hmac_sha256") => Some("aic_crypto_hmac_sha256_intrinsic"),
        ("crypto", "hmac_sha256_raw") => Some("aic_crypto_hmac_sha256_raw_intrinsic"),
        ("crypto", "pbkdf2_sha256") => Some("aic_crypto_pbkdf2_sha256_intrinsic"),
        ("crypto", "hex_encode") => Some("aic_crypto_hex_encode_intrinsic"),
        ("crypto", "hex_decode") => Some("aic_crypto_hex_decode_intrinsic"),
        ("crypto", "base64_encode") => Some("aic_crypto_base64_encode_intrinsic"),
        ("crypto", "base64_decode") => Some("aic_crypto_base64_decode_intrinsic"),
        ("crypto", "random_bytes") => Some("aic_crypto_random_bytes_intrinsic"),
        ("crypto", "secure_eq") => Some("aic_crypto_secure_eq_intrinsic"),
        ("json", "parse") => Some("aic_json_parse_intrinsic"),
        ("json", "stringify") => Some("aic_json_stringify_intrinsic"),
        ("json", "encode_int") => Some("aic_json_encode_int_intrinsic"),
        ("json", "encode_float") => Some("aic_json_encode_float_intrinsic"),
        ("json", "encode_bool") => Some("aic_json_encode_bool_intrinsic"),
        ("json", "encode_string") => Some("aic_json_encode_string_intrinsic"),
        ("json", "encode_null") => Some("aic_json_encode_null_intrinsic"),
        ("json", "encode") => Some("aic_json_serde_encode_intrinsic"),
        ("json", "decode_int") => Some("aic_json_decode_int_intrinsic"),
        ("json", "decode_float") => Some("aic_json_decode_float_intrinsic"),
        ("json", "decode_bool") => Some("aic_json_decode_bool_intrinsic"),
        ("json", "decode_string") => Some("aic_json_decode_string_intrinsic"),
        ("json", "decode_with") => Some("aic_json_serde_decode_intrinsic"),
        ("json", "schema") => Some("aic_json_serde_schema_intrinsic"),
        ("json", "object_empty") => Some("aic_json_object_empty_intrinsic"),
        ("json", "object_set") => Some("aic_json_object_set_intrinsic"),
        ("json", "object_get") => Some("aic_json_object_get_intrinsic"),
        ("json", "object_keys") => Some("aic_json_object_keys_intrinsic"),
        ("json", "kind") => Some("aic_json_kind_intrinsic"),
        ("regex", "compile_with_flags") => Some("aic_regex_compile_intrinsic"),
        ("regex", "is_match") => Some("aic_regex_is_match_intrinsic"),
        ("regex", "find") => Some("aic_regex_find_intrinsic"),
        ("regex", "captures") => Some("aic_regex_captures_intrinsic"),
        ("regex", "replace") => Some("aic_regex_replace_intrinsic"),
        _ => None,
    }
}

fn coerce_repr(value: &Value, expected: &LType) -> String {
    if value.ty == *expected {
        return value
            .repr
            .clone()
            .unwrap_or_else(|| default_value(expected));
    }
    if float_types_compatible(&value.ty, expected) {
        return value
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&value.ty));
    }
    default_value(expected)
}

fn llvm_float_literal(value: f64) -> String {
    format!("0x{:016X}", value.to_bits())
}

fn integer_width_bits(ty: &LType) -> Option<u32> {
    match ty {
        LType::Int | LType::ISize | LType::USize => Some(64),
        LType::Int8 | LType::UInt8 => Some(8),
        LType::Int16 | LType::UInt16 => Some(16),
        LType::Int32 | LType::UInt32 => Some(32),
        LType::Int64 | LType::UInt64 => Some(64),
        LType::Int128 | LType::UInt128 => Some(128),
        _ => None,
    }
}

fn float_width_bits(ty: &LType) -> Option<u32> {
    match ty {
        LType::Float32 => Some(32),
        LType::Float64 => Some(64),
        _ => None,
    }
}

fn is_float_type(ty: &LType) -> bool {
    float_width_bits(ty).is_some()
}

fn float_types_compatible(lhs: &LType, rhs: &LType) -> bool {
    match (float_width_bits(lhs), float_width_bits(rhs)) {
        (Some(lhs_bits), Some(rhs_bits)) => lhs_bits == rhs_bits,
        _ => false,
    }
}

fn float_common_type(lhs: &LType, rhs: &LType) -> Option<LType> {
    let lhs_bits = float_width_bits(lhs)?;
    let rhs_bits = float_width_bits(rhs)?;
    if lhs_bits != rhs_bits {
        return None;
    }
    Some(if lhs_bits == 32 {
        LType::Float32
    } else {
        LType::Float64
    })
}

fn is_integral_type(ty: &LType) -> bool {
    integer_width_bits(ty).is_some()
}

/// The integer or float type a type name spells, without alias resolution.
fn numeric_primitive_type(repr: &str) -> Option<LType> {
    Some(match repr {
        "Int" => LType::Int,
        "ISize" => LType::ISize,
        "USize" | "UInt" => LType::USize,
        "Int8" => LType::Int8,
        "Int16" => LType::Int16,
        "Int32" => LType::Int32,
        "Int64" => LType::Int64,
        "Int128" => LType::Int128,
        "UInt8" => LType::UInt8,
        "UInt16" => LType::UInt16,
        "UInt32" => LType::UInt32,
        "UInt64" => LType::UInt64,
        "UInt128" => LType::UInt128,
        "Float32" => LType::Float32,
        "Float64" | "Float" => LType::Float64,
        _ => return None,
    })
}

fn is_signed_integer_type(ty: &LType) -> bool {
    matches!(
        ty,
        LType::Int
            | LType::ISize
            | LType::Int8
            | LType::Int16
            | LType::Int32
            | LType::Int64
            | LType::Int128
    )
}

/// A value of integer type `found` converts to `expected` without loss: the
/// type checker's widening rule for values (`UInt8` to `Int`, `Int8` to
/// `Int32`). It applies to a value only, never to a type argument.
fn integer_value_widens_losslessly(expected: &LType, found: &LType) -> bool {
    let (Some(expected_bits), Some(found_bits)) =
        (integer_width_bits(expected), integer_width_bits(found))
    else {
        return false;
    };
    match (
        is_unsigned_integer_type(expected),
        is_unsigned_integer_type(found),
    ) {
        (false, false) | (true, true) => found_bits <= expected_bits,
        (false, true) => expected_bits > found_bits,
        (true, false) => false,
    }
}

fn is_unsigned_integer_type(ty: &LType) -> bool {
    matches!(
        ty,
        LType::USize
            | LType::UInt8
            | LType::UInt16
            | LType::UInt32
            | LType::UInt64
            | LType::UInt128
    )
}

fn integral_type_for_width(bits: u32, unsigned: bool) -> Option<LType> {
    match (bits, unsigned) {
        (8, true) => Some(LType::UInt8),
        (16, true) => Some(LType::UInt16),
        (32, true) => Some(LType::UInt32),
        (64, true) => Some(LType::UInt64),
        (128, true) => Some(LType::UInt128),
        (8, false) => Some(LType::Int8),
        (16, false) => Some(LType::Int16),
        (32, false) => Some(LType::Int32),
        (64, false) => Some(LType::Int),
        (128, false) => Some(LType::Int128),
        _ => None,
    }
}

fn comparison_integral_common_type(lhs: &LType, rhs: &LType) -> Option<LType> {
    let lhs_bits = integer_width_bits(lhs)?;
    let rhs_bits = integer_width_bits(rhs)?;
    let lhs_unsigned = is_unsigned_integer_type(lhs);
    let rhs_unsigned = is_unsigned_integer_type(rhs);
    if lhs_unsigned == rhs_unsigned {
        return integral_type_for_width(lhs_bits.max(rhs_bits), lhs_unsigned);
    }

    if !lhs_unsigned && lhs_bits > rhs_bits {
        return Some(lhs.clone());
    }
    if !rhs_unsigned && rhs_bits > lhs_bits {
        return Some(rhs.clone());
    }

    integral_type_for_width(lhs_bits.max(rhs_bits), true)
}

fn llvm_type(ty: &LType) -> String {
    match ty {
        LType::Int | LType::ISize | LType::USize => "i64".to_string(),
        LType::Int8 | LType::UInt8 => "i8".to_string(),
        LType::Int16 | LType::UInt16 => "i16".to_string(),
        LType::Int32 | LType::UInt32 => "i32".to_string(),
        LType::Int64 | LType::UInt64 => "i64".to_string(),
        LType::Int128 | LType::UInt128 => "i128".to_string(),
        LType::Float32 => "float".to_string(),
        LType::Float64 => "double".to_string(),
        LType::Bool => "i1".to_string(),
        LType::Char => "i32".to_string(),
        LType::Unit => "void".to_string(),
        LType::String => "{ i8*, i64, i64 }".to_string(),
        LType::Fn(_) => "{ i8*, i8* }".to_string(),
        LType::DynTrait(_) => "{ i8*, i8* }".to_string(),
        LType::Async(_) => "{ i8*, i8*, i8* }".to_string(),
        LType::Ref { target, .. } => format!("{}*", llvm_slot_type(target)),
        LType::Struct(layout) => layout.llvm.get_or_make(|| {
            let mut fields = layout
                .fields
                .iter()
                .map(|field| llvm_slot_type(&field.ty))
                .collect::<Vec<_>>();
            if layout.drop_flag {
                fields.push(generator_memory::DROP_FLAG_TYPE.to_string());
            }
            if fields.is_empty() {
                // Every value has a size. The runtime does nothing with a `Vec`
                // whose elements have none, so it would always be empty.
                fields.push(llvm_slot_type(&LType::Unit));
            }
            type_names::name_for(format!("{{ {} }}", fields.join(", ")))
        }),
        LType::Enum(layout) => layout.llvm.get_or_make(|| {
            let payloads = layout.variants.iter().map(|variant| &variant.payload);
            enum_layout::name_for(&enum_layout::Variants {
                address: payloads
                    .clone()
                    .flatten()
                    .find_map(address_in)
                    .filter(|path| {
                        // The answers of lists, maps and iterators get their variant at run
                        // time, together with a payload. An address in a part of the payload
                        // needs a constant, see `with_number`.
                        path.len() == 1 || base_type_name(&layout.repr) != "Option"
                    }),
                payloads: payloads
                    .map(|payload| match payload {
                        None => enum_layout::Payload::None,
                        Some(LType::Unit) => enum_layout::Payload::Unit,
                        Some(payload) => enum_layout::Payload::Value(llvm_type(payload)),
                    })
                    .collect(),
                drop_flag: (layout.drop_flag).then_some(generator_memory::DROP_FLAG_TYPE),
            })
        }),
    }
}

/// The path to the first part of a value of type `ty` with an address that is never zero.
/// Only an empty place has a zero there.
fn address_in(ty: &LType) -> Option<Vec<usize>> {
    match ty {
        LType::Fn(_) => Some(vec![generator_memory::FN_VALUE_CODE_INDEX]),
        LType::DynTrait(_) => Some(vec![generator_memory::DYN_VALUE_METHODS_INDEX]),
        LType::Struct(_) if generator_box::is_box_type(ty) => Some(vec![0]),
        LType::Struct(layout) => {
            let mut fields = layout.fields.iter().enumerate();
            fields.find_map(|(index, field)| {
                let rest = address_in(&field.ty)?;
                Some([&[index], &rest[..]].concat())
            })
        }
        _ => None,
    }
}

/// The LLVM type of a slot that holds a value of `ty`: a local, a
/// parameter, a call argument, a struct field, a tuple element or an enum
/// payload. LLVM allows `void` only as a function result, so a `()` slot is
/// an `i8` that always holds 0; a function that returns `()` still returns
/// `void`, and a `()` value itself has no register (`Value::repr` is `None`).
fn llvm_slot_type(ty: &LType) -> String {
    if *ty == LType::Unit {
        "i8".to_string()
    } else {
        llvm_type(ty)
    }
}

/// The constant a slot of type `ty` holds before anything is stored in it
/// (`0` for a `()` slot).
fn slot_default_value(ty: &LType) -> String {
    if *ty == LType::Unit {
        "0".to_string()
    } else {
        default_value(ty)
    }
}

/// The operand that stores `value` in a slot of type `ty`. A `()` value has
/// no register, so its slot always receives `0`.
fn slot_repr(value: &Value, ty: &LType) -> String {
    if *ty == LType::Unit {
        "0".to_string()
    } else {
        value.repr.clone().unwrap_or_else(|| default_value(ty))
    }
}

/// `<type> <operand>` for passing `value` where a slot of type `ty` is
/// expected (a call argument).
fn slot_operand(value: &Value, ty: &LType) -> String {
    format!("{} {}", llvm_slot_type(ty), slot_repr(value, ty))
}

fn default_value(ty: &LType) -> String {
    match ty {
        LType::Int | LType::ISize | LType::USize => "0".to_string(),
        LType::Int8
        | LType::Int16
        | LType::Int32
        | LType::Int64
        | LType::Int128
        | LType::UInt8
        | LType::UInt16
        | LType::UInt32
        | LType::UInt64
        | LType::UInt128 => "0".to_string(),
        LType::Float32 => "0.0".to_string(),
        LType::Float64 => llvm_float_literal(0.0_f64),
        LType::Bool => "0".to_string(),
        LType::Char => "0".to_string(),
        LType::Unit => String::new(),
        LType::String => "{ i8* null, i64 0, i64 0 }".to_string(),
        LType::Fn(_) => "{ i8* null, i8* null }".to_string(),
        LType::DynTrait(_) => "{ i8* null, i8* null }".to_string(),
        LType::Async(_) => "{ i8* null, i8* null, i8* null }".to_string(),
        LType::Ref { .. } => "null".to_string(),
        LType::Struct(_) | LType::Enum(_) => "zeroinitializer".to_string(),
    }
}

fn resource_drop_action_for_type(ty: &LType) -> Option<ResourceDropAction> {
    let LType::Struct(layout) = ty else {
        return None;
    };
    let base = base_type_name(&layout.repr);
    let short = base.rsplit('.').next().unwrap_or(base);
    match short {
        "FileHandle" => Some(ResourceDropAction::FsFileClose),
        "Map" => Some(ResourceDropAction::MapClose),
        "Set" => Some(ResourceDropAction::SetCloseInnerMap),
        "TcpListener" | "TcpStream" => Some(ResourceDropAction::NetTcpClose),
        "UdpSocket" => Some(ResourceDropAction::NetUdpClose),
        "ProcHandle" => Some(ResourceDropAction::ProcClose),
        "TlsStream" => Some(ResourceDropAction::NetTlsClose),
        "TlsServer" => Some(ResourceDropAction::NetTlsServerClose),
        "Secret" => Some(ResourceDropAction::SecretErase),
        "AsyncReadySet" => Some(ResourceDropAction::NetAsyncSetClose),
        "ByteBuffer" => Some(ResourceDropAction::BufferClose),
        "IntMutex" => Some(ResourceDropAction::ConcurrencyCloseMutex),
        "IntRwLock" => Some(ResourceDropAction::ConcurrencyCloseRwLock),
        "Arc" => Some(ResourceDropAction::ConcurrencyArcRelease),
        _ => None,
    }
}

fn resource_drop_runtime_fn(action: ResourceDropAction) -> &'static str {
    match action {
        ResourceDropAction::FsFileClose => "aic_rt_fs_file_close",
        ResourceDropAction::MapClose | ResourceDropAction::SetCloseInnerMap => "aic_rt_map_close",
        ResourceDropAction::NetTcpClose => "aic_rt_net_tcp_close",
        ResourceDropAction::NetUdpClose => "aic_rt_net_udp_close",
        ResourceDropAction::NetTlsClose => "aic_rt_tls_close",
        ResourceDropAction::NetTlsServerClose => "aic_rt_tls_server_close",
        ResourceDropAction::SecretErase => "aic_rt_secret_close",
        ResourceDropAction::NetAsyncSetClose => "aic_rt_net_async_set_close",
        ResourceDropAction::ProcClose => "aic_rt_proc_close",
        ResourceDropAction::BufferClose => "aic_rt_buffer_close",
        ResourceDropAction::ConcurrencyCloseMutex => "aic_rt_conc_mutex_close",
        ResourceDropAction::ConcurrencyCloseRwLock => "aic_rt_conc_rwlock_close",
        ResourceDropAction::ConcurrencyArcRelease => "aic_rt_conc_arc_release",
    }
}

fn render_type(ty: &LType) -> String {
    match ty {
        LType::Int => "Int".to_string(),
        LType::ISize => "ISize".to_string(),
        LType::USize => "USize".to_string(),
        LType::Int8 => "Int8".to_string(),
        LType::Int16 => "Int16".to_string(),
        LType::Int32 => "Int32".to_string(),
        LType::Int64 => "Int64".to_string(),
        LType::Int128 => "Int128".to_string(),
        LType::UInt8 => "UInt8".to_string(),
        LType::UInt16 => "UInt16".to_string(),
        LType::UInt32 => "UInt32".to_string(),
        LType::UInt64 => "UInt64".to_string(),
        LType::UInt128 => "UInt128".to_string(),
        LType::Float32 => "Float32".to_string(),
        LType::Float64 => "Float64".to_string(),
        LType::Bool => "Bool".to_string(),
        LType::Char => "Char".to_string(),
        LType::Unit => "()".to_string(),
        LType::String => "String".to_string(),
        LType::Fn(repr) => repr.clone(),
        LType::DynTrait(trait_name) => format!("dyn {}", trait_name),
        LType::Struct(layout) => layout.repr.clone(),
        LType::Enum(layout) => layout.repr.clone(),
        LType::Async(inner) => format!("Async[{}]", render_type(inner)),
        LType::Ref { is_mutable, target } => {
            let name = if *is_mutable { "RefMut" } else { "Ref" };
            format!("{name}[{}]", render_type(target))
        }
    }
}

fn render_applied_type(base: &str, args: &[LType]) -> String {
    let parts = args.iter().map(render_type).collect::<Vec<_>>();
    render_applied_type_from_parts(base, &parts)
}

fn render_applied_type_from_parts(base: &str, args: &[String]) -> String {
    if args.is_empty() {
        base.to_string()
    } else {
        format!("{base}[{}]", args.join(", "))
    }
}

fn dyn_wrapper_function_type(method: &DynTraitMethodInfo) -> String {
    let mut params = vec!["i8*".to_string()];
    params.extend(method.params.iter().map(llvm_slot_type));
    format!("{} ({})", llvm_type(&method.ret), params.join(", "))
}

fn type_uses_self_repr(ty: &str) -> bool {
    if ty.trim() == "Self" {
        return true;
    }
    extract_generic_args(ty)
        .map(|args| args.iter().any(|arg| type_uses_self_repr(arg)))
        .unwrap_or(false)
}

fn method_base_name(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

fn infer_generic_bindings(
    expected: &str,
    found: &str,
    generic_params: &[String],
    bindings: &mut BTreeMap<String, String>,
) -> bool {
    let expected = expected.trim();
    let found = found.trim();
    if generic_params.iter().any(|g| g == expected) {
        if let Some(existing) = bindings.get(expected) {
            return existing == found;
        }
        bindings.insert(expected.to_string(), found.to_string());
        return true;
    }

    if projection::is_projection(expected) {
        // `I::Item` does not say what `I` is.
        return true;
    }

    let expected_args = extract_generic_args(expected).unwrap_or_default();
    let found_args = extract_generic_args(found).unwrap_or_default();
    if expected_args.is_empty() || found_args.is_empty() {
        return expected == found;
    }
    if base_type_name(expected) != base_type_name(found) || expected_args.len() != found_args.len()
    {
        return false;
    }
    for (exp, got) in expected_args.iter().zip(found_args.iter()) {
        if !infer_generic_bindings(exp, got, generic_params, bindings) {
            return false;
        }
    }
    true
}

fn substitute_type_vars(ty: &str, bindings: &BTreeMap<String, String>) -> String {
    let ty = ty.trim();
    if let Some(bound) = bindings.get(ty) {
        return bound.clone();
    }

    let Some(args) = extract_generic_args(ty) else {
        return ty.to_string();
    };
    let base = base_type_name(ty);
    let mapped = args
        .iter()
        .map(|arg| substitute_type_vars(arg, bindings))
        .collect::<Vec<_>>();
    render_applied_type_from_parts(base, &mapped)
}

fn base_type_name(ty: &str) -> &str {
    let ty = ty.trim();
    match ty.find('[') {
        Some(idx) => ty[..idx].trim(),
        None => ty,
    }
}

fn extract_generic_args(ty: &str) -> Option<Vec<String>> {
    let ty = ty.trim();
    let start = ty.find('[')?;
    let end = ty.rfind(']')?;
    if end <= start {
        return None;
    }
    if !ty[end + 1..].trim().is_empty() {
        return None;
    }
    Some(split_top_level(&ty[start + 1..end]))
}

fn split_top_level(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(text[start..idx].trim().to_string());
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = text[start..].trim();
    if !tail.is_empty() {
        parts.push(tail.to_string());
    }
    parts
}

/// Whether a slot of the type `ty` takes the constant `value`, after the conversion of a
/// number.
fn const_fits_slot(value: &ConstValue, ty: &LType) -> bool {
    match value {
        ConstValue::Int { .. } => is_integral_type(ty),
        ConstValue::Float { .. } => is_float_type(ty),
        ConstValue::Bool(_) => *ty == LType::Bool,
        ConstValue::Char(_) => *ty == LType::Char,
        ConstValue::Unit => *ty == LType::Unit,
        ConstValue::String(_) => *ty == LType::String,
        ConstValue::Struct(fields) => {
            matches!(ty, LType::Struct(layout) if layout.fields.len() == fields.len())
        }
        ConstValue::List(_) => generator_traits::is_named(ty, "Vec"),
    }
}

fn const_num_kind_of(ty: &LType) -> Option<const_eval::NumKind> {
    const_eval::NumKind::from_type_name(&render_type(ty))
}

fn mangle(name: &str) -> String {
    let mut out = String::from("aic_");
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else if crate::type_names::is_marker(c) {
            out.push('$');
        } else {
            out.push('_');
        }
    }
    out
}

fn escape_llvm_string(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'\\' => out.push_str("\\5C"),
            b'"' => out.push_str("\\22"),
            b'\n' => out.push_str("\\0A"),
            b'\t' => out.push_str("\\09"),
            32..=126 => out.push(byte as char),
            _ => out.push_str(&format!("\\{:02X}", byte)),
        }
    }
    out
}

fn escape_c_string_bytes(text: &str) -> (String, usize) {
    let mut out = String::new();
    let mut len = 0usize;
    for b in text.bytes() {
        len += 1;
        match b {
            b'\\' => out.push_str("\\5C"),
            b'"' => out.push_str("\\22"),
            b'\n' => out.push_str("\\0A"),
            b'\t' => out.push_str("\\09"),
            32..=126 => out.push(b as char),
            _ => out.push_str(&format!("\\{:02X}", b)),
        }
    }
    out.push_str("\\00");
    len += 1;
    (out, len)
}

fn json_escape_string(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04X}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod fixed_width_type_tests {
    use crate::{contracts::lower_runtime_asserts, ir_builder::build, parser::parse};

    use super::emit_llvm;

    #[test]
    fn fixed_width_primitives_preserve_llvm_widths() {
        let src = r#"
fn consume_i8(x: Int8) -> Int { x }
fn consume_u16(x: UInt16) -> Int { x }
fn consume_i32(x: Int32) -> Int { x }
fn consume_u64(x: UInt64) -> Int { x }

fn main() -> Int {
    let a: Int8 = 1;
    let b: UInt16 = 2;
    let c: Int32 = 3;
    let d: UInt64 = 4;
    consume_i8(a) + consume_u16(b) + consume_i32(c) + consume_u64(d)
}
"#;
        let (program, parse_diags) = parse(src, "fixed_width_codegen.liy");
        assert!(parse_diags.is_empty(), "parse diagnostics={parse_diags:#?}");

        let ir = build(&program.expect("program"));
        let lowered = lower_runtime_asserts(&ir);
        match emit_llvm(&lowered, "fixed_width_codegen.liy") {
            Ok(output) => {
                assert!(output.llvm_ir.contains("define internal i64 @aic_main()"));
                assert!(output
                    .llvm_ir
                    .contains("define internal i64 @aic_consume_i8(i8"));
                assert!(output
                    .llvm_ir
                    .contains("define internal i64 @aic_consume_u16(i16"));
                assert!(output
                    .llvm_ir
                    .contains("define internal i64 @aic_consume_i32(i32"));
                assert!(output
                    .llvm_ir
                    .contains("define internal i64 @aic_consume_u64(i64"));
            }
            Err(diags) => panic!("codegen diagnostics={diags:#?}"),
        }
    }

    #[test]
    fn size_integer_primitives_lower_deterministically_and_uint_aliases_usize() {
        let src = r#"
fn keep_isize(x: ISize) -> ISize { x }
fn keep_usize(x: USize) -> USize { x }
fn keep_uint(x: UInt) -> UInt { x }

fn main() -> Int {
    let signed: ISize = -5;
    let unsigned: USize = 7u64;
    let alias_value: UInt = unsigned;
    let _a = keep_isize(signed);
    let _b = keep_usize(unsigned);
    let _c = keep_uint(alias_value);
    0
}
"#;
        let (program, parse_diags) = parse(src, "size_integer_codegen.liy");
        assert!(parse_diags.is_empty(), "parse diagnostics={parse_diags:#?}");

        let ir = build(&program.expect("program"));
        let lowered = lower_runtime_asserts(&ir);
        match emit_llvm(&lowered, "size_integer_codegen.liy") {
            Ok(output) => {
                assert!(output.llvm_ir.contains("define internal i64 @aic_main()"));
                assert!(output
                    .llvm_ir
                    .contains("define internal i64 @aic_keep_isize(i64"));
                assert!(output
                    .llvm_ir
                    .contains("define internal i64 @aic_keep_usize(i64"));
                assert!(output
                    .llvm_ir
                    .contains("define internal i64 @aic_keep_uint(i64"));
            }
            Err(diags) => panic!("codegen diagnostics={diags:#?}"),
        }
    }
}
