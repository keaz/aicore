# Hermetic build manifest example

Build with deterministic metadata and optional hash verification:

```bash
liyana build examples/e7/cli_smoke.aic \
  -o target/e7/cli_smoke.hermetic \
  --manifest target/e7/build.json \
  --verify-hash <expected-sha256>
```

Without `--manifest`, `liyana build` writes no manifest.

The manifest contains:

- `input_path`
- `output_path`
- `output_sha256`
- `content_addressed_artifact_path`
- `artifact_kind`
- `target`
- `static_link`

The paths start at the folder of the manifest: `output_path` is `cli_smoke.hermetic` here. So the manifest has no path of the machine.

`content_addressed_artifact_path` points to a materialized content-addressed copy under:

```text
<output-parent>/.liyana/artifacts/<artifact-kind>/<sha256>/<output-filename>
```
