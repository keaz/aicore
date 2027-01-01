# Fixed-Width Primitives Migration Guide

*For users of Liyana.*

This guide covers practical migration from `Int`/`Float` usage to fixed-width primitives:

- `Int8`, `Int16`, `Int32`, `Int64`, `Int128`
- `UInt8`, `UInt16`, `UInt32`, `UInt64`, `UInt128`
- `ISize`, `USize` (`UInt` alias)
- `Float32`, `Float64` (`Float` alias to `Float64`)

`Int` remains available as the general integer type (signed 64-bit range in current backend/runtime).

## Migration rules

1. Use fixed-width API contracts where width/sign matters (wire formats, byte-oriented APIs, protocol fields).
2. Keep positions/offsets/count-style indices as `Int` unless an API explicitly requires a fixed-width type.
3. Prefer literal suffixes (`1u8`, `42i16`, `7u32`) at protocol boundaries for readability and deterministic typing.
4. Expect only lossless implicit conversions; narrowing/sign-changing assignments are rejected.
5. Use explicit float width (`Float32` vs `Float64`) at ABI/protocol boundaries; keep `Float` where compatibility with existing `Float64` APIs is intended.

## Wave 1 migration contract (`#317`, `#320`)

- Current behavior:
  - Fixed-width families are available up to 64-bit (`Int64`/`UInt64`).
  - Explicit conversions use `as` (lossless) and the `checked_to_*` / `saturating_to_*` / `wrapping_to_*` / `to_f32` / `to_f64` methods (#456). `std.numeric` holds the big-number types (`BigInt`, `BigUInt`, `Decimal`), not fixed-width conversions.
- Target behavior:
  - Add `Int128`/`UInt128` for explicit 128-bit storage and arithmetic boundaries.
  - Keep `Int` unchanged as the general signed 64-bit integer.
  - State overflow/conversion policy at numeric boundaries with the conversion methods.

Migration guidance for Wave 1:

1. Use `Int128`/`UInt128` only at boundaries that require >64-bit range (ledger ids, hash-partition counters, high-range protocol values).
2. Keep existing `Int`/`Int64` signatures where 64-bit range is sufficient to avoid unnecessary ABI churn.
3. Move risky conversion points to explicit conversion methods (`value.checked_to_u32()`, `value.saturating_to_i16()`, `value.wrapping_to_u8()`) rather than relying on implicit boundary checks.
4. Keep deterministic policy at call sites:
   - checked conversion path for fallible narrowing/sign-change
   - saturating path where upper/lower clamp is business-correct
   - wrapping path only where modular arithmetic is intentionally required

Canonical Wave 1 examples for CI wiring:

- `examples/types/int128_counter.liy` (literals and operators of `Int128`)
- `examples/types/u128_id_roundtrip.liy` (the largest `UInt128`, and one above the range of 64 bits)
- `examples/types/bigint_factorial.liy` (`BigInt` of `std.numeric`)
- `examples/types/decimal_invoice_total.liy` (`Decimal` of `std.numeric`)

## Wave 2A size-family contract (`#318`)

- `ISize` and `USize` are deterministic 64-bit integer families in type-checking and codegen lowering.
- `UInt` is a source-level alias of `USize`.
- Implicit conversions remain lossless-only:
  - `UInt32 -> USize` is allowed.
  - `USize -> Int` is rejected.
  - `Int -> ISize` is allowed (same signed 64-bit range).
- Operator rules remain exact-kind:
  - `USize` and `UInt` are treated as the same kind.
  - `ISize` and `Int` remain distinct operator kinds.

Canonical Wave 2A examples for CI wiring:

- `examples/types/uint_counter_policy.liy` (`UInt` is an alias of `USize`)
- `examples/types/usize_indexing.liy` (parameters and results of the type `USize`)

## Wave 2B float-width contract (`#319`)

- `Float32` and `Float64` are explicit float primitives.
- `Float` remains a compatibility alias of `Float64`.
- Literal policy:
  - unsuffixed float literals default to `Float` (`Float64`)
  - `f32`/`f64` suffixes explicitly set float width
  - expected-type context may narrow unsuffixed literals to `Float32`
- Mixed-width float operators remain deterministic:
  - `Float32` with `Float64`/`Float` is rejected in arithmetic/equality/comparison
  - `Float` and `Float64` are treated as the same kind (alias canonicalization)
- Integer/float implicit coercions are still not introduced.

Canonical Wave 2B examples for CI wiring:

- `examples/types/float32_float64_precision.liy` (precision and alias behavior across float widths)
- `examples/types/float_ffi_contract.liy` (extern ABI signature contract for `Float32` vs `Float64`/`Float`)

## Wave 5A numeric adoption matrix (`#330`)

- Human-readable matrix: `docs/maintainer/numeric-api-adoption-wave5.md`.
- Machine-readable matrix: `docs/maintainer/numeric-api-adoption-wave5.json`.
- Wave 5A policy categories:
  - counts/lengths/capacity/index -> `USize` or explicit unsigned fixed-width wrappers
  - protocol fields/frame lengths/ports/codes -> fixed-width unsigned domains
  - float math/serde/format -> explicit `Float32`/`Float64` policy with `Float` compatibility alias
- Follow-up rollout mapping:
  - `#331`: count/length/capacity/index wrappers and boundary conversions
  - `#332`: protocol field/frame length/port/code domain migration
  - `#333`: float math/serde/format width normalization and wrapper surfaces

## Wave 5D command-style contract (`#333`)

Wave 5D standardizes canonical targeted test commands for numeric adoption work:

- Canonical suite command: `cargo test --locked --test <target> ...`
- Canonical exact-case command: `cargo test --locked --test <target> -- --exact <case_name>`
- Canonical ignored-case command: `cargo test --locked --test <target> -- --ignored`

Command-style guard references (tracking only; `#329` state is unchanged):

- `#329` guard checks should detect ambiguous/non-canonical filtered invocations that do not anchor on `--test <target>`.
- Guard command: `make test-command-style-guard` (`python3 scripts/ci/test_command_style_guard.py`)
- Anti-pattern: unanchored name-filter invocations that omit `--test <target>`.

Wave 5D examples:

- `examples/data/wave5_numeric_end_to_end.liy`
- `examples/data/wave5_migration_buffer_u32.liy`

## Net endpoint/port migration (`#332`, Wave 5C)

Before (legacy string endpoint API):

```liyana
import std.net;

fn connect_legacy(timeout_ms: Int) -> Result[TcpStream, NetError] effects { net } capabilities { net } {
    net.tcp_connect("127.0.0.1:8080", timeout_ms)
}
```

After (typed host/port wrapper API with compatibility bridge retained):

```liyana
import std.net;

fn connect_typed(timeout_ms: Int) -> Result[TcpStream, NetError] effects { net } capabilities { net } {
    net.tcp_connect_host_port("127.0.0.1", 8080u16, timeout_ms)
}

fn listen_typed() -> Result[TcpListener, NetError] effects { net } capabilities { net } {
    net.tcp_listen_host_port("0.0.0.0", 8080u16)
}
```

Wave 5C ABI/compatibility contract:

- Runtime net boundary remains `addr: String`; wrappers do not change runtime ABI shape.
- Typed wrappers (`*_host_port`, `*_local_endpoint`, parse/format helpers) perform deterministic checked conversion only.
- Invalid endpoint strings and out-of-range ports are rejected deterministically as typed errors.
- Existing `tcp_connect(addr: String, ...)`, `tcp_listen(addr: String)`, and `udp_bind(addr: String)` remain compatibility entrypoints during migration.

## Buffer API migration (`std.buffer`)

Before (typed payloads, but capacity/cursor/count still `Int`):

```liyana
import std.buffer;

fn main() -> Int {
    let buf = new_buffer(16);
    let _w = buf_write_u32_be(buf, 512u32);
    let cursor = buf_position(buf);        // Int cursor surface
    let _s = buf_seek(buf, cursor);        // Int offset contract
    let remaining = buf_remaining(buf);    // Int count contract
    let _r = buf_read_bytes(buf, remaining);
    0
}
```

After (Wave 5B wrapper adoption for capacity/cursor/count domains):

```liyana
import std.buffer;

fn read_u32_or(v: Result[UInt32, BufferError], fallback: UInt32) -> UInt32 {
    match v {
        Ok(x) => x,
        Err(_) => fallback,
    }
}

fn main() -> Int {
    let buf = match new_buffer_u32(16u32) {
        Ok(value) => value,
        Err(_) => return -1,
    };
    let _w = buf_write_u32_be(buf, 512u32);
    let _p = buf_patch_u32_be(buf, 0, 1024u32); // patch offsets remain Int-compatible
    let cursor = read_u32_or(buf_position_u32(buf), 0u32);
    let _s = buf_seek_u32(buf, cursor);
    let remaining = read_u32_or(buf_remaining_u32(buf), 0u32);
    let _r = buf_read_bytes_u32(buf, remaining);
    0
}
```

Wave 5B conversion policy notes:

- Keep legacy `Int` APIs (`new_buffer`, `buf_seek`, `buf_read_bytes`, etc.) for compatibility during incremental migration.
- Prefer `_u32` wrappers for new protocol/count/cursor paths: `new_buffer_u32`, `new_growable_buffer_u32`, `buf_position_u32`, `buf_remaining_u32`, `buf_seek_u32`, `buf_read_bytes_u32`, `buf_size_u32`, and `buf_slice_u32`.
- Wrapper conversion failures are deterministic and return `BufferError::InvalidInput`:
  - `Int -> UInt32`: negative or out-of-range values are rejected.
  - `UInt32 -> Int` (runtime bridge path): values above the runtime compatibility ceiling are rejected.

## Bytes API migration (`std.bytes`)

Before (rejected today with `E1214`, because `from_byte_values` takes `Vec[UInt8]`):

```liyana error=E1214
import std.bytes;
import std.vec;

fn legacy_payload() -> Result[Bytes, BytesError] {
    let mut raw: Vec[Int] = vec.new_vec();
    raw = vec.push(raw, 65);
    raw = vec.push(raw, 66);
    bytes.from_byte_values(raw)
}
```

After:

```liyana
import std.bytes;
import std.vec;

fn typed_payload() -> Result[Bytes, BytesError] {
    let mut raw: Vec[UInt8] = vec.new_vec();
    raw = vec.push(raw, 65u8);
    raw = vec.push(raw, 66u8);
    bytes.from_byte_values(raw)
}
```

Also updated:

- `bytes.byte_at(data, index)` returns `Result[UInt8, BytesError]`
- `bytes.to_byte_values(data)` returns `Vec[UInt8]`
- `bytes.find_byte(data, value)` takes `UInt8`

## Protocol/process example

Scenario: process emits a one-byte status code in stdout.

Before (rejected today with `E1204`, because `to_byte_values` returns `Vec[UInt8]` and type arguments do not widen):

```liyana error=E1204
import std.proc;
import std.bytes;
import std.string;
import std.vec;

fn status_code(out: ProcResult) -> Int {
    let payload = string_to_bytes(out.stdout);
    let values: Vec[Int] = bytes.to_byte_values(payload);
    match vec.get(values, 0) {
        Some(v) => v,
        None => -1,
    }
}
```

After:

```liyana
import std.proc;
import std.bytes;
import std.string;

fn status_code(out: ProcResult) -> Int {
    let payload = string_to_bytes(out.stdout);
    match bytes.byte_at(payload, 0) {
        Ok(code) => if code == 1u8 { 1 } else { 0 },
        Err(_) => -1,
    }
}
```

## Diagnostic expectations during migration

- `E1204`: assignment/argument/return mismatch, including out-of-range expression literals.
- `E1230`: arithmetic/bitwise/shift integer kind mismatch.
- `E1231`: equality integer kind mismatch.
- `E1232`: comparison integer kind mismatch.
- `E1234`: out-of-range integer literal in pattern context.
