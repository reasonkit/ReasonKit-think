---
description: Session persistence, snapshots, verification gates, and fail-closed provider boundaries.
globs: "src/**/*.rs,docs/tools/**/*.md,docs/resources/**/*.md"
alwaysApply: false
---

# Session State, Verification, and Safety

ReasonKit-think mutates **in-memory reasoning state** and optional **local persistence** — not user dotfiles.

Persistence:

- State directory via `directories::ProjectDirs::from("sh", "reasonkit", "think")` → `data_dir()/state.json`.
- Writes must stay **atomic**: write `state.json.tmp`, then `rename` to `state.json`.
- Do not add silent network persistence; external sinks must remain explicit boundaries.

Before changing persistence:

1. Identify what is serialized (`AppState`: thoughts + deliberations stores).
2. Preserve backward compatibility or document migration.
3. Keep lock failure messages actionable (`store_unavailable`).
4. Add/adjust tests in `src/main.rs` `#[cfg(test)]` when behavior changes.

Verification and governance (fail closed):

- Extract claims; evaluate evidence tiers; surface `DATA_DEFICIT` and `SOURCE_CONFLICT`.
- Critical unsupported claims must route to `GATHER_MORE_EVIDENCE` (or equivalent governance), not silent approval.
- Heuristic analysis must carry provenance metadata — never present heuristics as verified facts.
- `Test` thinking mode maps to CoVe + ReasonKit pipeline — do not shortcut verification stages in docs or handlers.

Assumption ledger:

- Track critical assumptions; blocking assumptions must affect convergence/checkpoint outcomes.

Redaction:

- Respect prompt-injection redaction constants in tool outputs when untrusted text is ingested.

Export tools:

- `export_reasoning_audit` / `export_memory_snapshot` return structured payloads to the **caller**; document `boundary_unavailable` when external write is not implemented.

Rules:

- Never log secrets or bearer tokens to stderr at info level.
- Do not add “auto-upload” of deliberation graphs without explicit user/client action.
- Default `BackendMode::Agent` — external backends stay opt-in via `BACKEND_MODE=external` and real provider configuration.
- Tests must cover verification outcomes, mode routing, and regression cases for tools touched.

Rollback analogy for agents:

- Prefer replay/checkpoint tools over destructive store resets in documentation.
- When docs mention “rollback”, mean **reasoning rollback / migration safety**, not `reasonkit-tools rollback` CLI.
