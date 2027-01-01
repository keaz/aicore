# Publish And Consume Packages

*For AI agents that write Liyana programs.*

## Create and publish a package (public registry)

```bash
mkdir -p /tmp/http_client/src
cat > /tmp/http_client/liyana.toml <<'TOML'
[package]
name = "http_client"
version = "1.2.0"
main = "src/main.liy"
TOML
cat > /tmp/http_client/src/main.liy <<'AIC'
module http_client.main;
fn get() -> Int { 42 }
AIC

liyana pkg publish /tmp/http_client --registry /tmp/liyana-registry
```

`liyana pkg publish` copies the folder of the package. It leaves out `.git`, `target` and the folders that `liyana` writes: `.liyana`, `.liyana-cache`, `.liyana-checkpoints`, `.liyana-replay` and `.liyana-sessions`. It leaves out the files `._*` of macOS and the source files whose names begin with a point. It also leaves out a file that `liyana build` wrote into the folder, such as `main` or `main.o`: `liyana build` keeps a copy with the same name and content in the folder `.liyana` next to it. Every other file goes into the registry. A program goes there too when its copy in `.liyana` is deleted.

The checksum counts `liyana.toml` and all source files that a published package has, so a build does not change it.

## Search and install into a consumer

```bash
mkdir -p /tmp/consumer/src
cat > /tmp/consumer/liyana.toml <<'TOML'
[package]
name = "consumer_app"
version = "0.1.0"
main = "src/main.liy"
TOML
cat > /tmp/consumer/src/main.liy <<'AIC'
module consumer_app.main;
import http_client.main;
fn main() -> Int { http_client.main.get() }
AIC

liyana pkg search http --registry /tmp/liyana-registry
liyana pkg install http_client@^1.0.0 --path /tmp/consumer --registry /tmp/liyana-registry
liyana check /tmp/consumer
```

## Private registry + scopes + auth

Use `liyana.registry.json`:

```json
{
  "default": "public",
  "registries": {
    "public": { "path": "/tmp/public-registry" },
    "private": {
      "path": "/tmp/private-registry",
      "private": true,
      "token_env": "LIYANA_PRIVATE_TOKEN",
      "mirrors": ["/tmp/private-mirror"]
    }
  },
  "scopes": {
    "corp/": "private"
  }
}
```

Install scoped package:

```bash
LIYANA_PRIVATE_TOKEN=super-secret \
  liyana pkg install corp/http_client@^1.0.0 --path /tmp/consumer --json
```

Expected deterministic failures:

- `E2117`: private registry token missing/invalid
- `E2118`: invalid credential source or config
- `E2114`: requirement conflict across requested versions
