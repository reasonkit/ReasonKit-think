# ReasonKit Think Docs

ReasonKit Think is an MCP server for structured, auditable reasoning. Its job is
to help an AI client slow down only where slowing down adds value: branching on
hard choices, mapping dependencies, verifying claims, and returning a decision
route instead of a confident guess.

This README is the human entry point. Start here before using individual tool
docs.

## Core Idea

ReasonKit Think turns "think harder" into practical workflows:

1. Pick a Thinking Mode.
2. Create or route a deliberation.
3. Capture branches, dependencies, assumptions, claims, and evidence.
4. Score, prune, merge, or expand only when the mode calls for it.
5. Verify critical claims.
6. Return an audit, route decision, and evidence gaps.

The server must not expose hidden chain-of-thought or invent evidence. It returns
concise reasoning audits, structured artifacts, provenance, limitations, and
governance routes.

## Thinking Modes

These are the user-facing names. The internal method names remain available for
compatibility.

| Mode | Internal method | Cost | Use when | Required behavior | Common aliases |
| --- | --- | --- | --- | --- | --- |
| `Auto` | Hybrid router / adaptive selector | Medium | You want the safest default and do not want to choose tools manually. | Route the request, choose the path, run the default audited flow, and return what was executed. | Autopilot, Guided, Smart, Adaptive, Flow, Default |
| `Quick` | CoT-style linear audit | Low | You need a fast first pass, simple debugging, or concise review. | Return a concise reasoning audit, not raw hidden chain-of-thought. | Sprint, Simple, Linear, First Pass, Baseline, Trace |
| `Explore` | Tree-of-Thoughts (ToT) | High | You need options, hypotheses, tradeoffs, or competing approaches. | Generate branches, score them, prune weak branches, and explain pruning. | Branch, Diverse, Brainstorm, Compare, Scenario, Fork |
| `Map` | Graph-of-Thoughts (GoT) | High | You need synthesis across dependencies, conflicts, refinements, or merged plans. | Represent links, conflicts, dependencies, refinements, merges, and final synthesis. | Architect, Synthesis, Weave, Network, Merge, System |
| `Sketch` | Skeleton-of-Thought (SoT) | Medium | You need an outline first, then controlled section expansion. | Generate structure first, then expand sections under a suitability gate. | Outline, Blueprint, Scaffold, Skeleton, Draft, Frame |
| `Test` | CoVe + ReasonKit validation pipeline | Medium to high | You need verification, hallucination resistance, release gates, or go/no-go routing. | Extract claims, classify evidence, mark `DATA_DEFICIT` or `SOURCE_CONFLICT`, and return a governance route. | Verify, Audit, Proof, Guard, Red Team, Check |

`Test` means claim verification and governance. It does not run unit tests,
integration tests, shell commands, or application test suites.

## Default Choice

Use `Auto` first unless you already know the shape of the work.

User promise:

> Tell ReasonKit what you need; it chooses the right reasoning path.

Primary tool:

- `run_thinking_mode`

Compatibility tool:

- `reasoning_autopilot`

Mode catalog:

- `reasoning://thinking-modes`

Example:

```json
{
  "intent": "Use Auto mode to compare the migration options, verify risky claims, and return an auditable recommendation.",
  "mode": "Auto",
  "profile": "balanced"
}
```

## Compatibility Layer

The lower-level MCP API still accepts the older method names:

| User mode | Compatible internal value |
| --- | --- |
| `Quick` | `cot` |
| `Explore` | `tot` |
| `Map` | `got` |
| `Sketch` | `got` session plus `start_skeleton_of_thought` |
| `Test` | `reasonkit` plus verification and checkpoint tools |
| `Auto` | `run_thinking_mode`; `reasoning_autopilot` remains compatible |

Keep this distinction clear: `start_deliberation` creates a session. `Auto`
routes and executes a safe default workflow.

### Input Compatibility

ReasonKit Think is intentionally forgiving about common MCP-client argument
shapes:

- Lists such as `constraints`, `stages`, `node_ids`, and `source_node_ids` can be
  arrays, JSON-stringified arrays, newline bullets, or semicolon-separated lists.
- Numeric fields such as `count`, `limit`, `expand_count`, `beam_width`,
  `num_skeletons`, `elaboration_depth`, and checkpoint thresholds can be numbers
  or numeric strings.
- Boolean fields such as `force`, `score_after`, `checkpoint_after`, and
  `merge_after` can be booleans or boolean-like strings.
- Deliberation graph node references can be real `node_id` values, `frontier`,
  `root`, or 1-based creation-order indexes such as `"1"`.

