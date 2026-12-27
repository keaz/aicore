# Changes Since The Last Release

One file for each change that a user sees. So two branches with a line for the change log have no conflict. The release puts all files into [CHANGELOG.md](../CHANGELOG.md) and removes them.

This command shows them as one text:

```bash
python3 scripts/release/release_files.py open
```

## Add A Change

Make a file such as `changes/std-vec-sort.md`. The name starts with the part, such as `std`, `check` or `build`, and the files appear in the order of their names. Each line of the file has one of these forms:

```text
- What is new, in one line, with a link to the page ([rules](../docs/reference/memory.md)).
| A change that breaks older programs. | What to do. |
```

- A line that starts with `-` goes to "What is new".
- A line that starts with `|` goes to the table "Changes that break older programs". A change can have both lines.
- A link starts in this folder, so with `../`. The release changes it.

`make docs-check` refuses another form, and a link that leads nowhere. How a maintainer makes the section of a release is in [Make A Release](../docs/release/matrix.md#make-a-release).
