---
description: Rust single-crate MCP server architecture for reasonkit-think-mcp.
globs: "Cargo.toml,src/**/*.rs,Dockerfile,.github/workflows/*.yml"
alwaysApply: false
---

# Single-Crate Rust MCP Server

This project must remain **one** crates.io package: `reasonkit-think-mcp`.

Ship one primary binary (release artifact: `reasonkit-think-mcp`):

```toml
# Default binary from src/main.rs — package name reasonkit-think-mcp
```

Rules:

- Do not split into a multi-crate workspace unless explicitly requested.
- MCP transport is **stdio** via `rmcp` (`transport-io`); no HTTP server in-tree unless a new feature is explicitly scoped.
- All tool/prompt/resource handlers must stay compatible with MCP hosts (Cursor, Claude Code, Copilot, Gemini CLI, etc.).
- Keep JSON-RPC on stdout pristine; use `tracing` / stderr for diagnostics.
- Keep JSON Schema for tool inputs (`schemars` + `rmcp` macros) accurate — hosts rely on it.
- Path dependency `reasonkit-mem` is intentional; coordinate API changes with `../reasonkit-mem` when present in the umbrella checkout.

Current layout (monolith acceptable; extract modules when a concern stabilizes):

```text
src/
  main.rs      # ThinkServer, stores, tools, prompts, resources, persistence
  schema.rs    # shared schema/types as needed
scripts/
  smoke_test.py
  client_compat_check.py
docs/
  tools/       # per-tool contracts
  clients/     # host setup guides
  resources/   # mode contracts, telemetry, etc.
examples/
  client-configs/
  run-thinking-mode-*.json
```

Engine boundaries (preserve when refactoring):

- **Deliberation** (sessions, DAG nodes, branching/pruning).
- **Verification** (claims, evidence tiers, `DATA_DEFICIT` / `SOURCE_CONFLICT`, governance routes).
- **Thinking modes** (user modes → internal `cot` / `tot` / `got` / `reasonkit` mapping).
- **Skeleton-of-Thought** phases (outline → elaborate → merge).
- **Analysis providers** (heuristic default; model/retrieval fail-closed until configured).
- **Persistence** (`directories` data dir, atomic `state.json`).
- **Observability** (OpenTelemetry metrics; `reasoning://` telemetry resources).

Do not duplicate tool semantics under legacy names without checking `docs/tools/legacy_v1_tools.md`.
