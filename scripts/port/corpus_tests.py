#!/usr/bin/env python3
"""Tests of the parts of `corpus.py`. `make port-corpus-check` runs them before the check.

`tests/port_corpus_tests.rs` tests the whole way, from a Rust test to the corpus.
"""

from __future__ import annotations

import contextlib
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import corpus as tool  # noqa: E402

TRACKED = "module tracked.words;\npub fn a_long_name_for_a_function() -> Int { 1 }\n// more text\n"


class Case(unittest.TestCase):
    """A small repository, a folder where tests write, and records."""

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(os.path.realpath(folder.name))
        self.root = self.folder / "repository"
        self.records = self.folder / "records"
        (self.records / "records").mkdir(parents=True)
        self.write("lib/liyana.toml", '[package]\nname = "lib"\n')
        self.write("lib/src/words.liy", TRACKED)
        self.write("one.liy", "fn main() -> Int { 0 }\n")
        self.write("tests/a_tests.rs", "fn first() {}\nfn second() {}\nfn of_linux() {}\n")
        self.write("src/parser.rs", "mod tests { fn parses() {} }\n")
        for command in (["init", "-q"], ["add", "."]):
            subprocess.run(["git", "-C", str(self.root), *command], check=True)
        self.program = self.folder / "program"
        self.program.write_text("")
        for path in [self.program, *self.root.rglob("*")]:
            os.utime(path, (1_000_000, 1_000_000))
        self.number = 0

    def write(self, name: str, text: str) -> None:
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def record(self, *fields: tuple[str, object], test: str = "first", file: str = "tests/a_tests.rs") -> Path:
        every = [
            ("program", self.program),
            ("file", file),
            ("test", test),
            ("repository", self.root),
            ("temporary", self.folder / "temporary"),
            *fields,
        ]
        data = b""
        for name, value in every:
            value = value if isinstance(value, bytes) else str(value).encode()
            data += f"{name} {len(value)}\n".encode() + value + b"\n"
        self.number += 1
        path = self.records / "records" / f"{self.number:04}.record"
        path.write_bytes(data)
        return path

    def text(self, text: object, **options: str) -> Path:
        return self.record(("call", "parser::parse"), ("of", "test.liy"), ("text", text), **options)

    def repository(self) -> tool.Repository:
        return tool.Repository(self.root)

    def updated(self, old: tool.Corpus | None = None, ran: tool.Ran | None = None) -> tool.Corpus:
        old = old or tool.Corpus(self.folder / "corpus")
        new = tool.update(old, self.repository(), self.records, ran or tool.Ran(set(), set()))
        new.write()
        return tool.Corpus.read(new.folder)

    def check(self, corpus: tool.Corpus) -> tuple[int, str]:
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            code = tool.check(corpus, self.repository(), self.records)
        return code, output.getvalue()

    def of_tests(self, corpus: tool.Corpus) -> dict[str, tool.Entry]:
        return {name: it for name, it in corpus.entries.items() if it.files is not None}


