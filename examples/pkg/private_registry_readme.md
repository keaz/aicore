# Private Registry Setup Example

This example shows a reproducible CI-friendly private registry flow.

## 1. Registry Config (`liyana.registry.json`)

```json
{
  "default": "public",
  "registries": {
    "public": { "path": "/tmp/liyana/public" },
    "private": {
      "path": "/tmp/liyana/private",
      "private": true,
      "token_env": "LIYANA_PRIVATE_TOKEN",
      "token_file": "/tmp/liyana/private.token",
      "mirrors": ["/tmp/liyana/private-mirror"]
    }
  },
  "scopes": {
    "corp/": "private"
  }
}
```

## 2. Publish

```bash
liyana pkg publish path/to/pkg --registry private --registry-config liyana.registry.json --token "$LIYANA_PRIVATE_TOKEN"
```

## 3. Install with Scope Routing

```bash
liyana pkg install corp/http_client@^1.2.0 --path path/to/app --registry-config liyana.registry.json
```

`corp/` packages resolve to `private`, while non-scoped packages use `public`.

## 4. Mirror Fallback

If the primary private registry path is unavailable or missing package metadata, `mirrors` are attempted in listed order.

## 5. Offline/CI Guidance

- Commit `liyana.toml`, `liyana.lock`, and `liyana.registry.json`.
- Keep secrets out of source control (`token_env` + CI secret injection).
- Use `liyana check --offline` / `liyana build --offline` after lockfile refresh.
