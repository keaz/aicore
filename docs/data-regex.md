# Data/Text Runtime Index (`std.regex` and related data modules)

This page preserves the `std.regex` API contract implemented for `[DT-T1] std regex engine integration` and acts as a compatibility index for the broader data/text stack.

For the focused DT stack guides (regex/json/serde/url/http/datetime + cookbook), see:

- `docs/data-text/README.md`
- `docs/data-text/cookbook.md`

## Regex module surface

```aic fragment
module std.regex;

enum RegexError {
    InvalidPattern,
    InvalidInput,
    NoMatch,
    UnsupportedFeature,
    TooComplex,
    Internal,
}

struct Regex {
    pattern: String,
    flags: Int,
}

struct RegexMatch {
    full: String,
    groups: Vec[String],
    start: Int,
    end: Int,
}
```

Public APIs:

- `compile(pattern: String) -> Result[Regex, RegexError]`
- `compile_with_flags(pattern: String, flags: Int) -> Result[Regex, RegexError]`
- `is_match(regex: Regex, text: String) -> Result[Bool, RegexError]`
- `find(regex: Regex, text: String) -> Result[String, RegexError]`
- `captures(regex: Regex, text: String) -> Result[Option[RegexMatch], RegexError]`
- `find_all(regex: Regex, text: String) -> Result[Vec[RegexMatch], RegexError]`
- `replace(regex: Regex, text: String, replacement: String) -> Result[String, RegexError]`

## Flags

`flags` is a deterministic bitmask:

- `no_flags() -> Int`: `0`
- `flag_case_insensitive() -> Int`: `1`
- `flag_multiline() -> Int`: `2`
- `flag_dot_matches_newline() -> Int`: `4`

Behavior notes:

- Unknown bits produce `Err(InvalidInput)`.
- `flag_multiline() + flag_dot_matches_newline()` is currently unsupported and returns `Err(UnsupportedFeature)`.
- Matching uses POSIX ERE semantics in the runtime. `.`, a list such as `[é]` and `flag_case_insensitive` work with the characters of UTF-8, and `[[:alpha:]]` has the letters of all languages. This needs one of the locales `C.UTF-8`, `UTF-8` and `en_US.UTF-8` on the computer. Without one, they work with single bytes.
- `\b`, `\<` and `[[:<:]]` are not part of POSIX. The system decides whether they work.

## Error model

- `InvalidPattern`: regex compile failure (`regcomp` style syntax errors).
- `InvalidInput`: invalid flags, or a pattern or a text with a zero byte. The functions of the system stop at such a byte, so the rest would be ignored. A replacement can have one.
- `NoMatch`: `find` has no match.
- `UnsupportedFeature`: unsupported flag combinations or unsupported host runtime.
- `TooComplex`: runtime allocation/engine complexity boundary.
- `Internal`: unexpected runtime failure.

## Runtime behavior

- `compile*` validates pattern + flags and returns a `Regex` value if successful.
- `is_match` returns `Ok(true|false)`; no-match is not an error.
- `find` returns the first matched substring or `Err(NoMatch)`.
- `captures` returns first match details as `Ok(Some(RegexMatch { full, groups, start, end }))`; `groups` is ordered by capture index and excludes the full match; no-match is `Ok(None())`.
- `find_all` returns all matches in the order of the text; no-match is `Ok(Vec[])`. `^` matches at the start of the text, or of a line with `flag_multiline`, and not again after each match. An empty match counts, except directly after another match.
- `start` and `end` of a `RegexMatch` are byte indexes, like the result of `string.index_of`. Use them with `byte_substring` of `std.bytes`, because `string.substring` counts characters.
- `replace` replaces only the first match; if no match, original text is returned.

## Example

- `examples/data/log_parse_regex.aic`
- `examples/data/regex_capture_groups.aic`

## Compatibility appendices

The remaining sections are cross-module notes retained for compatibility with older doc links. New work should start from `docs/data-text/README.md`.

## Serde Derive Lite (`std.json`) - DT-T3

This section documents the derive-like ADT JSON support added for `[DT-T3] Serde derive lite for ADTs`.

### Public APIs

```aic fragment
fn encode[T](value: T) -> Result[JsonValue, JsonError]
fn decode_with[T](value: JsonValue, marker: Option[T]) -> Result[T, JsonError]
fn schema[T](marker: Option[T]) -> Result[String, JsonError]
```

Notes:

- `decode_with` and `schema` use `Option[T]` markers to disambiguate target types in the current IR/codegen model.
- Marker value is typically `None()` with an explicit marker type annotation.
- [JSON Forms of Types](reference/json.md) has the forms, the types without one (`E1319`), and the traits `Serialize` and `Deserialize`.

### Derived wire format