class Records(Case):
    def test_equal_texts_are_one_entry(self) -> None:
        self.text("fn a() -> Int { 1 }")
        self.text("fn a() -> Int { 1 }", test="second")
        self.text("fn b() -> Int { 1 }")
        entries = self.of_tests(self.updated())
        self.assertEqual(sorted(len(it.used) for it in entries.values()), [1, 2])

    def test_the_order_of_the_records_does_not_count(self) -> None:
        texts = [f"fn f{n}() -> Int {{ {n} }}" for n in range(9)]
        found = []
        for order in (texts, texts[::-1]):
            for path in (self.records / "records").iterdir():
                path.unlink()
            for text in order:
                self.text(text)
            self.updated()
            found.append([p.read_bytes() for p in sorted((self.folder / "corpus").rglob("*.json*"))])
        self.assertEqual(found[0], found[1])

    def test_the_names_of_folders_that_change_are_replaced(self) -> None:
        for name in ("tmpA1", "tmpB2"):
            root = self.folder / "temporary" / name
            other = self.folder / "temporary" / f"{name}-other"
            source = f'fn main() -> Int {{ f("{root}/x", "{other}/y", "{self.root}/lib") }}'
            self.record(
                ("root", root), ("in", root), ("argument", "check"), ("argument", root / "m.liy"),
                ("argument", "-o"), ("argument", other / "out"), ("name", "m.liy"), ("text", source),
            )
        entries = self.of_tests(self.updated())
        self.assertEqual(len(entries), 1)
        [entry] = entries.values()
        self.assertEqual(
            entry.files,
            {"main.liy": b'fn main() -> Int { f("/entry/x", "/temporary/1/y", "/repository/lib") }'},
        )
        [commands] = entry.used.values()
        self.assertEqual(
            list(commands.values()), [{"run": ["check", "{file}", "-o", "/temporary/1/out"]}]
        )

    def test_a_repository_in_a_temporary_folder_keeps_its_name(self) -> None:
        """Also with the temporary folder that tests have in the repository."""
        for repository, temporary in (
            ("/tmp/x/repository", "/tmp"),
            ("/tmp/repository", "/tmp"),
            ("/var/x/repository", "/var/x"),
            ("/home/x/repository", "/tmp"),
        ):
            tests = f"{repository}/target/tmp"
            self.root = Path(repository)
            root = f"{temporary}/.tmpAbc123"
            path = self.record(("temporary", temporary), ("temporary", tests), ("root", root))
            places = tool.Places(tool.Record(path))
            for text, expected in (
                (f"{repository}/std/new.liy", "/repository/std/new.liy"),
                (repository, "/repository"),
                (f'"{temporary}/.tmpAbc123/m.liy"', '"/entry/m.liy"'),
                (f"{temporary}/.tmpDef456/m.liy", "/temporary/1/m.liy"),
                (f"{tests}/.tmpGhi789/m.liy", "/temporary/2/m.liy"),
                (f"a={temporary}:{tests}", "a=/temporary:/temporary"),
            ):
                with self.subTest(repository=repository, text=text):
                    self.assertEqual(places.without(text.encode()), expected.encode())
            self.assertTrue(places.is_below_repository(f"{repository}/std/new.liy"))
            self.assertFalse(places.is_below_repository(f"{tests}/a/new.liy"))

    def test_the_commits_of_a_test_are_replaced(self) -> None:
        for digit in "ab":
            self.record(
                ("root", self.folder / "temporary/a"), ("in", self.folder), ("argument", "check"),
                ("name", "liyana.lock"),
                ("text", '{"package": ".tmpAbc12%s", "git": {"commit": "%s"},\n "checksum": "sha256:%s"}'
                 % (digit, digit * 40, digit * 64)),
                ("name", "liyana.toml"), ("text", f'http = {{ rev = "{digit * 40}" }}'),
            )
            self.record(
                ("root", self.folder / "temporary/a"), ("in", self.folder), ("argument", "check"),
                ("name", "liyana.lock"), ("text", f'{{"checksum": "sha256:{digit * 64}"}}'),
                ("name", "liyana.toml"), ("text", ""),
            )
        # A checksum of a package in the entry stays: the compiler compares it.
        self.assertEqual(len(self.of_tests(self.updated())), 3)

    def test_a_number_of_a_source_is_no_commit(self) -> None:
        source = f"const ONE: UInt128 = 0x{'a' * 32};\nconst TEXT: String = \"{'b' * 40}\";"
        self.text(source)
        (entry,) = self.of_tests(self.updated()).values()
        self.assertEqual(entry.files, {"main.liy": source.encode()})

    def test_a_new_file_of_the_repository_names_its_place(self) -> None:
        self.record(
            ("call", "driver::f"), ("of", self.root / "std/new.liy"), ("text", "module std.new;")
        )
        self.record(("tracked", "std/a.liy"), ("call", "driver::f"), ("of", self.root / "std/a.liy"))
        entries = self.updated().entries
        commands = [list(uses.values()) for it in entries.values() for uses in it.used.values()]
        self.assertCountEqual(
            commands, [[{"call": "driver::f", "of": "std/new.liy"}], [{"call": "driver::f"}]]
        )

    def test_a_value_from_an_answer_is_replaced_only_in_a_command(self) -> None:
        for digit in "ab":
            self.record(
                ("in", self.folder), ("argument", "context"),
                ("argument", f"callers.1.{digit * 16}.{digit * 16}"),
                ("name", "a.liy"), ("text", "// 0123456789abcdef\nfn main() -> Int { 0 }"),
            )
        (entry,) = self.of_tests(self.updated()).values()
        self.assertEqual(entry.files, {"main.liy": b"// 0123456789abcdef\nfn main() -> Int { 0 }"})
        ((command,),) = [commands.values() for commands in entry.used.values()]
        self.assertIn(f"callers.1.{'0' * 16}.{'0' * 16}", command["run"])

    def test_a_text_with_the_temporary_folder_of_linux_is_equal_on_each_system(self) -> None:
        with_path = TRACKED + '// "/tmp"\n'
        self.write("lib/src/path.liy", with_path)
        subprocess.run(["git", "-C", str(self.root), "add", "."], check=True)
        source = 'fn main() -> Int { f("/tmp", "/tmp/x", "/var/tmp/x", "%s/y", "a%%20%s/z") }'
        for folder in (self.folder / "temporary", Path("/tmp")):
            # The recorder names the root without links.
            root = Path(os.path.realpath(folder)) / ".tmpAbc123"
            for text in (source % ((folder / ".tmpDef456",) * 2), with_path):
                self.record(
                    ("temporary", folder), ("root", root), ("in", root), ("argument", "check"),
                    ("argument", root / "m.liy"), ("name", "m.liy"), ("text", text),
                )
        corpus = self.updated()
        [entry] = self.of_tests(corpus).values()
        shown = 'f("/temporary", "/temporary/1", "/var/tmp/x", "/temporary/2/y", "a%20/temporary/2/z")'
        self.assertEqual(entry.files, {"main.liy": f"fn main() -> Int {{ {shown} }}".encode()})
        # The copy of a file is found by the text that the file has.
        [commands] = corpus.entries["lib/src/path.liy"].used.values()
        self.assertEqual(list(commands.values()), [{"run": ["check", "{file}"]}])

    def test_the_target_of_the_computer_has_one_name(self) -> None:
        found = []
        for system, machine, host, other in (
            ("Darwin", "arm64", "aarch64-macos", "x86_64-linux"),
            ("Linux", "x86_64", "x86_64-linux", "aarch64-linux"),
        ):
            before, tool.TARGETS = tool.TARGETS, tool.targets_of(system, machine)
            self.addCleanup(setattr, tool, "TARGETS", before)
            root = self.folder / "temporary/a"
            for target in (host, other, "wasm32"):
                self.record(
                    ("root", root), ("in", root), ("argument", "build"), ("argument", "--target"),
                    ("argument", target), ("name", "m.liy"), ("text", "fn main() -> Int { 0 }"),
                )
            [entry] = self.of_tests(self.updated()).values()
            [commands] = entry.used.values()
            found.append([command["run"][2] for command in commands.values()])
            for path in (self.records / "records").iterdir():
                path.unlink()
        self.assertEqual(found, [["wasm32", "{host}", "{other}"]] * 2)

    def test_a_copy_of_a_file_of_the_repository_has_no_text(self) -> None:
        root = self.folder / "temporary/a"
        self.record(
            ("root", root), ("in", root), ("argument", "check"),
            ("name", "liyana.toml"), ("text", '[package]\nname = "x"\n'),
            ("name", "src/words.liy"), ("text", TRACKED),
        )
        self.text(TRACKED)
        corpus = self.updated()
        [entry] = self.of_tests(corpus).values()
        self.assertEqual((entry.kind, entry.files["src/words.liy"]), ("package", "lib/src/words.liy"))
        # The same after a change of the file, because a test copies the new text.
        self.assertIn(tool.Origin("tests/a_tests.rs", "first"), corpus.entries["lib/src/words.liy"].used)
        self.write("lib/src/words.liy", TRACKED + "// changed\n")
        before = set(corpus.entries)
        self.record(
            ("root", root), ("in", root), ("argument", "check"),
            ("name", "liyana.toml"), ("text", '[package]\nname = "x"\n'),
            ("name", "src/words.liy"), ("text", TRACKED + "// changed\n"),
        )
        self.assertLessEqual(before, set(self.updated().entries))

    def test_a_source_that_is_no_text_stays_the_same(self) -> None:
        self.text(b"fn \xff\xfe")
        [entry] = self.of_tests(self.updated()).values()
        self.assertEqual(entry.files, {"main.liy": b"fn \xff\xfe"})

    def test_a_unit_test_has_the_file_of_its_module(self) -> None:
        self.text("fn a()", file="", test="parser::tests::parses")
        [entry] = self.of_tests(self.updated()).values()
        self.assertEqual(list(entry.used), [tool.Origin("src/parser.rs", "parser::tests::parses")])

    def test_a_thread_without_the_name_of_a_test_is_an_error(self) -> None:
        self.text("fn a()", test="")
        with self.assertRaisesRegex(tool.Unusable, "tests/a_tests.rs: a thread without a name"):
            self.updated()


