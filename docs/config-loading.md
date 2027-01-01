# Configuration

*For users of Liyana.*

## Settings of a program

Two ways do this.

**The package [`config`](https://github.com/keaz/aicore-config)** reads a JSON object of texts from a file, and the variables of the environment with a prefix, into a `Map[String, String]`. The module was `std.config` before ([#556](https://github.com/keaz/aicore/issues/556)). An `import std.config;` is `E2100` now, and its help names the package. What a program has to change is in [Migration](io-migration.md#16-configurations-and-logs-are-packages).

**With `std` alone**, a struct has the settings with their types, and `#[derive(Deserialize)]` reads them ([JSON Forms of Types](reference/json.md)):

```liyana
import std.env;
import std.fs;
import std.io;
import std.json;
import std.string;

#[derive(Serialize, Deserialize)]
struct Settings { host: String, port: Int }

fn load(path: String) -> Option[Settings] effects { env, fs } capabilities { env, fs } {
    let text = read_text(path).ok()?;
    let mut settings = Settings::from_json(parse(text).ok()?).ok()?;
    if let Ok(port) = env.get("APP_PORT") {
        settings.port = string.parse_int(port).ok()?;
    };
    Some(settings)
}

fn main() -> Int effects { env, fs, io } capabilities { env, fs, io } {
    let Some(settings) = load("settings.json") else { return 1 };
    println_str(f"{settings.host}:{settings.port}");
    0
}
```

## CLI manifest thresholds (`liyana.toml`)

The `liyana metrics` command also loads deterministic threshold configuration from the nearest
`liyana.toml` file using a `[metrics]` section:

```toml
[metrics]
max_cyclomatic = 15
max_cognitive = 25
max_lines = 120
max_params = 6
max_nesting_depth = 4
```

Behavior:

- All threshold keys are optional.
- `liyana metrics --check` uses configured thresholds.
- `--max-cyclomatic` overrides configured `max_cyclomatic` for that invocation.
