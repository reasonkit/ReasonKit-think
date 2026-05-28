---
description: Documentation, MCP tool contracts, research claims, and Cursor .mdc authoring rules.
globs: "*.md,docs/**/*.md,.cursor/rules/*.mdc,README.md,CHANGELOG.md,features/**/*.md"
alwaysApply: false
---

# Docs, Rules, and Research

Keep docs concise, operational, and verifiable for an MCP reasoning server.

`AGENTS.md` (when present):

- Keep always-on content lean.
- Put scoped content into `.cursor/rules/*.mdc`.
- Prefer commands (`just mcp-refresh`), invariants (stdio/stderr), and safety rules (fail-closed verification).
- Document Thinking Modes table once in README; link to `docs/resources/thinking-modes.md`.

Per-tool documentation:

- Every public tool should have `docs/tools/<snake_case_tool>.md` aligned with the Rust handler.
- Legacy tools stay documented in `docs/tools/legacy_v1_tools.md` until removed.

MCP resources and prompts:

- Document `reasoning://*` URIs under `docs/resources/`.
- Prompt packs live under `docs/prompts/` — keep names aligned with router registrations.

Cursor `.mdc` files:

- Use YAML frontmatter with `description`, `globs`, and `alwaysApply`.
- Use `alwaysApply: true` only for tiny global rules (`000-project-core`).
- Scope Rust rules to `src/**/*.rs`, client rules to `docs/clients/**` and `examples/client-configs/**`.

Research rules:

- Verify `rmcp`, MCP spec, and host client behavior against official sources.
- Do not guess tool JSON shapes — run `smoke_test.py` or inspect schemars output.
- Do not invent evidence tiers, governance routes, or mode aliases not in `reasoning://thinking-modes`.
- Mark uncertainty explicitly; cite sources in PR notes for externally visible claims.

Writing style:

- Concise, technical, direct.
- Use **Auto / Quick / Explore / Map / Sketch / Test** for user-facing mode names.
- Map internal wire values (`cot`, `tot`, `got`, `reasonkit`) only in compatibility sections.
- No private umbrella-repo details in public docs.

Feature tracking:

- Use `features/todo/` and `features/done/` for phased work — do not commit private roadmaps.