class Files(Case):
    def test_each_file_of_the_repository_is_an_entry_with_its_package(self) -> None:
        entries = self.updated().entries
        self.assertEqual({name: it.package for name, it in entries.items()},
                         {"lib/src/words.liy": "lib", "one.liy": None})
        self.write("new.liy", "fn main() -> Int { 0 }\n")
        subprocess.run(["git", "-C", str(self.root), "add", "."], check=True)
        code, output = self.check(tool.Corpus.read(self.folder / "corpus"))
        self.assertEqual(code, 1)
        self.assertIn("new.liy: this file has no entry", output)
        self.assertIn("    make port-corpus TEST=none\n", output)

    def test_the_index_is_json_and_its_lines_end_the_same(self) -> None:
        self.text("fn a()")
        self.updated()
        text = (self.folder / "corpus/corpus.json").read_text()
        self.assertEqual(json.loads(text)["version"], tool.VERSION)
        lines = text.splitlines()
        self.assertTrue(all(it.endswith(",") for it in lines[1:-2]), text)
        self.assertEqual(lines[-2:], ['"version": 1', "}"])

    def test_two_lines_for_one_entry_count_together(self) -> None:
        """`merge=union` keeps the lines of both branches."""
        self.text("fn a()")
        self.updated()
        index = self.folder / "corpus/corpus.json"
        first, *_ = [it for it in index.read_text().splitlines() if '"first"' in it]
        index.write_text(index.read_text().replace(first, first + "\n" + first.replace("first", "second")))
        merged = tool.Corpus.read(self.folder / "corpus")
        [entry] = self.of_tests(merged).values()
        self.assertEqual({it.test for it in entry.used}, {"first", "second"})
        self.assertEqual(self.check(merged)[0], 0)

    def test_a_changed_text_is_found(self) -> None:
        self.text("fn a()")
        self.updated()
        [file] = (self.folder / "corpus/corpus").iterdir()
        file.write_text(file.read_text().replace("fn a()", "fn b()"))
        code, output = self.check(tool.Corpus.read(self.folder / "corpus"))
        self.assertEqual(code, 1)
        self.assertIn("does not belong to its identifier", output)

    def test_a_private_key_is_found(self) -> None:
        self.text('Some("-----BEGIN CERTIFICATE-----\\nx")')
        self.assertEqual(list(tool.private_parts(self.updated())), [])
        for kind in ("", "RSA ", "ENCRYPTED "):
            self.text(f'Some("-----BEGIN {kind}PRIVATE KEY-----\\nMIIE")')
        found = list(tool.private_parts(self.updated()))
        self.assertEqual(len(found), 3)
        self.assertTrue(all("this line has a private key" in it for it in found), found)

    def test_a_line_that_is_no_entry_is_an_error(self) -> None:
        self.text("fn a()")
        self.updated()
        [file] = (self.folder / "corpus/corpus").iterdir()
        file.write_text("<<<<<<< HEAD\n" + file.read_text())
        with self.assertRaisesRegex(tool.Unusable, "a_tests.jsonl:1: this is no entry"):
            tool.Corpus.read(self.folder / "corpus")