The older `sequentialthinking_tools` history uses thought numbers for quick
linear notes. Deep deliberation tools use graph node IDs. If you are not sure
which node IDs to pass, use `frontier`, read
`reasoning://session/{id}/frontier`, or call `run_thinking_mode`.

### Filesystem Boundary

ReasonKit Think does not read files, directories, repositories, URLs, or
`@mentions` by itself. If a user asks to reason over a TODO list, codebase path,
or feature directory, the AI client must first use its host filesystem/search
tools to gather the source material. Then pass the extracted facts, direct
excerpts, and evidence into ReasonKit.

For feature TODO ranking, read:

- `reasoning://workflows/feature-triage`
- `prompts/feature-triage-workflow.md`
- `../examples/feature-triage-auto-map.json`

## Mode Workflows

### Auto

Best first call:

1. `run_thinking_mode` with `mode: "Auto"` or no mode.
2. Inspect returned `routed`, `executed_tools`, `verified_summary`,
   `user_mode`, `executed_mode`, `internal_method`, `estimated_cost`,
   `route_decision`, `policy_blocked`, and `audit_id`.
3. If blocked, follow evidence gaps instead of forcing consensus.

`reasoning_autopilot` remains available as a compatibility tool. Prefer
`run_thinking_mode` for new clients because it returns mode-specific outputs for
Quick, Explore, Map, Sketch, and Test through one stable entry point.

### Quick

Use for a short, linear reasoning audit.

Typical tools:

1. `run_thinking_mode` with `mode: "Quick"`
2. Optional lower-level flow: `reasoning_intent_router`
3. Optional lower-level flow: `sequentialthinking_tools` for a concise audit record
4. Optional lower-level flow: `get_thinking_history`
5. `clear_thinking_history` when done

Rule: do not ask the model to reveal raw hidden chain-of-thought. Ask for a
concise audit: assumptions, checks performed, conclusion, confidence, and next
evidence needed.

### Explore

Use when multiple answers might be plausible.

Typical tools:

1. `run_thinking_mode` with `mode: "Explore"`
2. Optional lower-level flow: `start_deliberation` with `mode: "tot"` or alias `"explore"`
3. `expand_thoughts`
4. `score_thoughts`
5. `prune_thoughts`
6. `verify_thoughts`
7. `export_reasoning_audit`

Expected output:

- Branches created.
- Scores and scoring basis.
- Pruned branches and why they were pruned.
- Surviving branch recommendation with evidence gaps.

### Map

Use when the answer depends on relationships between ideas.

Typical tools:

1. `run_thinking_mode` with `mode: "Map"`
2. Optional lower-level flow: `start_deliberation` with `mode: "got"` or alias `"map"`
3. `expand_thoughts`
4. `link_thoughts`
5. `merge_thought_branches`
6. `distill_thought_cluster`
7. `run_reasoning_checkpoint`
8. `converge_reasoning`

Expected output:

- Dependencies, conflicts, and refinements.
- Which branches were merged.
- What was rejected or subsumed.
- Final synthesis and route decision.

### Sketch

Use when the problem has separable sections or lenses.

Typical tools:

1. `run_thinking_mode` with `mode: "Sketch"`
2. Optional lower-level flow: `start_deliberation` with `mode: "got"` or alias `"sketch"`
3. `start_skeleton_of_thought`
4. `run_skeleton_elaboration`
5. `run_reasoning_checkpoint`
6. `converge_reasoning`
7. `consensus_answer`

Sketch has a suitability gate. It should block poor-fit work such as short
factual questions, exact calculations, or strict step-by-step debugging unless
`force` is explicit.

### Test

Use when correctness matters more than speed.

Typical tools:

1. `run_thinking_mode` with `mode: "Test"`
2. Optional lower-level flow: `set_verification_policy`
3. `verify_thoughts`
4. `run_reasonkit_pipeline`
5. `run_reasoning_checkpoint`
6. `consensus_answer`
7. `export_reasoning_audit`

Required output:

- Extracted or caller-supplied claims.
- Evidence tier and independence group.
- `VERIFIED`, `DATA_DEFICIT`, `SOURCE_CONFLICT`, or related claim status.
- Governance route: `PROCEED`, `PROCEED_WITH_CAVEATS`,
  `GATHER_MORE_EVIDENCE`, `DEFER_TO_HUMAN`, or `REJECT_CURRENT_PLAN`.

## Support Layer

The Thinking Modes are supported by reusable layers:

