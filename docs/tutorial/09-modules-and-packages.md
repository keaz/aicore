# 09 Modules and Packages

## Goal
Organize code across files and import functionality from local packages.

## Syntax you need
- Define module identity with `module a.b.c;`.
- Import modules explicitly with `import a.b.c;`.
- Refer to imported symbols unqualified (`add(...)`) or qualified (`math.add(...)`) depending on style.
- Package-based imports use module names exposed by installed/resolved packages.
- Exported symbols that cross module boundaries need `pub`.

## Runnable snippet (multi-file module)
`examples/e2/multi_file_app/src/math.liy`
```liyana
module app.math;

pub fn add(x: Int, y: Int) -> Int {
    x + y
}
```

`examples/e2/multi_file_app/src/main.liy` (imports `app.math` from the file above, so it only compiles together with it)
```liyana fragment
module app.main;
import app.math;
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    let v = math.add(40, 2);
    print_int(v);
    0
}
```

Run it:
```bash
liyana run examples/e2/multi_file_app/src/main.liy
```

Expected output:
```text
42
```

## Runnable snippet (package import)
This file needs the `http_client` package to be resolved, so it is not a whole program on its own. It is `examples/pkg/consume_http_client.liy`.
```liyana fragment
module pkg.consume_http_client;

import http_client.main;
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    let response = http_client.main.ok_response();
    match http_client.main.health_request() {
        Ok(request) => {
            println_str(f"{request.method} {request.path} {response.status} {response.reason}");
            0
        },
        Err(BadPath(path)) => {
            println_str(f"not a path: {path}");
            1
        },
    }
}
```

Run it:
```bash
liyana run examples/pkg/consume_http_client.liy
```

Expected output:
```text
GET /health 200 OK
```

## What to remember
- Imports are explicit and deterministic.
- Module namespace collisions are diagnostics; keep module paths clear and stable.
- Tail-segment import aliases are what you call at the use site, so `import app.math;` gives you `math.add(...)`.
- Package examples should show real module behavior; this one makes and checks the values of a request and does not pretend to use the network.
