# ADR 0001: Progressive disclosure and governance integrity first

- Status: Accepted
- Date: 2026-08-23

```yaml
decision: >
  Make ReasonKit Think the agent-native reasoning governance layer, with a small
  complete default tool pack and evidence-gated decisions, before adding more
  reasoning paradigms or an embedded model.
context: >
  The server already implements rich graph, pipeline, verification, assumption,
  checkpoint, ReAct, prompt, and resource surfaces. Its 47-tool default is hard
  for hosts to select correctly, while several integrity defects can let later
  state erase or bypass earlier blockers. The current SDK pin also trails the
  current MCP protocol implementation.
alternatives:
  - Keep all tools visible by default and improve descriptions only.
  - Reduce the product to a sequential-thinking scratchpad.
  - Add an implicit server-side model to produce semantic content.
rationale: >
  A complete 13-tool core retains route, deliberate, author, coach, assume,
  verify, gate, decide, and audit operations while reducing discovery load by
  72 percent. Fail-closed state transitions and reproducible evaluations turn
  the governance claim into observable product behavior.
risks:
  - Existing clients may expect a tool outside the default pack.
  - Stricter gates can expose workflows that previously passed incorrectly.
  - An SDK migration can change wire shapes despite compiling cleanly.
mitigations:
  - Preserve REASONKIT_TOOL_PACK=full as the compatibility escape hatch.
  - Return actionable structured errors and pack-aware guidance.
  - Isolate the SDK migration and test every supported stdio protocol version.
validation:
  - Exact 13, 33, and 47 tool inventories are enforced by tests.
  - Planted-failure evaluations must remain blocked.
  - Current and legacy MCP initialization and tool calls pass smoke tests.
  - Formatting, clippy, unit tests, dependency audit, and release build pass.
confidence: 0.9
```

## Boundaries

- The host model remains the semantic engine; the server coordinates, records,
  verifies, and gates host-authored reasoning.
- Stdio remains the default and only transport in this tranche.
- Heuristic outputs remain labeled. No silent model, retrieval, or network
  fallback is introduced.
- New academic paradigms, a hosted service, and a standalone UI are deferred
  until the adoption and governance contracts have evidence.