class Updates(Case):
    OF_FILE = "tests/a_tests.rs"

    def setUp(self) -> None:
        super().setUp()
        for test in ("first", "second", "of_linux"):
            self.text(f"fn of_{test}()", test=test)
        self.old = self.updated()
        for path in (self.records / "records").iterdir():
            path.unlink()

    def names_after(self, *ran: str) -> set[str]:
        tests = {tool.Origin(self.OF_FILE, name) for name in ran}
        corpus = self.updated(self.old, tool.Ran({self.OF_FILE}, tests))
        return {it.test for entry in self.of_tests(corpus).values() for it in entry.used}

    def test_a_test_that_ran_has_only_its_new_sources(self) -> None:
        self.text("fn of_first_and_new()")
        self.assertEqual(self.names_after("first", "second"), {"first", "of_linux"})

    def test_a_test_that_does_not_run_on_this_system_stays(self) -> None:
        self.assertEqual(self.names_after("first", "second"), {"of_linux"})

    def test_a_test_that_is_gone_leaves(self) -> None:
        self.write(self.OF_FILE, "fn first() {}\n")
        tool.names_of.cache_clear()
        self.addCleanup(tool.names_of.cache_clear)
        self.assertEqual(self.names_after(), {"first"})


class Checks(Case):
    def commit(self) -> None:
        """All files are in a commit, and `HEAD` moves at the time 1,500,000."""
        name = ["-c", "user.name=A Test", "-c", "user.email=test@example.invalid"]
        for command in (["add", "."], ["commit", "-q", "--no-verify", "-m", "all"]):
            subprocess.run(
                ["git", "-C", str(self.root), *name, "-c", "commit.gpgsign=false", *command],
                check=True,
                env=os.environ | {"GIT_COMMITTER_DATE": "@1500000 +0000"},
            )

    def record_at(self, time: int, test: str = "first") -> Path:
        path = self.text(self.TEXT, test=test)
        os.utime(path, (time, time))
        return path

    TEXT = "fn a_source_of_a_test() -> Int { 1 }"

    def corpus_with_the_text(self) -> tool.Corpus:
        path = self.text(self.TEXT)
        corpus = self.updated()
        path.unlink()
        return corpus

    def test_a_file_that_is_written_again_makes_no_record_old(self) -> None:
        corpus = self.corpus_with_the_text()
        self.commit()
        self.record_at(2_000_000)
        os.utime(self.root / "one.liy", (3_000_000, 3_000_000))
        code, output = self.check(corpus)
        self.assertEqual(code, 0, output)
        self.assertIn("ok (1 inputs of tests, ", output)
        self.assertIn(", old records: 0)", output)

    def test_a_changed_file_makes_the_records_before_it_old(self) -> None:
        corpus = self.corpus_with_the_text()
        self.commit()
        self.record_at(2_000_000)
        self.write("one.liy", "fn main() -> Int { 1 }\n")
        os.utime(self.root / "one.liy", (3_000_000, 3_000_000))
        code, output = self.check(corpus)
        self.assertEqual(code, 1)
        self.assertIn("old records: 1. Each one is older than its test program, or than one.liy.", output)
        # The same file in a commit: `HEAD` moved after the record.
        self.commit()
        os.utime(self.records / "records" / "0002.record", (1_400_000, 1_400_000))
        self.assertEqual(self.check(corpus)[0], 1)

    def test_an_old_record_does_not_pass_without_a_word(self) -> None:
        corpus = self.corpus_with_the_text()
        old = self.record_at(2_000_000)
        os.utime(self.program, (3_000_000, 3_000_000))
        self.record_at(4_000_000, test="second")
        for _ in range(2):  # It stays, so a second check fails too.
            code, output = self.check(corpus)
            self.assertEqual(code, 1)
            self.assertIn("    tests/a_tests.rs: first\n", output)
            self.assertTrue(old.exists())
        self.record_at(4_000_000)  # The test ran again.
        code, output = self.check(corpus)
        self.assertEqual(code, 0, output)
        self.assertIn("ok (2 inputs of tests, ", output)
        self.assertIn(", old records: 1)", output)

    def test_the_old_record_of_a_test_that_is_gone_does_not_count(self) -> None:
        corpus = self.corpus_with_the_text()
        self.record_at(500_000, test="of_yesterday")
        self.record_at(4_000_000)
        code, output = self.check(corpus)
        self.assertEqual(code, 0, output)
        self.assertIn(", old records: 1)", output)

    def test_the_command_names_the_only_file(self) -> None:
        corpus = self.updated()
        self.text("fn a()")
        self.assertIn("    make port-corpus TEST=a_tests\n", self.check(corpus)[1])
        self.text("fn b()", file="", test="parser::tests::parses")
        self.assertIn("    make port-corpus\n", self.check(corpus)[1])


