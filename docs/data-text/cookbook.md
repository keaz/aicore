# Data/Text Cookbook

*For users of AICore.*

This cookbook focuses on high-signal workflows that autonomous agents can implement without guessing runtime behavior.

## Workflow 1: Ingest -> Transform -> Emit

Goal: accept raw text logs, validate shape, normalize timestamp, and emit a structured JSON payload.

Reference implementation:

- `examples/data/ingest_transform_emit.aic`

Pattern:

1. Validate the input line shape using `std.regex` (`compile` + `is_match`).
2. Parse and normalize timestamp with `std.time.parse_rfc3339` + `std.time.format_iso8601`.
3. Build JSON object using `std.json.object_set` and emit with `std.json.stringify`.

## Workflow 2: Config Decode with Explicit Failure Surface

Goal: decode config JSON and preserve deterministic failure modes.

Reference implementations:

- Positive path: `examples/data/config_json.aic`
- Negative path: `examples/data/data_stack_negative_cases.aic`

Pattern:

1. Parse raw config with `std.json.parse`.
2. Pull keys with `object_get` and branch explicitly on:
   - `None()` (missing key)
   - `Some(value)` + `is_null(value)` (explicit null)
3. Decode into scalar types with `decode_*` and fail fast on `InvalidType`.
4. Emit deterministic output with `stringify` only after all fields validate.

## Workflow 3: Typed Model Serialization Contracts

Goal: keep model evolution deterministic and auditable.

Reference implementations:

- Positive ADT roundtrip: `examples/data/serde_models.aic`
- Compatibility negatives: `examples/data/serde_negative_cases.aic`
- Texts that are refused: `examples/data/json_checked_decoding.aic`

Pattern:

1. Encode model via `encode[T]`.
2. Persist/send with `stringify`.
3. Decode with explicit marker type: `let marker: Option[T] = None(); decode_with(value, marker)`.
4. Gate changes with `schema[T](marker)` output and preserve variant order.

## Workflow 4: Address Gate

Goal: refuse a wrong address before the program uses the network.

Reference implementation: `examples/data/address_parts.aic`

Pattern:

1. Cut the text with `string.split_first`, and say which part is missing.
2. Read the host and the port with `net.net_parse_host_port`, which also knows IPv6 addresses in brackets.
3. Put the parts into a struct, and give this struct to the rest of the program and not the text.

## Workflow 5: Timestamp Normalization

Goal: normalize mixed producer timestamps into one deterministic format.

Reference implementation:

- `examples/data/audit_timestamps.aic`

Pattern:

1. Parse external producer timestamp (`parse_rfc3339` or `parse_iso8601`).
2. Convert to canonical text with `format_iso8601` or `format_rfc3339`.
3. Roundtrip parse the formatted value before persistence to prevent drift.
4. Branch explicitly on `TimeError` variants for observability.

## Reading characters in one pass

Use `for letter in char.chars(text)` with `import std.char;` to visit Unicode scalar values in order. A direct loop reads only as far as the current item, so `break` can skip the rest of a large input. See [the first column example](../../examples/data/char_traversal.aic).

Each `Char` is a scalar value. A combining accent counts separately and a four-byte emoji can be one scalar. Each malformed byte produces one replacement character, U+FFFD.

For a single lookup, `string.char_at(text, index)` returns an optional one-character string. Each lookup scans from the beginning. For repeated random access, use `let letters = char.chars(text);` once and index the resulting `Vec[Char]`.
