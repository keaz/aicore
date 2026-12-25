# JSON Migration Guide

This guide covers programs from before `Serialize` and `Deserialize` ([#482](https://github.com/keaz/aicore/issues/482)). [JSON Forms of Types](reference/json.md) has the rules of today.

## Source changes

### `JsonError` has one more variant

`UnknownVariant(String)` is the last variant. `decode_with` and `from_json` return it when no variant of an enum has the name in the text. A number that is no variant is `InvalidType`, as before.

- A `match` that lists every variant of `JsonError` needs one more arm. Without it the program does not compile (`E1249`):

```aic
import std.json;

fn text_of(error: JsonError) -> String {
    match error {
        InvalidJson => "no JSON",
        InvalidType => "another type",
        MissingField => "a field is missing",
        InvalidNumber => "no number of this type",
        InvalidString => "no text",
        InvalidInput => "refused",
        Internal => "internal",
        UnknownVariant(text) => text,
    }
}

fn main() -> Int { 0 }
```

- A `match` with `_` compiles as before. Give `UnknownVariant` an arm there, too, if the program has a reaction to a variant that it does not know.
- `aic migrate` does not make these changes.

### Type names

`Serialize` and `Deserialize` are names in `std.json` now. A program can still have types and traits with these names.

## Changes of the text

### Enums have the names of their variants

| | Text for `Circle(3)` in `enum Shape { Dot, Circle(Int) }` |
|---|---|
| Before | `{"tag":1,"value":3}` |
| Now | `{"tag":"Circle","value":3}` |

`Option` and `Result` are enums, so `Some(3)` is `{"tag":"Some","value":3}`.

- **This version reads both.** Files and messages with numbers stay valid.
- **Older programs read only numbers.** For data that goes between programs, update the programs that read first, and those that write after them.
- A program that searches the text for `"tag":1`, or a test with such a text, needs the name.

### A `JsonValue` in a type is plain JSON

| | Text for `Plain { any: encode_int(1) }` in `struct Plain { any: JsonValue }` |
|---|---|
| Before | `{"any":{"kind":{"tag":2,"value":null},"raw":"1"}}` |
| Now | `{"any":1}` |

**An old text with such a field gives another value, without an error**: the field is the object with `kind` and `raw`, because any JSON is valid for a `JsonValue`. To read old texts, take the string `raw` out of the object with `object_get`, and give it to `parse`.

### `schema` has other output

| Part | Before | Now |
|---|---|---|
| A variant | `{"name":"Circle","tag":1,"payload":..}` | `{"name":"Circle","payload":..}` |
| An enum | `"tag_encoding":"indexed"` | `"tag_encoding":"name"` |
| The fields of a variant `Square { side: Int }` | a struct with the name `Shape__Square` | a struct with the name `Shape::Square` |
| `JsonValue` | a struct with `kind` and `raw` | `{"kind":"any"}` |
| `Vec[T]` | none (`E1319`) | `{"kind":"array","items":..}` |
| `Map[String, V]` | none (`E1319`) | `{"kind":"map","values":..}` |
| A type with an `impl` | none | `{"kind":"custom","name":".."}` |

Compare or store the output again after the update.

### Numbers

- `UInt64` values from 9223372036854775808 were written as negative numbers, such as `-1` for the largest one. Such a text is `Err(InvalidType)`, as before: write it again from the source of the value.
- A number that is too large for `Float32` is `Err(InvalidNumber)`. It was infinity before.
- A float has the shortest text that reads back as the same number: `0.3` and not `0.29999999999999999`, `5e-324` and not `4.9406564584124654e-324`. A `Float32` of `0.1` is `0.1` and not `0.10000000149011612`. Numbers from 1e16 on have an exponent: `1e+16`. Old and new texts read back as the same number, so only a comparison of texts, such as a hash or a golden file, has to change.

All other types have the text that they had.

## Checklist

1. Run `aic check`, and add the arm for `UnknownVariant` where it reports `E1249`.
2. Search for `"tag":` with a number in tests and in code that reads the text itself.
3. Search for types with a field of the type `JsonValue`, and convert their stored texts.
4. Make stored `schema` texts again.
5. Update the programs that read before those that write.
