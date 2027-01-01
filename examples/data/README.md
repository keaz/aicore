# Data Examples

This directory contains runnable examples for the data/text runtime surface.
Use these as the canonical entrypoint when checking `std.regex`, `std.json`, `std.time`, and `std.bytes` behavior.

## Index

- Regex and text parsing: `log_parse_regex.liy`, `regex_capture_groups.liy`, `string_unicode_case_trim.liy`
- Text: `string_ops.liy` (search, split, trim, replace and read numbers), `string_comparison_eq_ne.liy` (`==` and `!=`), `template_literals.liy` (values in a text, and how to write a brace), `char_ops.liy` (kinds of characters, and their numbers), `string_encoding.liy` (text to bytes and back), `join_module_qualification.liy` (`string.join` and `path.join` in one program)
- JSON and config shaping: `config_json.liy`, `serde_models.liy`, `serde_negative_cases.liy`, `json_checked_decoding.liy`, `ingest_transform_emit.liy`
- [Read and update many JSON fields in one map](json_dynamic_fields.liy)
- JSON of your own types: `json_derive.liy` (`#[derive(Serialize, Deserialize)]`, and an `impl` for a form of its own), `json_field_names.liy` (other names in the text, and errors that name the wrong part)
- JSON programs with errors on purpose: `json_derive_invalid.liy`, `json_field_names_invalid.liy`, `json_handles_invalid.liy` (types without a JSON form, such as an open file)
- Addresses: `address_parts.liy` (the parts of an address), `net_typed_endpoint_u16.liy` (host and port as one text, and ports that are too large)
- Timestamp and byte workflows: `audit_timestamps.liy`, `time_utils.liy`, `bytes_api_roundtrip.liy`, `bytes_random_access.liy`, `broken_text.liy`, `net_bytes_pipeline.liy`, `buffer_untyped_literals.liy` (write numbers of one, two and more bytes into a buffer)
- Text of numbers: `float_ops.liy`, `float_text.liy` (the shortest text that reads back, and what `parse_float` takes), `float_digits.liy` (a chosen number of digits, as in a table of prices)
- Numbers: `math_ops.liy` (`abs`, `min`, `pow`, `sqrt` and rounding), `math_functions.liy` (logarithms, angles, and what happens at the limits)
- Collections and numeric helpers: `vec_algorithms.liy`, `vec_ops.liy`, `deque_workloads.liy`, `set_ops.liy`, `map_headers.liy`
- Maps with other types: `map_bool_values.liy`, `map_u64_values.liy`, `map_bytes_and_u64_keys_values.liy`
- `generic_map_keys.liy`: struct and enum keys, `Vec`, function and `dyn` values, and the order of the entries; `generic_map_keys_invalid.liy` shows the errors
- Errors at run time: `data_stack_negative_cases.liy` gives wrong text to `std.regex`, `std.json` and `std.time`, and reads the error of each. The program itself has no errors
- A small program from the beginning to the end: `word_count.liy` counts how often each word is in a text, with two tests in the same file
- End-to-end demonstrations: `binary_protocol.liy`, `bitwise_protocol.liy`, `wave5_numeric_end_to_end.liy`, `wave5_migration_buffer_u32.liy`

## Validation

Most examples are runnable with:

```bash
cargo run --quiet --bin liyana -- run examples/data/<example>.liy
```

Negative cases are documented inline and should be checked with `liyana check` when the example is meant to fail.
