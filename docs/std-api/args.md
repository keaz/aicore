# Command-line arguments (`std.args`)

`std.args` parses a program's command line into typed flags and positional
arguments, and generates the help text. It is written in AICore on top of
`std.env.args()`; only `parse_env` needs `effects { env }`.

## Declaring the arguments

Build an `ArgParser` with the builder functions. Each returns a new parser.

| Function | Declares |
|---|---|
| `parser(program, about)` | an empty parser; `about` is the help text's first paragraph (`""` for none) |
| `flag_bool(p, name, short, help)` | a `Bool` flag: `true` when given, `false` otherwise |
| `flag_int(p, name, short, help, default_value)` | an `Int` flag with a default |
| `flag_string(p, name, short, help, default_value)` | a `String` flag with a default |
| `required_int(p, name, short, help)` | an `Int` flag that must be given |
| `required_string(p, name, short, help)` | a `String` flag that must be given |
| `positional(p, name, help)` | a required positional argument, matched in declaration order |
| `rest(p, name, help)` | accept any number of positionals after the declared ones |

`name` is the long name without dashes (`--name`); `short` is one character
without the dash (`-s`), or `""` for none. The names `help` and `h` are
reserved for `--help` / `-h`.

## Parsing

```aic fragment
fn parse(p: ArgParser, argv: Vec[String]) -> Result[ParsedArgs, ArgsError]
fn parse_env(p: ArgParser) -> Result[ParsedArgs, ArgsError] effects { env } capabilities { env }
```

`argv` is the arguments after the program name; `parse_env` passes
`std.env.args()` without the program name.

Command-line forms:

- `--name value`, `--name=value`, `-s value` and `-s=value` set a flag that
  takes a value. The next argument is the value even when it starts with `-`
  (`--offset -5`).
- `--name` and `-s` set a `Bool` flag; `--name=true` and `--name=false` are
  accepted too.
- `--help` or `-h` stops parsing with the error kind `HelpRequested`.
- `--` ends the flags: every later argument is positional.
- `-` alone, and an argument that starts with `-` followed by a digit (`-3`),
  is positional.
- Short flags cannot be combined: `-ab` is `UnknownFlag`.
- A flag given twice keeps its last value.

`parse` also checks the declarations and returns `InvalidDeclaration` for an
empty name, a name or short name declared twice, a short name that is not one
character, or a declared `help` / `h`.

## Reading the values

| Function | Returns |
|---|---|
| `get_bool(a, name)` | `Result[Bool, ArgsError]` |
| `get_int(a, name)` | `Result[Int, ArgsError]` |
| `get_string(a, name)` | `Result[String, ArgsError]` |
| `get_positional(a, name)` | `Result[String, ArgsError]` |
| `rest_values(a)` | `Vec[String]`, the positionals after the declared ones |
| `is_given(a, name)` | `Bool`: the flag was on the command line, not defaulted |

After a successful `parse`, every declared flag has a value, so a getter fails
only when it is used wrongly: `UndeclaredName` for a name that was not
declared, `WrongKind` for a getter of another type than the flag's.

## Errors

```aic fragment
struct ArgsError { kind: ArgsErrorKind, name: String, value: String, message: String }
```

`name` is the flag or argument concerned, `value` the offending text (empty
when there is none), and `message` a one-line description for the user.

| `ArgsErrorKind` | Cause |
|---|---|
| `HelpRequested` | `--help` or `-h` was given |
| `UnknownFlag` | a flag that was not declared (`name` is the argument as written) |
| `MissingValue` | a flag that takes a value is the last argument |
| `InvalidValue` | `--n=abc` for an `Int` flag, or a `Bool` value other than `true` / `false` |
| `MissingRequired` | a required flag or positional argument is missing |
| `UnexpectedArgument` | more positionals than declared, and no `rest` |
| `InvalidDeclaration` | the declarations are invalid (see Parsing) |
| `UndeclaredName` | a getter named something that was not declared |
| `WrongKind` | a getter of another type than the flag's |

## Help and error text

- `help_text(p)`: the usage line, the `about` paragraph, the arguments and the
  options, with the help column aligned. Options show `<int>` / `<string>`,
  their default, or `(required)`.
- `usage_line(p)`: `usage: <program> [options] <a> <b> [rest...]`.
- `error_text(p, err)`: for `HelpRequested` the help text; otherwise
  `error: <message>`, the usage line, and a pointer to `--help`.

```text
usage: cli_flags [options] [extra...]

Repeat a word, optionally in upper case.

arguments:
  [extra...]           More words to append

options:
  -u, --upper          Print in upper case
  -n, --times <int>    How often to repeat the word (default: 2)
  -w, --word <string>  The word to repeat (default: "hi")
  -h, --help           Print this help
```

## Example

`examples/io/cli_flags.aic`:

```bash
aic run examples/io/cli_flags.aic -- -u -n 3 --word ab x y   # ABABAB X Y
aic run examples/io/cli_flags.aic -- --help
```

A typical `main` handles `HelpRequested` with exit code 0 and other errors
with a non-zero exit code:

```aic
import std.args;
import std.io;

fn run(a: ParsedArgs) -> Int {
    0
}

fn main() -> Int effects { env, io } capabilities { env, io } {
    let p = parser("tool", "Does a thing.");
    match parse_env(p) {
        Ok(a) => run(a),
        Err(err) => match err.kind {
            HelpRequested => { print_str(help_text(p)); 0 },
            _ => { eprint_str(error_text(p, err)); 2 },
        },
    }
}
```

## Limits

- Flag values are `Bool`, `Int` or `String`; parse other types from a `String`
  flag.
- A flag holds one value; repeated flags do not collect into a list. Use
  `rest` for lists.
- There are no subcommands; dispatch on the first positional instead.
