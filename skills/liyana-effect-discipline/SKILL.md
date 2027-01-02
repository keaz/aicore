---
name: liyana-effect-discipline
description: Trace Liyana effect or capability diagnostics through callers and keep resource access narrow. Use for .liy functions that perform I/O, use handles, launch tasks or add effectful callbacks.
---

# Trace effects and capabilities

Start at the first new operation and read its actual signature. Follow callers up to the
authorized boundary. A function with no effect clause is pure by default.

- `effects { fs }` describes file operations. `capabilities { fs }` is needed for calls that
  obtain ambient file access, such as opening an arbitrary path. A helper limited to an already
  opened file can often do its work with the effect alone.
- Propagate required effects and capabilities through callers. Include callbacks, cleanup and
  asynchronous calls. Check the implemented trait's effect allowance before changing a method.
- Keep parsing, decisions and contract predicates pure. Pass the narrowest useful data or handle
  into a helper. Adding a capability to a declaration cannot grant OS permissions or broaden the
  managed worker sandbox.
- Identify who owns each handle. Account for cleanup on early returns, including `?`. Closing or
  joining can consume the handle. Reuse after consumption can produce `E1277`.

## Isolate the file read

```liyana
import std.fs;
import std.string;
import std.testing;

fn normalize_name(raw: String) -> String {
    string.trim(raw)
}

fn load_name(path: String) -> Result[String, FsError] effects { fs } capabilities { fs } {
    let raw = fs.read_text(path)?;
    Ok(normalize_name(raw))
}

#[test]
fn trims_only_the_edges() -> () {
    assert_eq(normalize_name("  Ada Lee  "), "Ada Lee");
}
```

Test the pure part independently. By default `liyana test` blocks real file, network and process
operations. A denied read does not exercise `Err(NotFound)`. For an authorized integration test in
a trusted, isolated project, supply a temporary file and a missing path. Set
`LIYANA_TEST_NO_REAL_IO=0` only for that test invocation, for example
`LIYANA_TEST_NO_REAL_IO=0 liyana test . --filter reads_and_reports_missing --json`. Substitute the
actual test name and confirm it ran.

In an independent project, compare `liyana suggest-effects src/main.liy` with
`liyana check . --json` and recheck the actual entry point. Review whether moving the call would
keep authority narrower. For managed work validate the pinned draft through MCP and keep the
coordinator’s isolation settings intact.
