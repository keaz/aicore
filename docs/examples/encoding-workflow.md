# String Encoding Workflow (Wire Protocols)

This workflow demonstrates deterministic UTF-8 validation and lossy decoding for byte-oriented protocol payloads.

## APIs Used

- `string_to_bytes(s: String) -> Bytes`
- `bytes_to_string(data: Bytes) -> Result[String, EncodingError]`
- `bytes_to_string_lossy(data: Bytes) -> String`
- `is_valid_utf8(data: Bytes) -> Bool`
- `byte_length(s: String) -> Int`
- `is_ascii(s: String) -> Bool`

`EncodingError` includes:

- `InvalidSequence`
- `UnsupportedEncoding`
- `BufferTooSmall`

## Runnable Example

- `examples/data/string_encoding.liy`

Run:

```bash
cargo run --quiet --bin liyana -- run examples/data/string_encoding.liy
```

Expected output: `42`.

## Failure Example (Deterministic Diagnostics)

```liyana error=E4006
import std.string;

fn main() -> Int {
    let _value = repeat("ab", -1);
    0
}
```

`liyana check` reports that the call breaks the clause of `repeat`:

```text
error[E4006]: 'repeat' requires `count >= 0`, but `count` is `-1` here
```

When only the running program knows the count, the program panics with `requires failed in repeat`.
