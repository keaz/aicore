//! The tables that the compiler in Liyana shares with this one, as JSON (`#664`).
//!
//! The hidden command `liyana port-tables` prints them, and `scripts/port/tables.py` writes
//! Liyana source from them. So nobody writes a table a second time. The section "The Tables"
//! of `docs/selfhost/port-plan.md` says what each one is.

use anyhow::Context;
use serde_json::{json, Value};

use crate::codegen::runtime_declarations::IN_EACH_MODULE;
use crate::codegen::{builtin_intrinsic_lowerings, intrinsic_binding_expectations};
use crate::core_traits::CoreTrait;
use crate::cost::contracts::CONTRACTS;
use crate::diagnostic_catalog::catalog_row;
use crate::diagnostic_codes::REGISTERED_DIAGNOSTIC_CODES;
use crate::effects::KNOWN_EFFECTS;
use crate::lexer::KEYWORDS;
use crate::panic_setting;
use crate::std_names::{constructor_of, words_for_modules, TYPES};
use crate::std_policy::{
    Successor, DEPRECATED_APIS, REMOVED_FIELDS, REMOVED_ITEMS, REMOVED_MODULES,
};

/// The form of the JSON. `scripts/port/tables.py` reads only this version.
const VERSION: u32 = 1;

pub fn tables() -> anyhow::Result<Value> {
    Ok(json!({
        "version": VERSION,
        "compiler_version": env!("CARGO_PKG_VERSION"),
        "keywords": keywords(),
        "diagnostic_codes": diagnostic_codes()?,
        "runtime_intrinsics": runtime_intrinsics(),
        "lowered_intrinsics": builtin_intrinsic_lowerings(),
        "runtime_declarations": IN_EACH_MODULE.lines().collect::<Vec<_>>(),
        "deprecated_apis": deprecated_apis(),
        "removed_modules": removed_modules(),
        "removed_items": removed_items(),
        "removed_fields": removed_fields(),
        "std_constructors": std_constructors(),
        "foreign_types": foreign_types(),
        "core_traits": CoreTrait::ALL.map(CoreTrait::name),
        "promises": CONTRACTS.iter().map(|it| it.attribute).collect::<Vec<_>>(),
        "panic_kinds": panic_setting::kinds().collect::<Vec<_>>(),
        "known_effects": KNOWN_EFFECTS,
    }))
}

fn keywords() -> Vec<Value> {
    let keywords = KEYWORDS.iter();
    keywords
        .map(|(word, token)| json!({ "word": word, "token": token }))
        .collect()
}

fn diagnostic_codes() -> anyhow::Result<Vec<Value>> {
    let codes = REGISTERED_DIAGNOSTIC_CODES.iter();
    codes
        .map(|code| {
            let row = catalog_row(code)
                .with_context(|| format!("docs/errors/catalog.md has no row for {code}"))?;
            Ok(json!({
                "code": code,
                "mode": row.mode,
                "description": row.description,
                "trigger": row.trigger,
                "fix": row.fix,
            }))
        })
        .collect()
}

fn runtime_intrinsics() -> Vec<Value> {
    let bindings = intrinsic_binding_expectations().iter();
    bindings
        .map(|binding| {
            let signatures = binding.signatures.iter();
            let signatures: Vec<_> = signatures
                .map(|it| json!({ "params": it.params, "result": it.ret }))
                .collect();
            json!({
                "name": binding.intrinsic,
                "runtime_function": binding.runtime_symbol,
                "signatures": signatures,
            })
        })
        .collect()
}

fn deprecated_apis() -> Vec<Value> {
    let apis = DEPRECATED_APIS.iter();
    apis.map(|api| {
        json!({
            "module": api.module,
            "symbol": api.symbol,
            "replacement": api.replacement,
            "since": api.since,
            "note": api.note,
        })
    })
    .collect()
}

fn removed_modules() -> Vec<Value> {
    let modules = REMOVED_MODULES.iter();
    modules
        .map(|(name, successor)| {
            let successor = match successor {
                Successor::Package { address, module } => {
                    json!({ "address": address, "module": module })
                }
                Successor::Advice(text) => json!({ "advice": text }),
            };
            json!({ "module": name, "successor": successor })
        })
        .collect()
}

fn removed_items() -> Vec<Value> {
    let rows = REMOVED_ITEMS.iter();
    rows.map(|(module, names, help)| json!({ "module": module, "names": names, "help": help }))
        .collect()
}

fn removed_fields() -> Vec<Value> {
    let rows = REMOVED_FIELDS.iter();
    rows.map(|(module, ty, fields, help)| {
        json!({ "module": module, "type": ty, "fields": fields, "help": help })
    })
    .collect()
}

/// Each word after `new` that means a type of `std`, with the function that makes a value.
fn std_constructors() -> Vec<Value> {
    let words = words_for_modules().into_iter();
    words
        .filter_map(|word| Some(json!({ "word": word, "function": constructor_of(word)? })))
        .collect()
}

fn foreign_types() -> Vec<Value> {
    let rows = TYPES.iter();
    rows.map(|(name, words)| json!({ "name": name, "words": words }))
        .collect()
}
