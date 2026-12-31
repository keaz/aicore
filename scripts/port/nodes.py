"""Liyana source for the syntax tree: the nodes of `src/ast.rs`, and the writer of their JSON (#669).

`tables.py` calls it, so `make port-tables` writes these files too. The declarations in `src/ast.rs`
are the only description of the nodes. This tool reads all that `serde` reads: the order of the
fields, and the attributes that leave a field out. What it does not know is an error, so a new
form of a node never gets lost. `docs/selfhost/port-plan.md` says more.
"""

from __future__ import annotations

import re
from collections.abc import Iterator
from pathlib import Path
from typing import NamedTuple

from corpus import Unusable

SOURCE = Path("src/ast.rs")
PACKAGE = Path("compiler/liyanac/libs/ast")
HEADER = "// `make port-tables` writes this file from the nodes in `src/ast.rs`. Do not edit.\n"

# Nodes that `serde` does not write from their declaration. `src/values.liy` has them by hand.
BY_HAND = {"Span", "IntPatternValue"}
SIMPLE = {
    "String": "String",
    "bool": "Bool",
    "char": "Char",
    "f64": "Float",
    "i64": "Int",
    "u32": "Int",
    "u128": "UInt128",
}
# How a value of a simple type gets into the JSON.
WRITERS = {
    "String": "json.write_string({})",
    "bool": "json.write_bool({})",
    "char": 'json.write_string(f"{{{}}}")',
    "f64": "json.write_float({})",
    "i64": "json.write_int({})",
    "u32": "json.write_int({})",
}
# The writer that `#[serde(with = ..)]` names.
WITH = {"int_literal_value_serde": "write_magnitude(json, {})"}
# When a field is in the JSON, for each function in `skip_serializing_if`.
SHOWN_IF = {
    "Vec::is_empty": "{}.len() > 0",
    "Option::is_none": "{}.is_some()",
    "std::ops::Not::not": "{}",
    "is_single_contract_clause": "{} > 1",
    "StructShape::is_named": "{} != StructShape::Named",
}
# Fields with the name of a keyword of Liyana. The JSON has the name of the reference.
FIELDS = {
    "module": "module_decl",
    "requires": "requires_expr",
    "ensures": "ensures_expr",
    "effects": "effect_names",
    "capabilities": "capability_names",
    "invariant": "invariant_expr",
}

TOKEN = re.compile(
    r"""(?P<space>\s+|//(?!/[^/])[^\n]*)|(?P<doc>///[^\n]*)|(?P<text>"[^"]*")"""
    r"""|(?P<word>\w+)|(?P<sign>::|.)""",
    re.DOTALL | re.VERBOSE,
)
NODE = re.compile(r"^#\[derive\([^)]*\bSerialize\b[^)]*\)\]\npub (?:struct|enum) .*?^\}", re.M | re.S)
DOC = re.compile(r"((?:^///[^\n]*\n)*)\Z", re.M)


class Type(NamedTuple):
    """`name` is empty for a tuple."""

    name: str
    parts: tuple[Type, ...] = ()


class Field(NamedTuple):
    """`name` is empty for a part of a tuple."""

    name: str
    type: Type
    doc: list[str]
    is_written: bool = True
    shown_if: str = ""
    writer: str = ""

    @property
    def own_name(self) -> str:
        return FIELDS.get(self.name, self.name)


class Variant(NamedTuple):
    name: str
    fields: list[Field]
    doc: list[str]


class Node(NamedTuple):
    name: str
    generics: list[str]
    doc: list[str]
    has_equality: bool
    fields: list[Field] | None
    variants: list[Variant]


# ---- Read ----


