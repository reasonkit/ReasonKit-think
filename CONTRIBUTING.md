# Contributing to ReasonKit Think

ReasonKit Think is an auditable stdio MCP server. Contributions should preserve
its fail-closed evidence boundaries, deterministic contracts, and small default
tool surface.

## Set up

Install Rust 1.95, Python 3, `uv`, and `just`, then work from a source checkout:

```sh
cargo build --locked
just check
```

`just check` runs formatting, Clippy, Rust tests, and Python contract tests. Run
`just eval` for protocol, schema, tool, routing, or governance changes. Run
`just audit` for dependency changes; the zero-warning baseline and prior cleanup
are documented in [`docs/dependency-audit.md`](docs/dependency-audit.md).
For release-metadata changes, run `just package-check` and `just registry-check`.
If editing `dist-workspace.toml`, install cargo-dist 0.32.0 with
`cargo install cargo-dist --version 0.32.0 --locked`, then run `just dist-check`.

## Make a focused change

1. Open an issue for behavior that changes a public tool, schema, or policy.
2. Add a failing test before changing behavior.
3. Keep stdout reserved for MCP frames; diagnostics belong on stderr.
4. Update documentation and contract fixtures with the implementation.
5. Use Conventional Commits, for example `fix(protocol): reject unknown stages`.

Tool discovery is pack-aware. Any tool-surface change must update
[`evals/tool-packs.json`](evals/tool-packs.json) and preserve exact lexical
counts for every affected pack. New tools should land in the narrowest justified
pack; `full` is the compatibility escape hatch, not the default.

## Pull-request evidence

Describe the user-visible outcome, contract or security impact, tests run, and
any known limitation. Include the exact failing-then-passing test for behavior
changes. Do not commit secrets, local absolute paths, generated caches, private
planning material, or release automation that publishes on a tag.

By contributing, you agree that your work is licensed under Apache-2.0.
