#!/usr/bin/env python3
"""Liyana source for the tables and the nodes that both compilers share (#664, #669).

    tables.py write --liyana PATH   write the files (`make port-tables`)
    tables.py check --liyana PATH   are they what the Rust compiler has? (`make port-tables-check`)

The hidden command `liyana port-tables` prints the tables of the Rust compiler as JSON
(`src/port_tables.rs`), for `compiler/aicc/libs/tables/`. `nodes.py` reads the nodes of the syntax
tree in `src/ast.rs`, for `compiler/aicc/libs/ast/`. `docs/selfhost/port-plan.md` says more.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import tempfile
from collections.abc import Callable, Iterable
from pathlib import Path
from typing import Any

import corpus as corpora
import nodes
from corpus import ROOT, Unusable
from liyana_names import is_source

PACKAGE = Path("compiler/aicc/libs/tables")
VERSION = 1
HEADER = "// `make port-tables` writes this file from a table of the Rust compiler. Do not edit.\n"
# The names in `compiler/aicc/`, which are the ones from before.
ENDING, MANIFEST_NAME = ".aic", "aic.toml"
MANIFEST = f"""# `make port-tables` writes this package. Do not edit it.
[package]
name = "tables"
version = "0.1.0"
main = "src/keywords{ENDING}"
"""
ESCAPES = {"\\": "\\\\", '"': '\\"', "\n": "\\n", "\t": "\\t", "\r": "\\r"}

Value = Callable[[Any], str]


def text(value: str) -> str:
    """A text as a literal. The formatter decides nothing in it, so it is one line."""
    escaped = "".join(ESCAPES.get(it, it) for it in value)
    if not escaped.isprintable():
        raise Unusable(f"no literal of Liyana for a control character in {value!r}")
    return f'"{escaped}"'


def items(values: Iterable[str]) -> str:
    return f"[{', '.join(values)}]"


def texts(values: list[str]) -> str:
    return items(map(text, values))


def struct(name: str, fields: dict[str, Value]) -> Value:
    """A literal of the struct. The fields have the names of the JSON."""

    def literal(value: dict[str, Any]) -> str:
        if value.keys() != fields.keys():
            raise Unusable(f"`{name}` has the fields {sorted(fields)}, and not {sorted(value)}")
        return f"{name} {{ {', '.join(f'{it}: {fields[it](value[it])}' for it in fields)} }}"

    return literal


def successor(value: dict[str, str]) -> str:
    if value.keys() == {"advice"}:
        return f"Advice({text(value['advice'])})"
    return f"Package({text(value['address'])}, {text(value['module'])})"


def list_of(tables: dict[str, Any], name: str, ty: str, value: Value, about: str) -> str:
    """A function with the table. Each call makes a new list, so its user calls it once."""
    rows = "".join(f"{value(it)},\n" for it in tables[name])
    return f"/// {about}\npub fn {name}() -> Vec[{ty}] {{\n[\n{rows}]\n}}\n"


def sources(tables: dict[str, Any]) -> dict[str, str]:
    """The files of the package, before the formatter."""
    keyword = struct("Keyword", {"word": text, "token": text})
    code = struct(
        "DiagnosticCode",
        {"code": text, "mode": text, "description": text, "trigger": text, "fix": text},
    )
    signature = struct("Signature", {"params": texts, "result": text})
    intrinsic = struct(
        "RuntimeIntrinsic",
        {
            "name": text,
            "runtime_function": text,
            "signatures": lambda values: items(map(signature, values)),
        },
    )
    deprecated = struct(
        "DeprecatedApi",
        {"module_name": text, "symbol": text, "replacement": text, "since": text, "note": text},
    )
    module = struct("RemovedModule", {"module_name": text, "successor": successor})
    item = struct("RemovedItems", {"module_name": text, "names": texts, "help": text})
    field = struct(
        "RemovedFields", {"module_name": text, "type_name": text, "fields": texts, "help": text}
    )
    # `module` and `type` are keywords of Liyana.
    names = {"module": "module_name", "type": "type_name"}
    policy = {
        name: [{names.get(key, key): value for key, value in row.items()} for row in tables[name]]
        for name in ("deprecated_apis", "removed_modules", "removed_items", "removed_fields")
    }
    constructor = struct("StdConstructor", {"word": text, "function": text})
    foreign_type = struct("ForeignType", {"name": text, "words": texts})
    version = text(tables["compiler_version"])
    return {
        "version": f"""
