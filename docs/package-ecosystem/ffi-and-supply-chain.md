# FFI And Supply-Chain Safety

*For AI agents that write Liyana programs.*

## Native C ABI package pattern

Liyana supports explicit C ABI declarations and explicit unsafe boundaries.

```liyana
extern "C" fn ffi_add42(x: Int) -> Int effects { };

fn wrapped(x: Int) -> Int {
    unsafe { ffi_add42(x) }
}
```

Safety rules:

- only `extern "C"` ABI is supported (`E2120`)
- extern declarations must state their effects (`E2010`); callers inherit them, so a pure function cannot call an effectful extern even inside `unsafe { ... }` (`E2001`)
- extern declarations can have `requires` and `ensures` clauses, which the program checks [at each call](../reference/contracts.md#contracts-of-c-functions)
- extern declarations must otherwise remain plain (`E2121`)
- extern calls require explicit `unsafe` boundary (`E2122`)
- `liyana run` with a sandbox policy that denies something refuses programs with extern functions or `[native]` entries (`E5041`)
- unsupported ABI types are rejected (`E2123`)
- raw value coverage includes the existing fixed-width scalars for params/returns, plus `String` parameters as the current target's `ptr-len-cap` view

Manifest native link configuration:

```toml
[native]
libs = ["ffiadd"]
search_paths = ["native"]
objects = ["native/add.o"]
```

Reference sources: `examples/pkg/ffi_zlib.liy`, `examples/io/ffi_string_view_demo/`.

## Provenance and trust policy

Publish with signature metadata:

```bash
LIYANA_PKG_SIGNING_KEY=secret \
LIYANA_PKG_SIGNING_KEY_ID=corp \
  liyana pkg publish /tmp/pkg --registry /tmp/registry
```

Install with trusted key verification using `liyana.registry.json` trust policy:

- `require_signed`
- `require_signed_for`
- `allow` / `deny`
- `trusted_keys` (`key_id -> env var`)

Reference policy project: `examples/pkg/policy_enforced_project/`.

Trust diagnostics:

- `E2119`: policy denied install
- `E2124`: signature verification/trusted-key failure

## WebAssembly host interop (`--target wasm32`)

`liyana build --target wasm32` compiles to `wasm32-unknown-unknown` and keeps runtime calls host-bound instead of linking native runtime C shims.

Practical implications:

- pure programs can compile without runtime host dependencies
- IO/runtime paths (for example `print_str`) are imported as host symbols such as `aic_rt_print_str`
- the wasm module exports `main` and `aic_main` for host invocation

Reference example: `examples/interop/wasm_hello_world.liy`.
