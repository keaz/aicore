# Secure Postgres TLS/SCRAM Loop

*For AI agents that write AICore programs.*

This recipe is the canonical AGX5 loop for implementing and validating a Postgres-like secure client flow.
It maps implementation steps directly to deterministic checks and CI evidence.

## Protocol Example

- Canonical example: `examples/io/postgres_tls_scram_reference.liy`
- Deterministic replay contract: `docs/security-ops/postgres-tls-scram-replay.v1.json`
- One error type for all steps: `FlowError` in the example (`TLS_CERT_INVALID`, `PG_AUTH_FAILED`, `PG_TIMEOUT`, `POOL_MAX_SIZE_REACHED`)

Implementation-to-check mapping:

1. Frame startup/auth payloads with `std.buffer`.
Command check: `liyana check examples/io/postgres_tls_scram_reference.liy`
2. Derive SCRAM proof with `std.crypto` (`pbkdf2_sha256`, `hmac_sha256_raw`).
Command check: `liyana run examples/io/postgres_tls_scram_reference.liy -- success`
3. Enforce TLS secure default and explicit unsafe audit path.
Command check: `liyana run examples/io/postgres_tls_scram_reference.liy -- bad-cert`
4. Validate timeout and pool-capacity negative semantics.
Command checks:
- `liyana run examples/io/postgres_tls_scram_reference.liy -- timeout`
- `liyana run examples/io/postgres_tls_scram_reference.liy -- pool-exhausted`
5. Validate deterministic replay suite.
Command check: `liyana run examples/io/postgres_tls_scram_reference.liy`

## Fallback Behavior

If runtime environment cannot complete a live handshake, keep this replay contract as the source of truth:

- Use deterministic scenario args from `docs/security-ops/postgres-tls-scram-replay.v1.json`.
- Branch on typed causes (`code`, `category`, `retryable`) of `FlowError`.
- Do not replace typed failures with generic `Io`/string-only errors.

## Platform Caveats

- Windows TLS backend limitations still apply (`TlsError::ProtocolError` paths).
- Replay scenarios are deterministic and do not depend on external network services.
- The scenario `pool-exhausted` stands for a pool without a free connection. A real pool is a package: [Connection Pools](../io-runtime/connection-pool.md).

## Docs Test Commands

<!-- docs-test:start -->
liyana check examples/io/postgres_tls_scram_reference.liy
liyana run examples/io/postgres_tls_scram_reference.liy
liyana run examples/io/postgres_tls_scram_reference.liy -- bad-cert
liyana run examples/io/postgres_tls_scram_reference.liy -- auth-failure
liyana run examples/io/postgres_tls_scram_reference.liy -- timeout
liyana run examples/io/postgres_tls_scram_reference.liy -- pool-exhausted
<!-- docs-test:end -->