/// The version of the compiler, as in `Cargo.toml`.
const COMPILER_VERSION: String = {version};
""",
        "keywords": """
/// A word that is no name, and the name of its token.
pub struct Keyword { pub word: String, pub token: String }

"""
        + list_of(tables, "keywords", "Keyword", keyword, "Each keyword of the language."),
        "diagnostic_codes": """
/// A row of `docs/errors/catalog.md`. For the modes `check`, `warn-unused` and `build`,
/// `trigger` and `fix` are programs between two backticks. For the others they are prose.
pub struct DiagnosticCode {
    pub code: String, pub mode: String, pub description: String, pub trigger: String,
    pub fix: String,
}

"""
        + list_of(
            tables, "diagnostic_codes", "DiagnosticCode", code, "Each registered code, in order."
        ),
        "intrinsics": """
/// The types that `std` declares for an intrinsic function.
pub struct Signature { pub params: Vec[String], pub result: String }

/// An intrinsic function of `std` that is one call of a function of the C runtime.
pub struct RuntimeIntrinsic {
    pub name: String, pub runtime_function: String, pub signatures: Vec[Signature],
}

"""
        + list_of(
            tables,
            "runtime_intrinsics",
            "RuntimeIntrinsic",
            intrinsic,
            "The intrinsic functions that call one function of the runtime.",
        )
        + "\n"
        + list_of(
            tables,
            "lowered_intrinsics",
            "String",
            text,
            "The intrinsic functions that have code of their own in the code generator, sorted.",
        ),
        "runtime_declarations": "\n"
        + list_of(
            tables,
            "runtime_declarations",
            "String",
            text,
            "The lines that declare functions of the runtime in each LLVM module, in order.",
        ),
        "std_policy": """
/// A function of `std` that a program must not use any more.
pub struct DeprecatedApi {
    pub module_name: String, pub symbol: String, pub replacement: String,
    /// The first version of the compiler that warns about it.
    pub since: String,
    pub note: String,
}

/// What a program uses in place of a module that left `std`.
pub enum Successor {
    /// A package: its address, and the module of it that a program imports.
    Package(String, String),
    /// No package has it. The text says what a program does now.
    Advice(String),
}

pub struct RemovedModule { pub module_name: String, pub successor: Successor }

/// Functions and types that left a module of `std`, and the help for a use of one.
pub struct RemovedItems { pub module_name: String, pub names: Vec[String], pub help: String }

/// Fields that left a type of `std`, and the help for a use of one.
pub struct RemovedFields {
    pub module_name: String, pub type_name: String, pub fields: Vec[String], pub help: String,
}

"""
        + "\n".join(
            [
                list_of(policy, "deprecated_apis", "DeprecatedApi", deprecated, "For `E6001`."),
                list_of(policy, "removed_modules", "RemovedModule", module, "For `E2100`."),
                list_of(policy, "removed_items", "RemovedItems", item, "For the help of a name."),
                list_of(policy, "removed_fields", "RemovedFields", field, "The same for a field."),
            ]
        ),
        "foreign_names": """
/// A word of another language, or the name of a module of `std`, and the function that makes
/// such a value: `map.new_map` for `HashMap`.
pub struct StdConstructor { pub word: String, pub function: String }

/// A type, and its names in other languages.
pub struct ForeignType { pub name: String, pub words: Vec[String] }