class Tokens:
    def __init__(self, text: str, node: str):
        found = (it for it in TOKEN.finditer(text) if it.lastgroup != "space")
        self.all = [(it.lastgroup or "", it.group()) for it in found]
        self.at = 0
        self.node = node

    def error(self, what: str) -> Unusable:
        return Unusable(f"`{self.node}` in {SOURCE}: {what}. `scripts/port/nodes.py` has to know it")

    def next(self) -> str:
        self.at += 1
        if self.at > len(self.all):
            raise self.error("the declaration has no end")
        return self.all[self.at - 1][1]

    def peek(self) -> str:
        return self.all[self.at][1] if self.at < len(self.all) else ""

    def takes(self, text: str) -> bool:
        is_next = self.peek() == text
        self.at += is_next
        return is_next

    def expect(self, text: str) -> None:
        if (found := self.next()) != text:
            raise self.error(f"`{found}` is where `{text}` should be")

    def word(self) -> str:
        if self.at < len(self.all) and self.all[self.at][0] == "word":
            return self.next()
        raise self.error(f"`{self.peek()}` is no name")

    def docs(self) -> list[str]:
        found = []
        while self.at < len(self.all) and self.all[self.at][0] == "doc":
            found.append(self.next())
        return found

    def until(self, end: str) -> Iterator[None]:
        """Goes through a list with commas, up to `end`."""
        while not self.takes(end):
            yield
            if not self.takes(","):
                self.expect(end)
                return

    def type(self) -> Type:
        if self.takes("("):
            return Type("", tuple(self.type() for _ in self.until(")")))
        name = self.word()
        return Type(name, tuple(self.type() for _ in self.until(">")) if self.takes("<") else ())

    def attributes(self) -> dict[str, str]:
        """The arguments of all `#[serde(..)]`. The word `skip` alone has an empty value."""
        found = {}
        while self.takes("#"):
            self.expect("[")
            if (name := self.word()) == "default":  # `#[default]` of a variant
                self.expect("]")
                continue
            if name != "serde":
                raise self.error(f"it has the attribute `{name}`")
            self.expect("(")
            for _ in self.until(")"):
                key = self.word()
                found[key] = self.next().strip('"') if self.takes("=") else ""
            self.expect("]")
        return found

    def field(self, has_name: bool) -> Field:
        doc = self.docs()
        given = self.attributes()
        # The word is there in a struct, and not in a variant.
        self.takes("pub")
        name = self.word() if has_name else ""
        if has_name:
            self.expect(":")
        given.pop("default", None)  # Only for a reader.
        is_written = "skip" not in given
        given.pop("skip", None)
        field = Field(name, self.type(), doc, is_written)
        for key, value in given.items():
            if key == "skip_serializing_if" and value in SHOWN_IF:
                field = field._replace(shown_if=SHOWN_IF[value])
            elif key == "with" and value in WITH:
                field = field._replace(writer=WITH[value])
            else:
                raise self.error(f'the attribute of `{name}` is `{key} = "{value}"`')
        return field

    def fields(self) -> list[Field]:
        return [self.field(True) for _ in self.until("}")]

    def variant(self) -> Variant:
        doc = self.docs()
        if given := self.attributes():
            raise self.error(f"a variant has the attribute {given}")
        name = self.word()
        fields = []
        if self.takes("("):
            fields = [self.field(False) for _ in self.until(")")]
        elif self.takes("{"):
            fields = self.fields()
        return Variant(name, fields, doc)


def nodes_of(source: str) -> list[Node]:
    found = []
    for declaration in NODE.finditer(source):
        derives, _, text = declaration.group().partition("\n")
        name = re.match(r"pub \w+ (\w+)", text)[1]
        tokens = Tokens(text, name)
        tokens.expect("pub")
        kind, _ = tokens.next(), tokens.next()
        generics = [tokens.word() for _ in tokens.until(">")] if tokens.takes("<") else []
        tokens.expect("{")
        doc = DOC.search(source, 0, declaration.start())[1].splitlines()
        node = Node(name, generics, doc, "PartialEq" in derives, None, [])
        if kind == "struct":
            node = node._replace(fields=tokens.fields())
        else:
            node = node._replace(variants=[tokens.variant() for _ in tokens.until("}")])
        found.append(node)
    names = {it.name for it in found}
    serialized = set(re.findall(r"^impl Serialize for (\w+)", source, re.M))
    declared = len(re.findall(r"^\s*#\[derive\([^)]*\bSerialize\b", source, re.M))
    if serialized - BY_HAND or declared != len(found):
        raise Unusable(
            f"{SOURCE} has {declared} nodes with a derived JSON and {sorted(serialized)} with one "
            f"of their own, but `scripts/port/nodes.py` finds {len(found)} and {sorted(BY_HAND)}"
        )
    for node in found:
        fields = node.fields or [field for it in node.variants for field in it.fields]
        for field in fields:
            check_type(node, field.type, names | BY_HAND | set(node.generics))
    return found


