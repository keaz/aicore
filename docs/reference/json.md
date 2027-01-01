# JSON Forms of Types

See also: [Core Traits and Derive](./core-traits.md), [Types](./types.md), [`std.json` API](../data-text/README.md#stdjson)

`std.json` writes a value of any plain type as JSON and reads it back. The form follows the parts of the type. An `impl` of `Serialize` and `Deserialize` gives a type another form. The rules are in `src/typecheck/core_traits.rs` and `src/typecheck/json_types.rs`; `src/codegen/generator_json_write.rs`, `generator_json_read.rs` and `generator_json_schema.rs` make the functions, and `generator_json_path.rs` the path of an error.

```liyana
import std.io;
import std.json;
import std.map;
import std.vec;

#[derive(Serialize, Deserialize, Eq, Debug)]
struct Item { name: String, tags: Vec[String] }

#[derive(Serialize, Deserialize, Eq, Debug)]
enum Order { Empty, Single(Item), Many { items: Vec[Item], prices: Map[String, Int] } }

fn load(text: String) -> Result[Order, JsonError] {
    Order::from_json(parse(text)?)
}

fn main() -> Int effects { io } capabilities { io } {
    let order = Order::Single(Item { name: "tea", tags: ["hot"] });
    // {"tag":"Single","value":{"name":"tea","tags":["hot"]}}
    match order.to_json() {
        Ok(json) => println_str(json.raw),
        Err(_) => (),
    };
    match load("{\"tag\": \"Singel\", \"value\": null}") {
        // tag: unknown variant 'Singel', expected one of 'Empty', 'Single', 'Many'
        Err(UnknownVariant(path, text)) => println_str(f"{path}: {text}"),
        _ => (),
    };
    0
}
```

## Two ways to use it

| | Needs | Use |
|---|---|---|
| `encode(value)`, `decode_with(json, marker)`, `schema(marker)` | nothing: each type whose parts have a form | data of one program |
| `value.to_json()`, `Type::from_json(json)`, the bounds `T: Serialize` and `T: Deserialize` | `#[derive(Serialize, Deserialize)]` or the two `impl` blocks | an interface: the derive says that the form is a promise |

Both write the same text for a type. `import std.json;` is needed for the calls, the bounds and an `impl`, and not for the derive. For a type with type arguments, write `Deserialize::from_json::[Page[Int]](json)` or call it through a type alias.

## Many keys in one object

Use `object_get` for one lookup and `object_set` for one change. Both check the whole object for repeated keys. Each `object_set` also writes a new object. When the next step needs many keys, use a `Map[String, JsonValue]` to read the object once.

```liyana
import std.json;
import std.map;

fn update(doc: JsonValue) -> Result[JsonValue, JsonError] {
    let marker: Option[Map[String, JsonValue]] = None;
    let mut fields = json.decode_with(doc, marker)?;
    let old = map.get(fields, "port").unwrap_or(json.encode_int(80));
    fields = map.insert(fields, "previous", old);
    fields = map.insert(fields, "port", json.encode_int(8080));
    json.encode(fields)
}
```

- To start from an empty object, use `let mut fields: Map[String, JsonValue] = map.new_map();`. Each `map.insert` updates the map. The last value for a key wins. `json.encode` writes one object with the keys in sorted order.
- `decode_with` refuses a repeated key in the input object, even if a different spelling uses a JSON escape. `map.get` returns `None` for a missing key. A JSON `null` is a value of its own. The original object and values already read stay as they were.
- Prefer the `encode_` functions for new values. When a value comes from text, use `parse` before inserting it if every input must be valid. `encode` checks the values left in the map, including their JSON text. A value replaced before then is gone. Use `object_set` when each intermediate object or its error matters.
- For matching bytes, use values without spaces around their JSON tokens. A map writes the raw value as supplied. A later `object_set` reads the previous value back without those outer spaces.
- A map stores the decoded keys and the values for later lookups. If you only need to visit every value once in the order of the text, use `object_values`.

[Count events whose names come from the input](../../examples/data/json_dynamic_fields.liy) shows repeated lookups and changes in one map.

## The forms

| Type | JSON |
|---|---|
| integers, `Bool`, `String` | number, `true` or `false`, string |
| `Float`, `Float32` | number with the [shortest text](./expressions.md) that reads back; infinity and NaN are `Err(InvalidNumber(path))` |
| `Char` | its code point as a number |
| `()` | `null` |
| struct | object with all fields, sorted by their [names in the text](#names-of-fields) |
| tuple, tuple struct | object with the names `"0"`, `"1"`, .. |
| [newtype](./types.md#newtypes) | the value in it: `4` for `UserId(4)` |
| [refinement type](./types.md#refinement-types) | the value: `80` for `Port(80)` |
| enum, also `Option` and `Result` | `{"tag":"Name","value":..}`, with `null` for a variant without a payload |
| `Vec[T]` | array |
| `Map[String, V]` | object in the order of the keys |
| `Box[T]` | the value in it |
| `JsonValue` | the JSON that it has |
| a type with an `impl` | what `to_json` returns |

- **The text is the same in each run.** It depends on the value and the declaration only, and not on the order in which a map got its entries.
- **Other keys than `String`, `Set` and `Deque` have no form** (`E1319`, `E1359`). Use a `Vec`, for example `Vec[(Int, String)]` for a map with numbers as keys.
- **Nor do values that stand for something of the running program** (`E1319`, `E1359`): a function, a `dyn` value, an `Async` value, and the types of `std` with a handle, such as `FileHandle`, `TcpStream`, `Task` and `Mutex`. A number from a text would be a second owner of the handle. A field with the name `handle` in a struct of the program is an ordinary field.
- **Private stays private.** `encode` reads each field and `decode_with` makes a value, as code with field names does. So another module needs `Serialize` and `Deserialize` for a type that is private or has a private field (`E1319`). The module of the type allows it with `#[derive(Serialize, Deserialize)]` or an `impl`. Inside of its own module the type needs neither.
- **`schema`** returns a JSON text that describes the form. A newtype has the form of its value, and a refinement type that of its base: the schema does not show the condition. A type that contains itself is a `ref` to its name, and a newtype that does has the kind `newtype`, a `JsonValue` has the kind `any`, and a type with an `impl` the kind `custom`.

## Names of fields

`#[name("userId")]` before a field gives it another name in written data. `Serialize`, `Deserialize`, `encode`, `decode_with` and `schema` use this name, and the program uses the name of the source.

```liyana
import std.io;
import std.json;

#[derive(Serialize, Deserialize, Debug)]
struct User {
    #[name("userId")]
    id: Int,
    #[name("first name")]
    first: String,
}

fn main() -> Int effects { io } capabilities { io } {
    // {"first name":"Ada","userId":7}
    match encode(User { id: 7, first: "Ada" }) {
        Ok(json) => println_str(json.raw),
        Err(_) => (),
    };
    0
}
```

- The attribute stands before a field of a struct or of a variant with `{ .. }`. It takes one text that is not empty (`E1396`).
- Two fields with one name are an error (`E1395`). The names of two fields can change places.
- **A text with the name of the source is not read.** The field is missing then. To read old texts, write an `impl`.
- `Debug` shows the name of the source, because it is for the programmer.
- On anything else than a field with a name, such as a variant or a tuple struct, the attribute is `E1376`.

## Reading

| Error | When |
|---|---|
| `MissingField(path)` | A field of a struct is not there, or the `tag` or the `value` of an enum. |
| `InvalidType(path)` | The JSON has another kind, or the number does not fit into the type. |
| `InvalidNumber(path)` | An integer has a fraction or is too large for 64 bits (128 for `Int128` and `UInt128`), or a float is out of range. |
| `UnknownVariant(path, text)` | No variant has the name. The text names it and the variants: `unknown variant 'Cirle', expected 'Circle' or 'Square'`. |
| `InvalidInput(path)` | The `invariant` of a struct or the condition of a type is false, a key is in an object twice, or the value is nested deeper than 128 levels (`LIYANA_RT_LIMIT_JSON_DEPTH`). |

- **The path says where the error is.** It has the names of the text:

  | Path | Place |
  |---|---|
  | `notes[2].title` | the field `title` of the third item in the field `notes` |
  | `shapes[0].tag`, `shape.value.radius` | the name of a variant, and a field of its payload |
  | `pair.0` | the first part of a tuple |
  | `scores.anna`, `scores["first name"]` | the entry of a map. A name with other characters than ASCII letters, digits and `_` has quotes and the escapes of JSON. |
  | (empty) | the whole value |

  A name has at most 64 bytes and a path about 512, and `...` stands for the rest. So the path is safe for a log, also when the names come from outside. It never has a value of the text. The functions for one step, such as `decode_int` and `object_get`, know no place: their path is empty.
- **An error costs, and no error costs nothing.** The path is made only when something is wrong.
- **Other fields are no error.** So a program can read what a newer one wrote with more fields. A field that is new in the program is `MissingField` in an older text.
- **A variant can also be a number**, its place in the declaration. Older versions of `std.json` wrote numbers. **They cannot read the names** that this version writes: update the programs that read first. The [migration guide](../json-migration.md) has the other changes.
- **Renaming a field or a variant changes the form**, and moving it does not. A renamed field keeps the form with `#[name("..")]` and the old name.
- **One pass.** The program reads a text into a type and checks it at the same time. This is fastest for the text that `to_json` writes, with the fields in the order of the declaration. After an error, and for a type that has an `invariant` or an `impl Deserialize` in it, the program checks the whole text first and then reads it. So your code never runs for a text that is no JSON.
- **No half value.** After an error, or a panic in an `impl`, the parts that were read are released, and their `drop` does not run.

Values that are nested too deep are `Err(InvalidInput(path))` for `encode` and `to_json`, too, and no end of the program.

## An `impl` for a form of its own

```liyana
import std.io;
import std.json;

struct Celsius { degrees: Float }

impl Serialize[Celsius] {
    fn to_json(self: Celsius) -> Result[JsonValue, JsonError] {
        Ok(encode_float(self.degrees))
    }
}

impl Deserialize[Celsius] {
    fn from_json(value: JsonValue) -> Result[Celsius, JsonError] {
        Ok(Celsius { degrees: decode_float(value)? })
    }
}

#[derive(Serialize, Deserialize)]
struct Reading { place: String, value: Celsius }

fn main() -> Int effects { io } capabilities { io } {
    // {"place":"roof","value":21.5}
    match encode(Reading { place: "roof", value: Celsius { degrees: 21.5 } }) {
        Ok(json) => println_str(json.raw),
        Err(_) => (),
    };
    0
}
```

- **The `impl` counts everywhere**: in a derived type, in a `Vec`, and for `encode` and `decode_with`.
- **Write both or none.** `from_json` reads what `to_json` writes. A derive next to one of them is `E1360`, and the direction without an `impl` has no form (`E1319`, `E1359`).
- An `impl` can fail: its error is the result of the whole call, with the path of the value before the path of the error. `Err(InvalidInput("day"))` for the second item of `dates` arrives as `InvalidInput("dates[1].day")`, and `Err(InvalidInput(""))` as `InvalidInput("dates[1]")`. `array_of`, `array_items`, `object_set` and `object_get` build and read the parts.

## Diagnostics

| Code | Meaning |
|---|---|
| `E1319` | `encode`, `decode_with` or `schema` with a type without a JSON form, also through a generic function. The help names the part and the reason. |
| `E1359` | `Serialize` or `Deserialize` is derived, and a field or payload does not have it. |
| `E1360` | One of the two is derived, and the other one has an `impl`. |
| `E1395`, `E1396` | Two fields have one [name](#names-of-fields), or `#[name(..)]` is not one text. |
| `E1351` | The trait is derived and has an `impl`. |
| `E1228`, `E1218`, `E1258` | `to_json`, `from_json` or a bound with a type that has no such trait. The help shows the derive and the `impl`. |

Examples: [`json_derive.liy`](../../examples/data/json_derive.liy), [`json_derive_invalid.liy`](../../examples/data/json_derive_invalid.liy), [`json_checked_decoding.liy`](../../examples/data/json_checked_decoding.liy), [`json_field_names.liy`](../../examples/data/json_field_names.liy), [`json_field_names_invalid.liy`](../../examples/data/json_field_names_invalid.liy).
