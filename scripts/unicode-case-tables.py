#!/usr/bin/env python3
"""Writes the tables of `to_upper` and `to_lower` into the runtime, and the list for their test.

    python3 scripts/unicode-case-tables.py                    # write the tables
    python3 scripts/unicode-case-tables.py --check            # fail when they differ
    python3 scripts/unicode-case-tables.py UnicodeData.txt    # from the file of Unicode

Without a file, the data comes from the `unicodedata` of Python, which has to be of the same
version. Only the simple mappings are in the tables: one letter becomes one letter.
"""

import pathlib
import sys
import unicodedata

VERSION = "17.0.0"
ROOT = pathlib.Path(__file__).parents[1]
SOURCE = ROOT / "src/codegen/runtime/part02.c"
LIST = ROOT / "tests/runtime/unicode_case.txt"
BEGIN = "/* BEGIN: written by scripts/unicode-case-tables.py */\n"
END = "/* END: written by scripts/unicode-case-tables.py */\n"


def from_python():
    if unicodedata.unidata_version != VERSION:
        sys.exit(f"this Python has Unicode {unicodedata.unidata_version}, not {VERSION}")
    upper, lower = {}, {}
    for code in range(0x110000):
        letter = chr(code)
        # A letter with several capital letters can have a simple mapping too, which is the one
        # of its title form: U+1FB3 becomes U+1FBC.
        big = letter.upper() if len(letter.upper()) == 1 else letter.title()
        # U+0130 is the only one with several small letters, and its simple mapping is `i`.
        small = letter.lower()[0]
        if len(big) == 1 and big != letter:
            upper[code] = ord(big)
        if small != letter:
            lower[code] = ord(small)
    return upper, lower


def from_file(path):
    upper, lower = {}, {}
    for line in pathlib.Path(path).read_text(encoding="ascii").splitlines():
        fields = line.split(";")
        if fields[12]:
            upper[int(fields[0], 16)] = int(fields[12], 16)
        if fields[13]:
            lower[int(fields[0], 16)] = int(fields[13], 16)
    return upper, lower


def runs(mapping):
    """Letters with the same distance to their partner, each one or each second one."""
    found, codes, at = [], sorted(mapping), 0
    while at < len(codes):
        first, distance = codes[at], mapping[codes[at]] - codes[at]
        best = (1, 1)
        for step in (1, 2):
            count = 1
            while mapping.get(first + count * step, -1) == first + count * step + distance:
                # With a step of 2, a letter in between would get lost.
                if step == 2 and first + count * step - 1 in mapping:
                    break
                count += 1
            best = max(best, (count, step), key=lambda it: it[0])
        count, step = best
        found.append((first, count, step, distance))
        at += count
    return found


def table(name, mapping):
    cells = [f"{{0x{a:X}, {n}, {s}, {d}}}" for a, n, s, d in runs(mapping)]
    lines, line = [], "   "
    for cell in cells:
        if len(line) + len(cell) + 2 > 100:
            lines.append(line)
            line = "   "
        line += f" {cell},"
    lines.append(line)
    return f"static const AicRtCaseRun {name}[] = {{\n" + "\n".join(lines) + "\n};\n"


def listed(upper, lower):
    """One line for each letter that changes: the letter, its capital and its small letter."""
    lines = [f"# Unicode {VERSION}, written by scripts/unicode-case-tables.py"]
    for code in sorted(upper.keys() | lower.keys()):
        lines.append(f"{code:X} {upper.get(code, code):X} {lower.get(code, code):X}")
    return "\n".join(lines) + "\n"


def main():
    arguments = [it for it in sys.argv[1:] if it != "--check"]
    upper, lower = from_file(arguments[0]) if arguments else from_python()
    text = f"/* Unicode {VERSION}: {len(upper)} letters. */\n" + table("aic_rt_upper_runs", upper)
    text += f"/* Unicode {VERSION}: {len(lower)} letters. */\n" + table("aic_rt_lower_runs", lower)
    head, rest = SOURCE.read_text(encoding="utf-8").split(BEGIN)
    files = {
        SOURCE: head + BEGIN + text + END + rest.split(END)[1],
        LIST: listed(upper, lower),
    }
    for path, new in files.items():
        if "--check" not in sys.argv:
            path.write_text(new, encoding="utf-8")
        elif not path.exists() or path.read_text(encoding="utf-8") != new:
            sys.exit(f"{path.name} is old: run scripts/unicode-case-tables.py")


main()
