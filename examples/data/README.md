# Data Examples

This directory contains runnable examples for the data/text runtime surface.
Use these as the canonical entrypoint when checking `std.regex`, `std.json`, `std.time`, and `std.bytes` behavior.

## Index

- Regex and text parsing: `log_parse_regex.aic`, `regex_capture_groups.aic`, `string_unicode_case_trim.aic`
- Text: `string_ops.aic` (search, split, trim, replace and read numbers), `string_comparison_eq_ne.aic` (`==` and `!=`), `template_literals.aic` (values in a text, and how to write a brace), `char_ops.aic` (kinds of characters, and their numbers), `string_encoding.aic` (text to bytes and back), `join_module_qualification.aic` (`string.join` and `path.join` in one program)
- JSON and config shaping: `config_json.aic`, `serde_models.aic`, `serde_negative_cases.aic`, `json_checked_decoding.aic`, `ingest_transform_emit.aic`
- [Read and update many JSON fields in one map](json_dynamic_fields.aic)
- JSON of your own types: `json_derive.aic` (`#[derive(Serialize, Deserialize)]`, and an `impl` for a form of its own), `json_field_names.aic` (other names in the text, and errors that name the wrong part)
- JSON programs with errors on purpose: `json_derive_invalid.aic`, `json_field_names_invalid.aic`, `json_handles_invalid.aic` (types without a JSON form, such as an open file)
- Addresses: `address_parts.aic` (the parts of an address), `net_typed_endpoint_u16.aic` (host and port as one text, and ports that are too large)
- Timestamp and byte workflows: `audit_timestamps.aic`, `time_utils.aic`, `bytes_api_roundtrip.aic`, `bytes_random_access.aic`, `broken_text.aic`, `net_bytes_pipeline.aic`, `buffer_untyped_literals.aic` (write numbers of one, two and more bytes into a buffer)
- Text of numbers: `float_ops.aic`, `float_text.aic` (the shortest text that reads back, and what `parse_float` takes), `float_digits.aic` (a chosen number of digits, as in a table of prices)
- Numbers: `math_ops.aic` (`abs`, `min`, `pow`, `sqrt` and rounding), `math_functions.aic` (logarithms, angles, and what happens at the limits)
- Collections and numeric helpers: `vec_algorithms.aic`, `vec_ops.aic`, `deque_workloads.aic`, `set_ops.aic`, `map_headers.aic`
- Maps with other types: `map_bool_values.aic`, `map_u64_values.aic`, `map_bytes_and_u64_keys_values.aic`
- `generic_map_keys.aic`: struct and enum keys, `Vec`, function and `dyn` values, and the order of the entries; `generic_map_keys_invalid.aic` shows the errors
- Errors at run time: `data_stack_negative_cases.aic` gives wrong text to `std.regex`, `std.json` and `std.time`, and reads the error of each. The program itself has no errors
- A small program from the beginning to the end: `word_count.aic` counts how often each word is in a text, with two tests in the same file
- End-to-end demonstrations: `binary_protocol.aic`, `bitwise_protocol.aic`, `wave5_numeric_end_to_end.aic`, `wave5_migration_buffer_u32.aic`

## Validation

Most examples are runnable with:

```bash
cargo run --quiet --bin liyana -- run examples/data/<example>.aic
```

Negative cases are documented inline and should be checked with `liyana check` when the example is meant to fail.
