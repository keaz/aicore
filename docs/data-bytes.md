# Bytes data API

*For users of Liyana.*

`std.bytes` provides binary-safe payload handling for filesystem and networking APIs.

## Core type

`Bytes` is the standard payload container:

```liyana
struct Bytes {
  data: String,
}
```

Use constructors/helpers from `std.bytes`:

- `empty() -> Bytes`
- `from_string(s: String) -> Bytes`
- `byte_len(data: Bytes) -> Int`
- `byte_at(data: Bytes, index: Int) -> Result[UInt8, BytesError]`
- `byte_slice(data: Bytes, start: Int, end: Int) -> Result[Bytes, BytesError]`
- `find_byte(data: Bytes, value: UInt8) -> Option[Int]`
- `starts_with(data: Bytes, prefix: Bytes) -> Bool`
- `ends_with(data: Bytes, suffix: Bytes) -> Bool`
- `compare_bytes(a: Bytes, b: Bytes) -> Int`
- `from_byte_values(values: Vec[UInt8]) -> Result[Bytes, BytesError]`
- `to_byte_values(data: Bytes) -> Vec[UInt8]`
- `concat(left: Bytes, right: Bytes) -> Bytes`
- `is_valid_utf8(data: Bytes) -> Bool`
- `to_string(data: Bytes) -> Result[String, BytesError]`
- `to_string_lossy(data: Bytes) -> String`

`to_string` preserves strict UTF-8 semantics (`InvalidUtf8` on invalid sequences).
`to_string_lossy` always returns text and replaces invalid sequences.

Indexing/slicing semantics:
- `byte_at` returns `Err(InvalidInput)` for out-of-bounds indexes.
- `byte_slice` uses half-open ranges `[start, end)` and returns `Err(InvalidInput)` for invalid ranges.
- `from_byte_values` accepts `Vec[UInt8]`; byte-range validation is enforced by the element type.
- `compare_bytes` returns `-1`, `0` or `1` for less than, equal or greater than. The first differing byte decides, in unsigned order from 0 to 255. A shorter prefix comes first. Zero bytes count, and neither input needs to be valid UTF-8.
- `concat` and `to_byte_values` copy the bytes in one step, and `find_byte` stops at the first byte that it finds. To work through many bytes, one of these is faster than a loop with `byte_at`.

Boundary example:

```liyana
import std.bytes;
import std.vec;

fn boundary_payload() -> Bytes {
  let mut raw: Vec[UInt8] = vec.new_vec();
  raw = vec.push(raw, 0u8);
  raw = vec.push(raw, 255u8);
  match bytes.from_byte_values(raw) {
    Ok(v) => v,
    Err(_) => bytes.empty(),
  }
}
```

The `u8` suffix (`255u8`) states the element type. A plain literal (`vec.push(raw, 255)`) also builds here, because `raw` is declared `Vec[UInt8]`. A plain literal passed to a `UInt8` parameter takes that type too (`bytes.find_byte(data, 10)`, `buffer.buf_write_u8(buf, 255)`), and one out of range is `E1204`.

## Filesystem byte APIs

`std.fs` byte APIs remain `Bytes`-typed at the public boundary:

- `read_bytes(path: String) -> Result[Bytes, FsError]`
- `write_bytes(path: String, content: Bytes) -> Result[Bool, FsError]`
- `append_bytes(path: String, content: Bytes) -> Result[Bool, FsError]`

These functions convert between `Bytes` and runtime string payload intrinsics internally, so call sites stay binary-oriented while runtime dispatch remains intrinsic-backed.

## Networking byte APIs

`std.net` byte payload APIs:

- `tcp_send(handle: Int, payload: Bytes) -> Result[Int, NetError]`
- `tcp_recv(handle: Int, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError]`
- `udp_send_to(handle: Int, addr: String, payload: Bytes) -> Result[Int, NetError]`
- `async_tcp_send_submit(handle: Int, payload: Bytes) -> Result[AsyncIntOp, NetError]`
- `async_wait_string(op: AsyncStringOp, timeout_ms: Int) -> Result[Bytes, NetError]`

Like fs byte APIs, these wrappers keep `Bytes` in stdlib-facing signatures and bridge to intrinsic string payload contracts internally.

## Examples

- `examples/data/bytes_api_roundtrip.liy`
- `examples/data/net_bytes_pipeline.liy`
- `examples/data/bytes_random_access.liy`