class Targets(unittest.TestCase):
    """The check knows nothing about tests that do not write down what they compile."""

    ROOT = Path(__file__).resolve().parents[2]

    def setUp(self) -> None:
        makefile = (self.ROOT / "Makefile").read_text(encoding="utf-8")
        rules = re.findall(r"^([\w-]+):(?!=)(.*)\n((?:\t.*\n)*)", makefile, re.MULTILINE)
        self.rules = {name: (needs.split(), recipe) for name, needs, recipe in rules}
        self.recorded = set(re.search(r"^CORPUS_TESTS = (.*)$", makefile, re.MULTILINE)[1].split())

    def test_each_target_of_the_ci_with_tests_writes_records(self) -> None:
        found, new = set(), {"ci"}
        while new:
            found |= new
            new = {need for name in new for need in self.rules.get(name, ((), ""))[0]} - found
        with_tests = {name for name in found if "$(CARGO) test" in self.rules.get(name, ((), ""))[1]}
        self.assertIn("test-unit", with_tests)
        self.assertEqual(with_tests - self.recorded, set())

    def test_github_compares_the_corpus_after_the_tests(self) -> None:
        workflow = (self.ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = next(job for job in re.split(r"^  (?=[\w-]+:$)", workflow, flags=re.MULTILINE)
                   if "make port-corpus-check" in job)
        before, after = job.split("make port-corpus-check")
        self.assertIn("docs-check", re.findall(r"make ([\w-]+)", before))
        self.assertEqual(self.recorded & set(re.findall(r"make ([\w-]+)", after)), set())


if __name__ == "__main__":
    unittest.main()