def check_type(node: Node, ty: Type, names: set[str]) -> None:
    known = {"", "Vec", "Option", "Box"} | SIMPLE.keys() | names
    if ty.name not in known:
        raise Unusable(f"`{node.name}` in {SOURCE} has the type `{ty.name}`, which is no node")
    for part in ty.parts:
        check_type(node, part, names)


# ---- Write ----


def writer_of(name: str) -> str:
    """The function that writes a node. For a type parameter it is a parameter of the writer."""
    return "write_" + re.sub(r"(?<!^)(?=[A-Z])", "_", name).lower()


def docs(lines: list[str]) -> str:
    """Links of Rust are only names here."""
    return "".join(re.sub(r"\[(`[^`]+`)\]", r"\1", line) + "\n" for line in lines)


def type_text(ty: Type) -> str:
    parts = ", ".join(map(type_text, ty.parts))
    if not ty.name:
        return f"({parts})"
    name = SIMPLE.get(ty.name, ty.name)
    return f"{name}[{parts}]" if parts else name


def field_text(field: Field, is_public: bool) -> str:
    renamed = f'#[name("{field.name}")]\n' if field.own_name != field.name else ""
    public = "pub " if is_public else ""
    return f"{docs(field.doc)}{renamed}{public}{field.own_name}: {type_text(field.type)},\n"


def variant_text(variant: Variant) -> str:
    text = docs(variant.doc) + variant.name
    if not variant.fields:
        return f"{text},\n"
    if variant.fields[0].name:
        return f"{text} {{\n{''.join(field_text(it, False) for it in variant.fields)}}},\n"
    return f"{text}({', '.join(type_text(it.type) for it in variant.fields)}),\n"


def declaration_text(node: Node) -> str:
    head = docs(node.doc) + ("#[derive(Eq)]\n" if node.has_equality else "")
    generics = f"[{', '.join(node.generics)}]" if node.generics else ""
    if node.fields is None:
        return f"{head}pub enum {node.name} {{\n{''.join(map(variant_text, node.variants))}}}\n"
    fields = "".join(field_text(it, True) for it in node.fields)
    return f"{head}pub struct {node.name}{generics} {{\n{fields}}}\n"


