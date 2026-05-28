---
description: How agents should develop, test, and navigate the ReasonKit-think MCP codebase.
globs: "**/*"
alwaysApply: false
---

# Agent Workflow (ReasonKit-think)

Use optimized local tools when available.

Search:

```bash
rg "<term>" .
fd "<pattern>" .
rg "tool\\(" src/main.rs
rg "reasoning://" docs
```

Inspect:

```bash
bat --plain --paging=never <file>
bat --plain --paging=never docs/tools/run_thinking_mode.md
```

MCP verification:

```bash
just mcp-refresh
python3 scripts/smoke_test.py
```

Structured examples:

```bash
jq . examples/run-thinking-mode-auto.json
jq . examples/client-configs/cursor.json
```

Diff/review:

```bash
git status --short
git diff --stat
git diff -- src/main.rs docs/
```

Rules:

- Use `rg` before `grep`; use `fd` before `find`.
- Read tool contracts in `docs/tools/<tool_name>.md` before changing handler behavior.
- Read `docs/resources/thinking-modes.md` and resource `reasoning://thinking-modes` semantics before altering mode routing.
- Do not manually drive the MCP server on stdout during agent runs — use `scripts/smoke_test.py` to avoid corrupting stdio transport assumptions.
- Prefer `just mcp-refresh` over one-off `cargo run` when validating end-to-end MCP.
- When documenting client setup, update **`examples/client-configs/`** and the matching file under **`docs/clients/`**.
- Use `bat --plain --paging=never` for non-interactive reads.
- Avoid interactive tools (`fzf`, pagers) in unattended agent runs.
- For architecture context, start with `docs/ARCHITECTURE.md` and `README.md` Thinking Modes table — do not invent mode names outside the catalog.

Recommended agent prompts (for dogfooding):

```text
Use Auto mode with reasonkit-think. Compare options, verify risky claims, return an auditable recommendation with evidence gaps.
```

`Test` mode means verification/governance — not the project’s unit test suite.
