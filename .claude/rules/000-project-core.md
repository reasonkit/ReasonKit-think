---
description: Core ReasonKit-think project identity and always-on agent behavior.
globs:
alwaysApply: true
---

# ReasonKit-think Core Rule

`ReasonKit-think` (`reasonkit-think-mcp` on crates.io) is a single-crate Rust **stdio MCP server** for auditable, fail-closed reasoning in AI coding agents.

Mission: turn shallow or opaque agent “thinking” into inspectable **protocols** — CoT, ToT, GoT, Skeleton-of-Thought, verification matrices, and governance routing.

Core promise: traceable thought DAGs, honest provider boundaries, evidence gates, replayable convergence, and local state that survives restarts.

Philosophy: Designed, Not Dreamed. Turn prompts into protocols.

Default behavior:

- Prefer Rust for server logic (`rmcp` official SDK, Tokio, serde/schemars).
- Use **stderr only** for logs; **never** write diagnostics to stdout (stdio MCP transport).
- Keep `AGENTS.md` lean; put scoped guidance in `.cursor/rules/*.mdc`.
- Use `just` as the main task interface (`build`, `check`, `mcp-refresh`).
- Use `uv`/`uvx` for Python tooling (smoke tests, client compat scripts).
- Use `bun`/`bunx` for JS/TS when needed; do not use `make`, `pip`, `pipx`, `npm`, or `npx` by default.
- Default Thinking Mode for users is **Auto** (`run_thinking_mode`); map user language to Quick / Explore / Map / Sketch / Test when appropriate.
- Label heuristic output as heuristic; fail closed on model-backed or retrieval-backed claims until real provider bindings are configured.
- Do not claim verification success without evidence tiers and matrix status.
- Do not claim MCP or release health without `just mcp-refresh` or `scripts/smoke_test.py`.
- Keep changes auditable, minimal, and aligned with public OSS boundaries.

Relationship to `ReasonKit-tools`:

- **tools** provisions workstations; **think** reasons inside them. Do not mix install/shell/rollback semantics from tools into think changes unless explicitly integrating both repos.

Execution pattern:

```text
Inspect → Plan → Edit → Verify (fmt/clippy/test/smoke) → Summarize
```
