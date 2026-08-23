# Changelog

All notable changes to ReasonKit Think are documented here.

## Unreleased — 0.2.0 release candidate

- Added explicit `--version`, `--help`, and secret-free `doctor --json`
  diagnostics, including fail-closed backend validation, without changing the
  no-argument MCP stdio contract.
- Upgraded the official Rust MCP SDK from `rmcp` 1.6.0 to 3.1.4 while keeping
  the server stdio-only and extending negotiation checks through MCP 2026-07-28.
- Added startup-fixed `core` (13, default), `standard` (33), and `full` (47)
  tool packs with a full-pack compatibility rollback and pack-aware guidance.
- Added `reasoning://config/tool-packs` and dual text plus
  `structuredContent` JSON for successful results and handler-generated
  application errors.
- Removed the unbound `reasonkit-mem` cache dependency. The full-pack
  `think_query` compatibility route now fails closed with
  `experimental_memory_unavailable` instead of simulating empty retrieval.
- Added `run_thinking_mode` as the recommended user-facing entry point for Auto,
  Quick, Explore, Map, Sketch, and Test workflows.
- Added native MCP resource discovery/read support for `reasoning://thinking-modes`
  and related reasoning resources.
- Hardened MCP input compatibility for JSON-stringified lists, bullet lists,
  numeric strings, boolean-like strings, and friendly graph node references.
- Added workflow JSON-RPC examples for Auto, Explore, Sketch, and Test.
- Expanded docs for Thinking Modes, provider boundaries, verification behavior,
  and practical adoption.
- Added feature-triage workflow guidance for agents evaluating TODO files with
  host filesystem reads followed by ReasonKit Auto and Map mode.
- Hardened compatibility for `reasoning_autopilot` mode hints,
  `get_thinking_history` with `deliberation_id`, and boolean-like audit flags.
- Removed default pseudo-evidence from Auto/autopilot verification; unsupported
  claims remain `DATA_DEFICIT` until caller evidence is supplied.
- Preserved verification blockers across repeated verification calls, prevented
  assumptions from self-verifying without evidence, enforced ReAct action and
  observation transitions, and rejected unknown pipeline stages.
- Made verification criticality monotonic across normalized-claim upserts,
  made assumption `critical: true` authoritative over conflicting lower
  criticality, and kept pipeline and consensus policy overrides call-scoped.
- Required an agent-authored frontier for consensus, excluded heuristic
  scaffold/root nodes from allowed answers, and blocked failed pipeline gates
  and unresolved checkpoints. Authorship is provenance- and node-type-backed;
  reserved-tag spoofing is rejected, and answer provenance lists only selected
  candidates. Blocked MCP responses use the exact `consensus_blocked` code and
  omit the candidate final answer.
- Added deterministic canonical JSON and PR-ready Markdown reasoning audits with
  consistent artifact IDs and neutralized caller-controlled Markdown content.
- Added deterministic protocol, pack, eight-check adversarial governance,
  packaging, Registry, cargo-dist, and dependency-audit gates for CI and local
  release checks.
- Added the cargo-dist release profile and a real host-artifact build gate so
  distribution validation cannot pass while archive production is broken.
