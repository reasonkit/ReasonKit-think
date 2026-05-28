---
description: MCP host setup, stdio wiring, client configs, and cross-platform deployment notes.
globs: "docs/clients/**/*.md,examples/client-configs/**/*.json,README.md,Dockerfile"
alwaysApply: false
---

# MCP Host and Client Integration

ReasonKit-think is consumed as a **stdio MCP server** by AI clients — not as shell profile patches.

Supported hosts (documented under `docs/clients/`):

```text
Cursor
Claude Code
VS Code / Copilot
Gemini CLI
Generic stdio MCP hosts
```

Rules:

- Client configs must use the **absolute path** to the release binary, e.g. `target/release/reasonkit-think-mcp` after `just build`.
- Prefer copying from `examples/client-configs/*.json` and validating with `scripts/client_compat_check.py`.
- Never instruct users to pipe secrets into the MCP command line in committed examples.
- Document `CARGO_TARGET_DIR` when building from source in monorepo checkouts.
- Docker: image entrypoint runs `reasonkit-think-mcp` on stdio (`docker run --rm -i`).
- Expose machine-readable mode contracts via MCP resource `reasoning://thinking-modes` — do not duplicate divergent mode lists in client docs.
- Telemetry and audit surfaces use `reasoning://` resources documented under `docs/resources/`.

Environment variables (honest boundaries):

```text
BACKEND_MODE=agent|external
REASONKIT_MODEL_PROVIDER_URL
REASONKIT_ANALYSIS_MODEL / REASONKIT_MODEL
REASONKIT_RETRIEVAL_PROVIDER_URL
REASONKIT_WEB_BASE_URL
REASONKIT_WEB_BEARER_TOKEN
REASONKIT_WEB_TIMEOUT_SECS
REASONKIT_WEB_RETRY_*
```

Rules for env docs:

- Mark optional provider env vars as **required only when enabling** model-backed or retrieval-backed analysis.
- Do not imply external memory sinks work without explicit caller persistence — `export_memory_snapshot` returns payload + boundary notes.

Tier-1 platforms for building/running the server:

```text
Linux
macOS
WSL2
```

Windows: supported for **running** the Rust binary and MCP over stdio; primary docs target Unix paths for build artifacts.

Do not generate ReasonKit-tools-style shell managed blocks (`# >>> reasonkit-tools managed >>>`) in this repo.
