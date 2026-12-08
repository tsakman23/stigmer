# 0022. Post-quantum-capable TLS provider

Status: Accepted
Date: 2026-12-07

## Context

Rustls 0.23.48 deprecated its `ring` provider because it does not support post-quantum
algorithms. Stigmer's CI rejects deprecation warnings, and TLS to both Postgres and clients
connecting directly to `stigmerd` must continue to build as rustls is updated.

## Decision

Use rustls's AWS-LC provider for Postgres connections and TLS served by `stigmerd`, including
their test certificates. Do not enable rustls's default features: the provider and protocol
versions remain explicitly configured by each crate. Keep TLS 1.3-only for the server and the
existing Postgres protocol-version policy. OpenSSL is not introduced.

This replaces only the provider choice in [0010](0010-tls-and-trusted-proxy.md) and
[0012](0012-postgres-backend-and-selection.md); their other TLS rules remain in force.

## Consequences

- These TLS paths can use the post-quantum key exchange algorithms supported by rustls's
  AWS-LC provider, while retaining the existing certificate and protocol-version policies.
- The AWS-LC dependency is built as part of rustls's selected provider and may require native
  build tools on targets without prebuilt bindings.
- CI continues to reject deprecation warnings, so provider migrations required by future rustls
  versions remain visible instead of being suppressed.
