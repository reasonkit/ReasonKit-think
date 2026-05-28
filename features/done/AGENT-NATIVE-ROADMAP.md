# Agent-native reasoning roadmap (implemented)

Status: **done** in `src/agent_protocol.rs` + `src/main.rs` integration.

## Phase 1 — Contract clarity

- `semantic_engine: "host_agent"` on mode results, provider capabilities, and coaching tools.
- Scaffold vs agent-authored detection (`is_scaffold_node`, `graph_authorship_stats`).
- `next_action` coaching on `run_thinking_mode` and `get_reasoning_coaching`.
- README verification section corrected (claims supplied by host agent / `verify_thoughts`, not server LLM extraction).

## Phase 2 — ReAct

- `ThoughtNodeType`: `Action`, `Observation`, `Reflection`.
- MCP tools: `record_reasoning_action`, `record_reasoning_observation`.

## Phase 3 — Expansion contracts

- `expand_thoughts` scaffolds labeled `[SCAFFOLD — host agent must replace…]`.
- `expansion_contract`, `agent_authoring_required`, `scaffold_warnings` on expand result.
- `hypothesis_template` / `build_expansion_contract` in `agent_protocol`.

## Phase 4 — Pipeline stages

- `run_reasonkit_pipeline` runs T7-P01–P10 via `run_pipeline_stage` with `StageGate` artifacts (heuristic, fail-closed).

## Phase 5 — MCTS + diversity

- Structural `mcts_recommend_path` + MCP tool `mcts_select_path`.
- `prune_thoughts` already uses MMR + Jaccard diversity (existing).

## Phase 6 — Failure memory

- Persisted `failure_memory` in `AppState`; merged from `run_thinking_mode`.
- MCP tools: `query_failure_memory`, `get_reasoning_coaching`.
- `think_query` returns top failure-coaching hints.