| Layer | Purpose | Main tools/resources |
| --- | --- | --- |
| Verification | Claim extraction, evidence classification, hallucination resistance. | `verify_thoughts`, `reasoning://session/{id}/verification-matrix` |
| Governance | Route decisions, confidence routing, policy gates. | `run_reasonkit_pipeline`, `run_reasoning_checkpoint`, `consensus_answer` |
| Assumptions | Track premises that must be true before acting. | `record_assumption`, `set_assumption_status`, `reasoning://session/{id}/assumptions` |
| Graph | Preserve dependencies, conflicts, refinements, and merges. | `link_thoughts`, `merge_thought_branches`, `reasoning://session/{id}/graph` |
| Audit | Replay and export what happened. | `replay_reasoning_session`, `export_reasoning_audit`, `export_memory_snapshot` |
| Mode Catalog | Discover modes, aliases, costs, tools, safety rules, and compatibility values. | `reasoning://thinking-modes` |
| Tool Packs | Discover the active core/standard/full surface and compatibility rollback. | `reasoning://config/tool-packs` |
| Aliases | Team-specific natural-language triggers. | `set_reasoning_aliases`, `reasoning://config/aliases` |

The server defaults to the 13-tool `core` pack. Set
`REASONKIT_TOOL_PACK=standard` for 33 everyday workflow tools or
`REASONKIT_TOOL_PACK=full` for the complete 47-tool compatibility surface.
Invalid values warn on stderr and fall back to core. Packs are selected at
startup and require a server restart to change.

## Evidence Contract

ReasonKit Think is intentionally conservative:

- Missing evidence becomes `DATA_DEFICIT`.
- Contradictory evidence becomes `SOURCE_CONFLICT`.
- Unresolved critical claims should block confident consensus.
- Heuristic output is labeled as heuristic.
- Model-backed and retrieval-backed boundaries must fail closed until real
  provider bindings exist.

## Prompt Shapes

Good prompts name the mode, target, constraints, and evidence standard.

```text
Use Explore mode on this refactor. Generate three approaches, score them on
risk/speed/maintainability, prune the weakest, then verify any critical claims
before recommending a path.
```

```text
Use Map mode. Build dependencies and conflicts between these deployment options,
merge the compatible pieces, and return a final rollout plan with a route
decision.
```

```text
Use Test mode. Extract critical claims, classify evidence quality, mark
DATA_DEFICIT or SOURCE_CONFLICT where needed, and tell me whether we can proceed.
```

## Documentation Map

Core:

- `ARCHITECTURE.md` - technical architecture, execution model, provider boundary.
- `MCP_STACK_RESEARCH.md` - primary-source ecosystem findings, product wedge,
  and the sequenced post-v0.2 opportunity map.
- `adr/0001-progressive-disclosure-and-governance-integrity.md` - accepted v0.2
  product and protocol decision.

Primary tools:

- `tools/run_thinking_mode.md`
- `tools/reasoning_autopilot.md`
- `tools/reasoning_intent_router.md`
- `tools/start_deliberation.md`
- `tools/start_skeleton_of_thought.md`
- `tools/run_skeleton_elaboration.md`
- `tools/verify_thoughts.md`
- `tools/run_reasonkit_pipeline.md`
- `tools/run_reasoning_checkpoint.md`
- `tools/consensus_answer.md`
- `tools/export_reasoning_audit.md`

Mode-building tools:

- `tools/expand_thoughts.md`
- `tools/score_thoughts.md`
- `tools/prune_thoughts.md`
- `tools/add_thought_node.md`
- `tools/link_thoughts.md`
- `tools/merge_thought_branches.md`
- `tools/distill_thought_cluster.md`
- `tools/refine_thoughts.md`
- `tools/apply_algorithm_template.md`
- `tools/advanced_reasoning_operators.md`

Prompt packs:

- `prompts/tot-planner-guidance.md`
- `prompts/skeleton-of-thought-pack.md`
- `prompts/diverse-lens-pack.md`
- `prompts/verification-pack.md`
- `prompts/triangulation-pack.md`
- `prompts/decision-routing-pack.md`
- `prompts/hypothesis-rivalry-pack.md`
- `prompts/causal-modeling-pack.md`
- `prompts/tradeoff-analysis-pack.md`
- `prompts/feature-triage-workflow.md`

Resources:

- `resources/thinking-modes.md`
- `resources/feature-triage-workflow.md`
- `resources/session-graph.md`
- `resources/frontier.md`
- `resources/verification-matrix.md`
- `resources/skeleton-phases.md`
- `resources/route-decision.md`
- `resources/config-aliases.md`
- `resources/config-providers.md`
- `resources/telemetry-summary.md`
- `resources/schemas.md`

Client guides:

- `clients/cursor.md`
- `clients/claude-code.md`
- `clients/gemini-cli.md`
- `clients/codex-cli.md`
- `clients/copilot-vscode.md`
- `clients/opencode.md`
- `../examples/client-configs/`

Compatibility checks:

- `../scripts/smoke_test.py`
- `../scripts/client_compat_check.py`
