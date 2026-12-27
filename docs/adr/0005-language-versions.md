# ADR 0005: Language versions: what an update of `aic` may break

*For contributors to the compiler.*

- Status: accepted (2026-12-26), with the five [decisions](#decisions) as recommended. Implemented, except for the second number, which comes with the first break after 1.0 ([work](#work)).
- Date: 2026-12-26
- Applies to: the language, `std/`, `aic.toml` and the packages. The self-host compiler is frozen and out of scope.
- Issue: LANG-T8 ([#573])

## Summary

Before 1.0, a new minor version (`0.1` to `0.2`) may break programs, with a note and a tool that helps. From 1.0, a
package names the language that it is written in with one number, `language = 1`. A change that breaks programs needs a
new number. Every `aic` compiles all numbers, also mixed in one program, so an update of `aic` breaks nothing.

## Context

What there is today:

- `aic = ">=0.1.0"` in `[package]` says which compilers can build a package. Another compiler gives `E2130`, also for a
  package that the program uses. It is a limit for the **tool**. It does not say which rules the source follows.
- `E6001` warns about an old function of `std` and names the new one. `E6002` finds a changed `std` in CI.
- `aic migrate` corrects some old programs. `CHANGELOG.md` and [std compatibility](../std-compatibility.md) name the
  changes that break programs.

What is missing: a rule for what may change and when, a way to change the language after 1.0 without breaking old
programs, and a mark for the parts of `std` that are not finished.

Agents learn the language from older text, so they write old forms for years after a change. An old form needs a clear
error that shows the new one, and never a new meaning without a message.

## How others do it

| Language | Rule | What we can learn |
|---|---|---|
| Rust | A package names an edition (`2021`). Every compiler knows all editions, and packages of different editions work together. New features that break nothing are in all editions. `cargo fix` changes a package to the next one. `std` removes nothing. | The strongest promise. The compiler keeps the old rules forever, so there are few editions, one in about three years. |
| Go | `go 1.22` in `go.mod` is the version of the language and also the oldest tool. A newer feature is an error under an older line. A change of meaning, as for the loop variable in 1.22, follows this line. | One line for two questions is simple. But each package has to raise it to use anything new. |
| Swift | The compiler has a few language modes, and each module chooses one. | Like editions, with a plain number. |
| Python | A function gives a warning for some versions, and then it is gone for everybody. | Easy for the compiler, but an update breaks programs that nobody maintains. |

## Options

- **(a) No number.** From 1.0, nothing that breaks a program is allowed. Simple, but each mistake in the language stays
  forever, or needs a version 2.0 that divides the packages.
- **(b) As Go.** One line for the tool and the language, with a new language in each minor version. The compiler has to
  know for each feature in which version it came. The line changes often, and mostly without a need.
- **(c) As Rust, with a plain number.** `language = 1` changes only when something breaks. `aic = ">=1.4.0"` stays for
  the tool. **Chosen.**

## The policy

### 1. Before 1.0

- A patch version (`0.1.0` to `0.1.1`) breaks nothing, except for a wrong result or a security problem.
- A minor version (`0.1` to `0.2`) may break programs. Each such change has a line in `CHANGELOG.md`, an error that says
  what to write now, and a rule of `aic migrate` when a program can do the change safely.
- A function of `std` that goes away gives `E6001`, with its replacement, for at least one minor version before.
- The same source never gets another meaning without a message. When a meaning has to change, the old form is an error
  for one minor version.
- A package needs no `language` key and gets no warning. It uses `aic = ">=0.2.0"`. With the key, it gets the rules of
  1.0 for the unstable parts of `std`.

### 2. From 1.0: `language = 1`

```toml
[package]
name = "my_app"
language = 1
aic = ">=1.4.0"
```

- **A change that adds something** comes in a minor version and is there for all numbers.
- **A change that breaks programs** needs a new number: a new keyword, a syntax that goes away, another default, a
  function that leaves `std`. The old rules stay for packages with the old number.
- **Packages with different numbers work in one program.** So a number may change syntax, names and checks. It may not
  change what a value is: the types, the memory model and the contents of `std` types are the same for all numbers. The
  body of a generic function follows the number of its own package, and not that of the caller.
- **There is one `std`.** A function that goes away stays in the source. Packages with an old number see it, with the
  warning `E6001`. For packages with the new number it is an error that names the replacement.
- **`aic migrate` changes a package to the next number.** A new number comes only when this works for the examples.
- **Without the key** the language is 1, with a warning that gives the line to add. `aic init` writes the newest number.
  A single file without `aic.toml` also uses the newest one.
- **A number that this `aic` does not know** is one error. It names the package, its number, the newest number that
  this `aic` knows, and says to update `aic`.

Not in the promise: the text of messages, the format of `aic fmt`, speed, the memory that a program needs, and the C
functions of the runtime. JSON protocols have versions of their own. A program that is accepted only because of a defect
in the checks may be refused after the correction, with a line in `CHANGELOG.md`. So may a program that certainly panics,
see [decision 5](#decisions).

### 3. Stable and unstable parts of `std`

- Before 1.0, all of `std` can change. A mark `#[unstable]` before a function or type already shows it in `aic doc`, in the
  editor and in `docs/std-api-baseline.json`.
- From 1.0, everything without the mark is stable. A use of an unstable part is an error, until the package names it:
  `unstable = ["std.concurrent.select_any"]`. The error has the line to add. Unstable parts may change in a minor version.
- Only `std` may use the attribute, because `std` comes with the compiler and has no version of its own. A package has one.

### 4. How we test the promise

- The release workflow takes the examples of the last release and builds them with the new compiler. Before 1.0, a
  program that fails must be on a list, next to its line in `CHANGELOG.md`. From 1.0, the list is empty.
- `packages.yml` already builds the packages each night. It also gets the versions of the packages from the last release.
- A check compares `REMOVED_ITEMS` with the last release: what is new there must have been in `DEPRECATED_APIS` before.

## Consequences

- The compiler carries old rules. Each new number costs a branch in the parser and the checks, and tests for both sides.
  The generated code does not know the number. This limits how often a new number is worth it.
- An agent sees in one line which rules a package follows.
- A mistake in a type of `std`, or in the memory model, cannot be corrected with a number. Those parts must be right at 1.0.

## Decisions

The owner decided these on 2026-12-26:

1. **A number that changes only for a break (c)**, and not one line for the tool and the language as in Go (b).
2. **An old number stays valid always.** There is at most one new number in two years. "Only the last two numbers" would
   cost less work, but it breaks old packages.
3. **`0.2` may remove a function of `std` that gave a warning only in `0.1`.** A longer time keeps mistakes in the
   language when there are few users.
4. **The use of an unstable part is an error**, and not a warning, because agents overlook warnings.
5. **A new `1.x` may refuse a program that certainly panics**, when the compiler proves that the call fails each time it
   is reached. The checks get better, as with `E4006`, and find more such calls.

Which modules are stable at 1.0 is a question for later. [#572] read each function and is the base for it.

## Work

1. For 0.2: the rules of part 1 in the [compatibility policy](../compatibility-migration-policy.md), the test with the
   examples of the last release, and the check of `REMOVED_ITEMS`.
2. Before 1.0: `#[unstable]` with its error, and the key `language` with its warning and its error.
3. With the first break after 1.0: the number in the parser and in the checks. Until then only the number 1 exists, so
   there are no two sets of rules to build now.

[#572]: https://github.com/keaz/aicore/issues/572
[#573]: https://github.com/keaz/aicore/issues/573