- Structs are encoded as JSON objects keyed by field names.
- Enums are objects with two keys:
  - `"tag"` stores the name of the variant (`String`)
  - `"value"` stores payload JSON (`null` for no-payload variants)
- A `Vec` is an array, and a `Map` with `String` keys is an object.

### Deterministic ordering contract

- Struct field schema entries are emitted in lexicographic field-name order.
- The entries of a map are in the order of the keys.
- Runtime object writes remain deterministic (object keys canonically sorted by runtime object builder).
- Schema strings are deterministic across runs for identical sources.

### Versioning diagnostics

`decode_with` emits stable `JsonError` values for common wire/schema drift:

- `MissingField` when required struct fields or enum keys are absent.
- `UnknownVariant` for a tag that names no variant. Its text names the variants.
- `InvalidType` for incompatible payload kinds, and for a tag that is a number without a variant.
- `InvalidInput` for a struct whose `invariant` is false, for a key that is in an object twice, and for a value that is nested too deep.

### Example

See `examples/data/serde_models.aic`, `examples/data/json_derive.aic` and `examples/data/json_checked_decoding.aic`.

## URL + HTTP Types (`std.url`, `std.http`) - DT-T4

This section documents `[DT-T4] URL and HTTP types and parsers`.

### URL module (`std.url`)

Core types:

- `UrlError`: `InvalidUrl`, `InvalidScheme`, `InvalidHost`, `InvalidPort`, `InvalidPath`, `InvalidInput`, `Internal`
- `UrlView`: `{ scheme, host, port: Option[UInt16], path, query, fragment }`

Public APIs:

- `parse(text: String) -> Result[UrlView, UrlError]`
- `normalize(url: UrlView) -> Result[String, UrlError]`
- `net_addr(url: UrlView) -> Result[String, UrlError]`
- `has_explicit_port(url: UrlView) -> Bool`

Behavior:

- `parse` validates an RFC-style subset: `scheme://authority/path?query#fragment`.
- Host and scheme normalization is deterministic (`normalize` lowercases both).
- Default ports are elided in normalized output (`http:80`, `https:443`).
- Public URLs model explicit ports as `Option[UInt16]`; runtime sentinel (`-1`) is bridged internally.
- `net_addr` returns `host:port`, filling default ports for `http`/`https` when absent.

### HTTP module (`std.http`)

Core types:

- `HttpError`: `InvalidMethod`, `InvalidStatus`, `InvalidHeaderName`, `InvalidHeaderValue`, `InvalidTarget`, `InvalidInput`, `Internal`
- `HttpMethod`: `Get|Head|Post|Put|Patch|Delete|Options`
- `HttpHeader`, `HttpRequest`, `HttpResponseView` (`status: UInt16`)

Public APIs:

- `parse_method(text: String) -> Result[HttpMethod, HttpError]`
- `method_name(method: HttpMethod) -> Result[String, HttpError]`
- `status_reason(status: UInt16) -> Result[String, HttpError]`
- `validate_header(name: String, value: String) -> Result[Bool, HttpError]`
- `validate_target(target: String) -> Result[Bool, HttpError]`
- `header(name: String, value: String) -> Result[HttpHeader, HttpError]`
- `request(method, target, headers, body) -> Result[HttpRequest, HttpError]`
- `response(status, headers, body) -> Result[HttpResponseView, HttpError]`

Behavior:

- Method parsing is strict and deterministic (`TRACE` returns `InvalidMethod`).
- Status validation enforces `100..599`; known status phrases are stable.
- Header validation enforces token-safe names and control-free values.
- Request-target validation accepts origin-form (`/path`) and absolute-form URLs.

### Runtime Integration

- URL parsing/normalization and HTTP validators are runtime-backed intrinsics lowered by the Rust code generator (`src/codegen/`).
- `std.url.net_addr` is designed for direct use with `std.net` APIs (for example `tcp_listen`/`tcp_connect` address input).

### Example

See `examples/data/http_types.aic`.

## Date Time Formatting and Parsing (`std.time`) - DT-T5

Core types:

- `TimeError`: `InvalidFormat`, `InvalidDate`, `InvalidTime`, `InvalidOffset`, `InvalidInput`, `Internal`
- `DateTime`: `{ year, month, day, hour, minute, second, millisecond, offset_minutes }`

Public APIs:

- `parse_rfc3339(text: String) -> Result[DateTime, TimeError]`
- `parse_iso8601(text: String) -> Result[DateTime, TimeError]`
- `format_rfc3339(value: DateTime) -> Result[String, TimeError]`
- `format_iso8601(value: DateTime) -> Result[String, TimeError]`

Behavior:

- RFC3339 parsing requires timezone (`Z` or `+/-HH:MM`) and `T` separator.
- ISO8601 parser accepts date-only and timezone-optional forms.
- Formatter output is deterministic with millisecond precision.

Example:

- `examples/data/audit_timestamps.aic`
