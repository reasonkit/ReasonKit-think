---
description: Rust quality gates, linting, tests, MCP smoke checks, and CI alignment.
globs: "Cargo.toml,src/**/*.rs,justfile,.github/workflows/*.yml,scripts/*.py,Dockerfile"
alwaysApply: false
---

# Rust Quality Gates

Before finalizing Rust changes, run the smallest relevant check first, then the broader gate.

Minimum checks (match `just check` and CI):

```bash
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo fmt --check
cargo clippy -- -D warnings
cargo test
```

MCP integration gate (required for server/tool surface changes):

```bash
just mcp-refresh
# or: CARGO_TARGET_DIR=.../target cargo build --release && python3 scripts/smoke_test.py
```

Release build:

```bash
just build
# CARGO_TARGET_DIR=.../target cargo build --release
```

Rules:

- Rust **1.95+** and **edition 2024** are required (`rust-version` in `Cargo.toml`, `rust-toolchain.toml` when present).
- Prefer `just` recipes over ad-hoc `cargo` invocations so `CARGO_TARGET_DIR` stays consistent.
- After changing tools, prompts, resources, or JSON shapes touched by `scripts/smoke_test.py`, run **`just mcp-refresh`** before claiming success.
- Use `python3 scripts/client_compat_check.py` when altering example client configs under `examples/client-configs/`.
- Validate `examples/*.json` still parse when adding or renaming tool arguments.
- Do not suppress Clippy warnings without a written rationale.
- Do not add `unsafe` without explicit approval and documentation.
- When adding dependencies, check license compatibility (Apache-2.0 project) and `rmcp` feature flags — keep `default-features = false` on `rmcp` unless there is a documented reason.

Optional broader gates (run before crates.io releases or large refactors):

```bash
cargo test --doc
cargo deny check
cargo audit
typos
```

Do not claim “CI will pass” without matching `.github/workflows/ci.yml` (fmt, clippy, release build, smoke test).