class Writer:
    """Makes the function that writes one kind of node."""

    def __init__(self) -> None:
        self.values = 0

    def new_value(self) -> str:
        self.values += 1
        return f"value_{self.values}"

    def value(self, ty: Type, place: str) -> str:
        """The statements that write the value at `place`."""
        if ty.name in WRITERS:
            return f"{WRITERS[ty.name].format(place)};\n"
        if ty.name == "Box":
            return self.value(ty.parts[0], f"*{place}")
        if ty.name == "Vec":
            item = self.new_value()
            inner = self.value(ty.parts[0], item)
            return f"json.begin_array();\nfor {item} in {place} {{\n{inner}}};\njson.end_array();\n"
        if ty.name == "Option":
            item = self.new_value()
            inner = self.value(ty.parts[0], item)
            return f"match {place} {{\nSome({item}) => {{\n{inner}}},\nNone => json.write_null(),\n}};\n"
        if not ty.name:
            parts = [self.value(part, f"{place}.{at}") for at, part in enumerate(ty.parts)]
            return f"json.begin_array();\n{''.join(parts)}json.end_array();\n"
        if ty.name == "u128":
            raise Unusable(f"a `u128` in {SOURCE} has no `#[serde(with = ..)]`")
        given = "".join(f", {writer_of(part.name)}" for part in ty.parts)
        return f"{writer_of(ty.name)}(json, {place}{given});\n"

    def field(self, field: Field, place: str) -> str:
        if field.writer:
            return f"{field.writer.format(place)};\n"
        return self.value(field.type, place)

    def named(self, fields: list[Field], place: str) -> str:
        text = "json.begin_object();\n"
        for field in fields:
            if field.is_written:
                at = f"{place}{field.own_name}"
                part = f'json.write_key("{field.name}");\n{self.field(field, at)}'
                if field.shown_if:
                    part = f"if {field.shown_if.format(at)} {{\n{part}}};\n"
                text += part
        return text + "json.end_object();\n"

    def variant(self, node: Node, variant: Variant) -> tuple[str, str]:
        """The arm for a variant, and the function that it calls. In one function for all variants,
        a node would need the stack for the parts of each variant."""
        head = f"{node.name}::{variant.name}"
        if not variant.fields:
            return f'{head} => json.write_string("{variant.name}"),\n', ""
        self.values = 0
        if variant.fields[0].name:
            names = [it.own_name for it in variant.fields]
            head, inner = f"{head} {{ {', '.join(names)} }}", self.named(variant.fields, "")
        else:
            names = [self.new_value() for _ in variant.fields]
            head = f"{head}({', '.join(names)})"
            inner = "".join(map(self.field, variant.fields, names))
            if len(names) > 1:
                inner = f"json.begin_array();\n{inner}json.end_array();\n"
        name = writer_of(f"{node.name}{variant.name}").removeprefix("write_")
        types = (type_text(it.type) for it in variant.fields)
        parameters = ", ".join(map("{}: {}".format, names, types))
        function = (
            f"\nfn write_{name}(json: RefMut[JsonText], {parameters}) -> () {{\n"
            f'json.begin_object();\njson.write_key("{variant.name}");\n{inner}json.end_object();\n}}\n'
        )
        return f"{head} => write_{name}(json, {', '.join(names)}),\n", function

    def function(self, node: Node) -> str:
        self.values = 0
        generics = f"[{', '.join(node.generics)}]" if node.generics else ""
        writers = "".join(
            f", {writer_of(it)}: Fn(RefMut[JsonText], {it}) -> ()" for it in node.generics
        )
        parameter = f"node: {node.name}{generics}"
        head = f"pub fn {writer_of(node.name)}{generics}(json: RefMut[JsonText], {parameter}{writers}) -> () {{\n"
        if node.fields is not None:
            return f"{head}{self.named(node.fields, 'node.')}}}\n"
        variants = [self.variant(node, it) for it in node.variants]
        arms = "".join(arm for arm, _ in variants)
        return f"{head}match node {{\n{arms}}};\n}}\n" + "".join(it for _, it in variants)


def sources(source: str, keywords: set[str]) -> dict[str, str]:
    """The generated modules of the package, before the formatter."""
    nodes = nodes_of(source)
    for node in nodes:
        for field in node.fields or [field for it in node.variants for field in it.fields]:
            if field.own_name in keywords:
                raise Unusable(
                    f"the field `{field.name}` of `{node.name}` has the name of a keyword. Give it "
                    "another one in `FIELDS` in `scripts/port/nodes.py`"
                )
    writer = Writer()
    texts = {
        "nodes": """import ast.values;
import source.span;
import std.box;
import std.option;
import std.vec;

"""
        + "\n".join(map(declaration_text, nodes)),
        "written": """import ast.nodes;
import ast.values;
import json_text;
import source.span;
import std.box;
import std.option;
import std.vec;

"""
        + "\n".join(map(writer.function, nodes)),
    }
    return {name: f"{HEADER}module ast.{name};\n\n{text}" for name, text in texts.items()}