"""
        + "\n".join(
            [
                list_of(tables, "std_constructors", "StdConstructor", constructor, "For `new X()`."),
                list_of(tables, "foreign_types", "ForeignType", foreign_type, "For `int x = 1;`."),
            ]
        ),
        "words": "\n"
        + "\n".join(
            [
                list_of(tables, "core_traits", "String", text, "The traits of `#[derive(..)]`."),
                list_of(
                    tables,
                    "promises",
                    "String",
                    text,
                    "The attributes that promise what a function never does.",
                ),
                list_of(tables, "panic_kinds", "String", text, "The kinds of `#[may_panic(..)]`."),
                list_of(tables, "known_effects", "String", text, "The effects of the language."),
            ]
        ),
    }


def run(aic: str, *arguments: str) -> str:
    done = subprocess.run([aic, *arguments], capture_output=True, text=True, encoding="utf-8")
    if done.returncode:
        raise Unusable(f"`liyana {' '.join(arguments)}`:\n{done.stdout}{done.stderr}".rstrip())
    return done.stdout


def formatted(aic: str, folder: Path, name: str, source: str) -> str:
    path = folder / f"{name}{ENDING}"
    corpora.write(path, source)
    run(aic, "fmt", str(path))
    return path.read_text(encoding="utf-8")


def files_of(aic: str, root: Path) -> dict[Path, str]:
    """Each generated file with its text."""
    tables = json.loads(run(aic, "port-tables"))
    if tables["version"] != VERSION:
        raise Unusable(f"this tool reads version {VERSION} of the tables, not {tables['version']}")
    source = (root / nodes.SOURCE).read_text(encoding="utf-8")
    keywords = {it["word"] for it in tables["keywords"]}
    made = {PACKAGE / MANIFEST_NAME: MANIFEST}
    with tempfile.TemporaryDirectory() as name_of_folder:
        folder = Path(name_of_folder)
        for name, text_of_file in sources(tables).items():
            imports = "import std.vec;\n" if "Vec[" in text_of_file else ""
            text_of_file = f"{HEADER}module tables.{name};\n\n{imports}{text_of_file}"
            made[PACKAGE / f"src/{name}{ENDING}"] = formatted(aic, folder, name, text_of_file)
        for name, text_of_file in nodes.sources(source, keywords).items():
            made[nodes.PACKAGE / f"src/{name}{ENDING}"] = formatted(aic, folder, name, text_of_file)
    return made


def there(root: Path) -> dict[Path, str]:
    """All files of the package with the tables, and those of the nodes that a tool wrote."""
    paths = [it for it in (root / PACKAGE).rglob("*") if is_source(it) or it.suffix == ".toml"]
    found = {it.relative_to(root): it.read_text(encoding="utf-8") for it in paths}
    for path in filter(is_source, (root / nodes.PACKAGE).rglob("*")):
        content = path.read_text(encoding="utf-8")
        if content.startswith(nodes.HEADER):
            found[path.relative_to(root)] = content
    return found


def write(root: Path, files: dict[Path, str]) -> None:
    for name in there(root).keys() - files.keys():
        (root / name).unlink()
    for name, content in files.items():
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        corpora.write(root / name, content)


def check(root: Path, files: dict[Path, str], aic: str) -> None:
    old = there(root)
    if different := sorted(it for it in old.keys() | files.keys() if old.get(it) != files.get(it)):
        raise Unusable(
            "these files are not what the tables and the nodes of the Rust compiler give:\n"
            + "".join(f"    {name}\n" for name in different)
            + "Run\n\n    make port-tables\n\nand commit `compiler/aicc/`. "
            "`docs/selfhost/port-plan.md` says what these files are."
        )
    for name in files:
        # The nodes use another package, so `make port-rules-check` checks them with it.
        if is_source(name) and name.is_relative_to(PACKAGE):
            run(aic, "check", str(root / name))
        if is_source(name):
            run(aic, "fmt", "--check", str(root / name))


def main(arguments: list[str], root: Path = ROOT) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0], allow_abbrev=False)
    parser.add_argument("command", choices=("write", "check"))
    parser.add_argument(
        "--liyana",
        "--aic",
        dest="aic",
        required=True,
        help="the Rust compiler, such as target/debug/liyana",
    )
    given = parser.parse_args(arguments)
    try:
        files = files_of(given.aic, root)
        if given.command == "write":
            write(root, files)
        else:
            check(root, files, given.aic)
        print(f"port-tables: ok ({len(files)} files)")
        return 0
    except Unusable as error:
        print(f"port-tables: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
