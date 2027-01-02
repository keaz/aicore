---
name: liyana-coding
description: Write, fix, or extend Liyana programs, .liy modules, tests and packages with liyana.toml. Use for implementing a feature from requirements, starting a project or translating code into Liyana.
---

# Write Liyana code

## Choose the workspace

- For a shared checkout, follow `liyana-multi-agent` first. Read and edit through the assigned
  draft. Use the coordinator for validation. The shell examples below assume a private,
  single-writer project.
- Find the package's `liyana.toml`, its `[package]` name and `main` path. Read nearby sources,
  tests and the lockfile. Use `liyana --version` and the project’s toolchain. For a standalone
  compiler built from source, point `LIYANA_STD_ROOT` at the matching checkout’s `std` directory.
  Preserve an existing layout.
- Use `.liy` and the `liyana` command for new work. If you encounter legacy `.aic` files or
  `aic.toml`, avoid creating a second copy under the new name. For an authorized migration,
  preview `liyana migrate . --dry-run` and check collisions before writing.

## Implement one change

1. Read the existing signature and its callers. From the package root use
   `liyana symbols --project . --strict-index --json`. For a function named `quantity`, use
   `liyana context --project . --for function quantity --protocol 1.1 --json`. Check for
   additional pages. Read the callers and run tests even if `related_tests` is empty.
2. Put the module declaration first. In a package named `shop`, `src/price.liy` declares
   `module shop.price;`. Use `pub(crate) fn` for package-only access and `pub fn` for exports.
   Import `shop.price` directly in each caller with `import shop.price;`. Use the full name
   `shop.price.cents(2)` when two imports end in `price`. Keep helpers private.
3. Give each function an explicit result type. Use `let` for a binding, `let mut` for
   reassignment, and a final expression for the result. Terminate statements with `;`, including
   an `if` used as a statement before another expression.
4. Model absence with `Option[T]` and recoverable failure with `Result[T, E]`. Match the variants
   exhaustively. Use `?` when the surrounding function can propagate that absence or error,
   including an existing `IntoError` conversion. Keep input errors recoverable.
5. Keep calculations pure. Declare the effects the caller performs or inherits. Declare
   capabilities where calls need resource authority. Test observable behavior at boundaries,
   including the failed path.

For collection updates, mutable parameters, resource moves, thread-local snapshots or byte views,
see [values and ownership](references/values.md). For unfamiliar syntax or APIs, check the
matching standard library and try a minimal example with the project’s compiler.

## A runnable package

For a new example, run `liyana init shop` in an unused directory and enter `shop`. Replace only
the generated `src/main.liy` in this example.

```liyana
module shop.main;

import std.io;
import std.string;
import std.testing;

fn quantity(raw: String) -> Result[Int, String] {
    let count = string.parse_int(string.trim(raw))?;
    if count < 1 {
        return Err("quantity must be positive");
    };
    Ok(count)
}

#[test]
fn accepts_one_and_rejects_bad_input() -> () {
    assert_eq(quantity(" 1 ").unwrap_or(0), 1);
    assert(quantity("0").is_err());
    assert(quantity("many").is_err());
}

fn main() -> Int effects { io } capabilities { io } {
    match quantity("3") {
        Ok(count) => {
            io.println_str(f"items: {count}");
            0
        },
        Err(reason) => {
            io.println_str(reason);
            1
        },
    }
}
```

## Verify the result

```sh
liyana fmt src/main.liy
liyana fmt --check src/main.liy
liyana check . --json
liyana test . --json
liyana run .
liyana build . --release -o shop-app
```

Expect the named test to pass and the program to print `items: 3`. Select the actual changed files
and a fresh output path in an existing project. Run applications only when their effects are
appropriate. For a module without `main`, compile it with
`liyana build src/price.liy --artifact obj -o price.o`, substituting its actual path, and test it
through its callers.

Read diagnostic codes and source spans before editing again. For example, `liyana explain E1214`
explains an argument type mismatch. A clean `liyana check . --json` can return `[]`. Check the
exit status as well as the JSON. Report the commands, tests exercised and any unverified behavior.
