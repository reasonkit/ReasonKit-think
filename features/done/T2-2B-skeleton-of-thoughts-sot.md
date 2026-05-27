# T2-2B: SoT - Skeleton of Thoughts (Routed Parallel Branch Elaboration)

- **Tier:** 2 - New Reasoning Paradigms
- **Priority:** P2 (upgraded from P3 after research)
- **Status:** IMPLEMENTED - integrated 2026-05-19
- **Effort:** Medium/Large (3-4 days for heuristic + agent-ready MVP; +2-3 days for model-backed async provider later)
- **Depends on:** T1-1A (`add_thought_node`), T1-1B (`ScoringRubric`), T3-3A (`evaluate_reasoning_quality`), T5-5A (richer GoT edge types), current assumption/checkpoint/convergence tools
- **Do not implement before:** schema compatibility, lock-scope, and fail-closed provider-boundary tests are in place

---

## Executive Upgrade

The original plan captured the academic idea but under-specified what would make SoT useful inside `reasonkit-think` as an MCP reasoning orchestrator.

The correct product shape is not "add one more branch strategy." It is a routed orchestration pattern:

1. Decide whether SoT is suitable for the current problem.
2. Generate concise, distinct skeleton branches.
3. Elaborate each skeleton with bounded fanout.
4. Score, verify, checkpoint, and synthesize with existing GoT tools.
5. Preserve provenance and never pretend heuristic template output is model-backed reasoning.

The key architectural decision:

> SoT must be implemented as a first-class phase object and MCP workflow, with `expand_thoughts(strategy="skeleton_first")` as a compatibility shortcut, not as a complex nested `ExpandStrategy` enum variant.

Reason: the current server has Vertex/Gemini-friendly string enum schemas, typed tool structs, and natural-language deserializers. A Rust enum variant like `SkeletonFirst { num_skeletons, elaboration_depth, auto_elaborate }` would make schemas more brittle and would duplicate configuration that belongs in a dedicated tool input.

---

## Current Repository Reality Check

Current source already has these primitives and the SoT plan should use them:

| Existing capability | Why it matters for SoT |
|---|---|
| `add_thought_node` | Lets an agent inject real semantic content instead of relying on server templates. |
| `score_thoughts` + `set_scoring_rubric` | Ranks skeletons and elaborations using explicit weights. |
| `link_thoughts` + richer GoT edge types | Supports explicit dependency, grounding, contradiction, contextualization, and synthesis relationships. |
| `record_assumption` / `set_assumption_status` | Tracks assumptions behind the SoT suitability gate. |
| `apply_reasoning_pattern` | Can seed skeleton families such as debugging, systems-map, dialectical, optimization, or code-reasoning. |
| `run_reasoning_checkpoint` | Provides a pre-merge quality gate. |
| `converge_reasoning` / `merge_thought_branches` / `distill_thought_cluster` | Turns parallel elaborations back into a coherent GoT synthesis. |
| `export_reasoning_audit` / resources | Makes the SoT phase replayable and inspectable. |
| fail-closed provider boundary | Prevents fake model-backed elaboration in heuristic mode. |

MCP reasoning pass against the local current stdio server:

- Deliberation: `delib-1779189035689-1`
- Tools confirmed available: `add_thought_node`, `apply_algorithm_template`, `apply_reasoning_pattern`, `record_assumption`, `run_reasoning_checkpoint`, `converge_reasoning`, `replay_reasoning_session`, and the existing ToT/GoT tools.
- Checkpoint route: `PROCEED_WITH_CAVEATS`
- Verification summary: `2 verified`, `0 conflicts`, `0 deficits`
- Convergence: ready, no blockers
- Key MCP-derived conclusion: SoT should be a structured phase and prompt/resource workflow, not a hidden behavior inside normal expansion.

---

## Research Findings And Triangulation

### Source Matrix

| Claim | Status | Evidence | Design implication |
|---|---:|---|---|
| SoT is two-stage: skeleton first, then expand skeleton points in parallel. | Verified | ICLR 2024 / OpenReview paper; arXiv 2307.15337; Microsoft Research blog; official SoT GitHub. | Model `SkeletonPhase` explicitly; do not flatten into ordinary branches. |
| SoT can reduce wall-clock latency but may increase prompt/API cost. | Verified | Paper reports up to 2.39x speed-up; Microsoft blog notes longer prompts and cost risk. | Add telemetry for token/call estimates and `max_parallel`; expose cost caveats. |
| SoT is unsuitable for some tasks, especially step-by-step reasoning, short answers, math, and many coding tasks. | Verified | Paper introduces SoT-R router; Microsoft blog states math/coding/stepwise tasks are poor fits. | Implement a suitability/router gate and fail closed to normal ToT/AoT/ReAct when not suitable. |
| Router false positives are worse than false negatives. | Verified | Paper says false positives degrade quality and are penalized more in trained router design. | Router should be conservative by default. `force=true` must be explicit. |
| ToT remains the better abstraction for search/backtracking. | Verified | ToT paper frames deliberate exploration, self-evaluation, and backtracking. | SoT should not replace ToT; it should provide broad independent elaboration when branches are separable. |
| GoT is the right abstraction after elaboration. | Verified | GoT paper models LLM thoughts as graph vertices and edges, enabling merge, distill, and feedback loops. | After elaboration, use GoT merge/distill/checkpoint instead of naive concatenation. |
| Self-consistency supports sampling multiple reasoning paths before selecting a final answer. | Verified | Self-consistency paper samples diverse reasoning paths and selects the most consistent answer. | Optional consensus strategy should compare skeleton outputs and disagreement before final answer. |
| Tokio can run task sets and bound outgoing parallel work. | Verified | Tokio `JoinSet` tracks async tasks; Tokio `Semaphore` examples bound outgoing requests. | Async provider mode should use snapshot -> `JoinSet` + `Semaphore` -> commit, never hold store lock across awaits. |

### Primary Sources

- SoT paper: <https://openreview.net/forum?id=mqVgBbNCm9>
- SoT arXiv: <https://arxiv.org/abs/2307.15337>
- SoT official implementation: <https://github.com/imagination-research/sot>
- Microsoft Research SoT blog: <https://www.microsoft.com/en-us/research/blog/skeleton-of-thought-parallel-decoding-speeds-up-and-improves-llm-output/>
- Microsoft Research publication page: <https://www.microsoft.com/en-us/research/publication/skeleton-of-thought-large-language-models-can-do-parallel-decoding/>
- Tree of Thoughts: <https://arxiv.org/abs/2305.10601>
- Graph of Thoughts: <https://arxiv.org/abs/2308.09687>
- Self-consistency: <https://arxiv.org/abs/2203.11171>
- Tokio `JoinSet`: <https://docs.rs/tokio/latest/tokio/task/struct.JoinSet.html>
- Tokio `Semaphore`: <https://docs.rs/tokio/latest/tokio/sync/struct.Semaphore.html>

### Research Corrections To Original Plan

The original plan referenced "Parallel Reasoning (Salimans & Ho, 2022)" as if it directly supported language reasoning. That is too indirect for this feature. Keep diffusion/parallel sampling as background only; do not use it as a core implementation justification.

The original plan also implied fallback template elaboration is equivalent to SoT. It is not. In heuristic mode, the server can preserve the SoT structure and produce prompt scaffolds, but real semantic elaboration must come from the calling agent or a future model-backed provider.

---

## Problem Statement

Current `expand_thoughts` creates multiple branches, but those branches are generic templates and are not tracked as a cohesive two-stage SoT run. Agents need a way to:

- quickly create multiple high-level skeletons,
- elaborate each skeleton independently,
- preserve phase provenance,
- avoid using SoT for bad-fit tasks,
- merge the elaborations back into the GoT DAG,
- and audit why a final synthesis was safe to produce.

Without this feature, agents either overuse normal ToT for broad multi-aspect questions or manually create SoT-like branches with no phase tracking, no router, no cost controls, and no reliable merge/readiness gate.

---

## Product Contract

### What SoT Is In `reasonkit-think`

SoT is a phase-structured reasoning workflow for multi-aspect, independently elaborable questions.

Good fits:

- architecture tradeoffs with several independent lenses,
- incident response plans with independent hypotheses,
- product strategy with separable stakeholder views,
- design reviews where multiple frameworks can be elaborated independently,
- long-form planning or research synthesis where outline points can be expanded separately.

Bad fits:

- short factual questions,
- binary yes/no decisions,
- proofs or calculations where each step depends on prior steps,
- code debugging where the next observation depends on the previous test,
- tasks requiring tool calls in strict order.

### What SoT Is Not

- Not a replacement for ToT search/backtracking.
- Not a replacement for AoT when strict algorithmic sequencing matters.
- Not a factual verifier.
- Not model-backed parallel reasoning unless a real provider binding is active.
- Not a promise of lower cost; it can reduce wall-clock latency while increasing total calls/tokens.

---

## Recommended User-Facing Flow

```text
1. start_deliberation(goal, mode="got" or "reasonkit")
2. start_skeleton_of_thought(...)
   - runs suitability gate
   - creates skeleton nodes
   - records a SkeletonPhase
3. run_skeleton_elaboration(...)
   - creates bounded elaboration nodes or prompt-pack tasks
   - optionally scores elaborations
4. run_reasoning_checkpoint(...)
5. verify_thoughts(...) for critical claims
6. converge_reasoning(...) or merge_thought_branches(...)
7. consensus_answer(...)
8. export_reasoning_audit(...)
```

Compatibility shortcut:

```json
{
  "tool": "expand_thoughts",
  "arguments": {
    "deliberation_id": "<id>",
    "from_node_ids": ["<root>"],
    "strategy": "skeleton_first",
    "count": 4
  }
}
```

This shortcut should create skeleton nodes and a `SkeletonPhase`, but advanced configuration belongs in `start_skeleton_of_thought`.

---

## New Tool 1: `start_skeleton_of_thought`

### Purpose

Create a routed SoT phase with suitability metadata and skeleton nodes.

### Input

```rust
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct StartSkeletonOfThoughtInput {
    deliberation_id: String,
    #[serde(default)]
    source_node_id: Option<String>,
    #[serde(default)]
    num_skeletons: Option<i64>,        // default 4, clamp 2..10
    #[serde(default)]
    skeleton_style: Option<SkeletonStyle>,
    #[serde(default)]
    suitability_policy: Option<SotSuitabilityPolicy>,
    #[serde(default)]
    force: Option<bool>,               // default false
    #[serde(default)]
    branch_labels: Option<Vec<String>>,
    #[serde(default)]
    auto_elaborate: Option<bool>,      // default false in MVP
}
```

### Supporting Types

```rust
#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum SkeletonStyle {
    MultiLens,          // default: perspectives/frameworks
    Decomposition,      // parts of a plan or answer
    HypothesisSet,      // rival explanations
    StakeholderViews,   // user/operator/security/business/etc.
    ImplementationPlan, // phases/workstreams
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum SotSuitabilityPolicy {
    Conservative, // default: avoid false positives
    Balanced,
    Permissive,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum SotSuitabilityDecision {
    Suitable,
    Marginal,
    Unsuitable,
}
```

### Output

```rust
struct StartSkeletonOfThoughtResult {
    deliberation_id: String,
    phase_id: String,
    source_node_id: String,
    suitability: SotSuitabilityReport,
    skeleton_node_ids: Vec<String>,
    frontier_nodes: Vec<String>,
    next_recommended_tools: Vec<String>,
    analysis: AnalysisMetadata,
}
```

### Suitability Report

```rust
struct SotSuitabilityReport {
    decision: SotSuitabilityDecision,
    score: f64, // 0..1 heuristic routing confidence, not semantic truth
    positive_signals: Vec<String>,
    negative_signals: Vec<String>,
    recommended_fallback: Option<String>, // "tot", "aot", "react", "direct"
    blocked: bool,
}
```

### Suitability Heuristics

Start conservative. Score SoT higher when:

- goal contains multi-aspect language: "compare", "plan", "strategy", "framework", "approaches", "perspectives", "architecture", "roadmap";
- expected answer is long or plan-like;
- constraints mention multiple stakeholders or criteria;
- current graph has broad frontier or multiple branches;
- `SkeletonStyle` implies separable lenses.

Score SoT lower when:

- goal asks for "calculate", "prove", "debug exact error", "single answer", "yes/no", "next command";
- constraints require strict sequence or tool-result dependency;
- current session already has strong ordering edges like `temporally_precedes`;
- max node budget is too low for skeleton fanout.

Default behavior:

- `Suitable`: create skeletons.
- `Marginal`: create skeletons only if `force=true` or policy is permissive.
- `Unsuitable`: return structured result with `blocked=true`, no graph mutation, and recommended fallback.

This mirrors SoT-R's core lesson: false positives are worse than missed opportunities.

---

## New Tool 2: `run_skeleton_elaboration`

### Purpose

Elaborate skeleton nodes into bounded subtrees, preserving provenance and phase state.

### Input

```rust
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct RunSkeletonElaborationInput {
    deliberation_id: String,
    #[serde(default)]
    phase_id: Option<String>,
    #[serde(default)]
    skeleton_node_ids: Option<Vec<String>>,
    #[serde(default)]
    elaboration_depth: Option<i64>,    // default 3, clamp 1..8
    #[serde(default)]
    max_parallel: Option<i64>,         // default min(4, skeleton_count)
    #[serde(default)]
    mode: Option<SkeletonElaborationMode>,
    #[serde(default)]
    score_after: Option<bool>,         // default true
    #[serde(default)]
    checkpoint_after: Option<bool>,    // default true
    #[serde(default)]
    merge_after: Option<bool>,         // default false
}
```

### Modes

```rust
#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum SkeletonElaborationMode {
    PromptPack,          // returns prompts; caller/agent writes content
    HeuristicScaffold,   // creates deterministic scaffold nodes
    ModelBacked,         // fail-closed until provider binding exists
}
```

Default mode should be `HeuristicScaffold` for compatibility, but the result must clearly say it did not perform semantic elaboration.

For best agent usefulness, include `prompt_pack` in every result. The calling agent can use those prompts to create real content with `add_thought_node`.

### Output

```rust
struct RunSkeletonElaborationResult {
    deliberation_id: String,
    phase_id: String,
    mode: SkeletonElaborationMode,
    status: SkeletonElaborationStatus,
    elaboration_node_ids_by_skeleton: HashMap<String, Vec<String>>,
    prompt_pack: Vec<SkeletonElaborationPrompt>,
    scored_node_ids: Vec<String>,
    checkpoint_id: Option<String>,
    merge_node_id: Option<String>,
    limitations: Vec<String>,
    analysis: AnalysisMetadata,
}
```

```rust
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum SkeletonElaborationStatus {
    PromptPackReady,
    HeuristicNodesCreated,
    ModelBackedUnavailable,
    PartiallyComplete,
    Complete,
}
```

---

## Session State

Use a map, not a single optional phase. One deliberation can contain multiple SoT runs.

```rust
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct SkeletonPhase {
    phase_id: String,
    source_node_id: String,
    state: SkeletonPhaseState,
    style: SkeletonStyle,
    suitability: SotSuitabilityReport,
    skeleton_node_ids: Vec<String>,
    elaboration_node_ids_by_skeleton: HashMap<String, Vec<String>>,
    prompt_pack: Vec<SkeletonElaborationPrompt>,
    score_run_ids: Vec<String>,
    checkpoint_ids: Vec<String>,
    merge_node_id: Option<String>,
    stale: bool,
    created_at: String,
    updated_at: String,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum SkeletonPhaseState {
    NotStarted,
    SuitabilityBlocked,
    SkeletonsGenerated,
    ElaborationInProgress,
    ElaborationComplete,
    Merged,
    Stale,
}
```

Add to `DeliberationSession`:

```rust
#[serde(default)]
skeleton_phases: HashMap<String, SkeletonPhase>,
```

Resource:

```text
reasoning://session/{id}/skeleton-phases
reasoning://session/{id}/skeleton-phase/{phase_id}
```

Audit export must include `skeleton_phases`.

---

## Node And Edge Model

### Skeleton Nodes

Skeleton nodes:

- `parent_ids = [source_node_id]`
- `branch_id = "sot:{phase_id}:skel:{index}"`
- tags:
  - `sot`
  - `skeleton`
  - `sot_phase_1`
  - `sot_phase:{phase_id}`
  - `style:{skeleton_style}`
- provenance:
  - heuristic: `sot_skeleton_scaffold_heuristic`
  - agent-authored: `agent_authored_sot_skeleton`
  - model-backed: unavailable until real binding

### Elaboration Nodes

Elaboration nodes:

- `parent_ids = [skeleton_node_id]`
- `branch_id = same skeleton branch`
- tags:
  - `sot`
  - `elaboration`
  - `sot_phase_2`
  - `sot_phase:{phase_id}`
  - `skeleton:{skeleton_node_id}`
- provenance must state whether the content is heuristic scaffold, prompt-pack, agent-authored, or model-backed.

### Edges

Use existing GoT edge types:

| Edge | Direction | Kind | Rationale |
|---|---|---|---|
| skeleton -> source | skeleton to source | `depends_on` | Skeleton is derived from the source problem. |
| elaboration -> skeleton | elaboration to skeleton | `depends_on` | Elaboration expands one skeleton only. |
| skeleton A -> skeleton B | optional | `conflicts` / `analogous_to` | Capture overlap or contradiction between lenses. |
| summary -> elaborations | summary to elaboration nodes | `depends_on` | Final synthesis depends on elaborated evidence. |
| elaboration -> summary | optional | `supports` | Preserve support direction for graph browsing. |

Do not insert strict edges before validating cycle safety and capacity limits.

---

## Heuristic Scaffold Content

In heuristic mode, the server must not claim semantic reasoning. It should create short scaffolds that tell the agent what to fill in.

Example skeleton scaffolds for `MultiLens`:

1. `Requirements lens: acceptance criteria, constraints, failure modes`
2. `Implementation lens: modules, state transitions, integration boundaries`
3. `Verification lens: tests, evidence, rollback, observability`
4. `Operations lens: latency, concurrency, deployment, maintenance`

Example elaboration prompts:

```text
For skeleton <id> "Verification lens", add one concrete thought for:
1. critical claim/evidence mapping
2. regression tests and schema checks
3. telemetry or audit signal needed before convergence
```

The result should say:

```json
{
  "mode": "heuristic_scaffold",
  "limitations": [
    "deterministic scaffold only; caller must add semantic content",
    "no LLM provider was invoked",
    "not a calibrated assessment of solution quality"
  ]
}
```

---

## Async Provider Design (Future Model-Backed Phase)

The current provider boundary is fail-closed. Do not implement fake model calls.

When a real provider exists:

1. Lock store briefly.
2. Snapshot skeleton nodes, source node, phase id, limits, provider config.
3. Mark phase `ElaborationInProgress`.
4. Drop store lock.
5. Run bounded provider calls.
6. Re-lock store.
7. Validate phase is not stale, limits still allow insertion, and nodes still exist.
8. Insert elaboration nodes and edges.
9. Mark complete and persist.

### Tokio Recommendation

Use `tokio::task::JoinSet` for cancelable task collection and `tokio::sync::Semaphore` for bounded provider/API concurrency.

Implementation notes:

- `JoinSet` returns tasks in completion order; preserve skeleton order by carrying `(skeleton_index, skeleton_id, result)` and sorting before commit.
- `JoinSet::join_all` panics on task failure; use `join_next` loop and collect partial failures instead.
- `Semaphore` requires adding Tokio's `sync` feature in `Cargo.toml`.
- Never hold `std::sync::Mutex` across `.await`.
- Set `max_parallel <= min(num_skeletons, session.limits.max_branches_per_expand, provider_limit)`.

Cargo change for async provider phase:

```toml
tokio = { version = "1.52", features = ["io-std", "macros", "rt", "rt-multi-thread", "sync", "time"] }
```

`time` is needed if we add provider call timeouts.

---

## Tool Router And Prompt Integration

### Natural Language Triggers

Add aliases:

- `skeleton`
- `outline first`
- `parallel branches`
- `parallel elaboration`
- `multi-aspect answer`
- `answer in independent lenses`
- `SoT`
- `skeleton-of-thought`

Router behavior:

- If trigger includes "parallel" or "skeleton" and the goal is multi-aspect: suggest `start_skeleton_of_thought`.
- If trigger includes math/proof/step-by-step/debug exact failure: suggest `apply_algorithm_template`, `expand_thoughts`, or `reasoning_autopilot` instead.
- Always include `run_reasoning_checkpoint` before `consensus_answer`.

### New Prompt

Add prompt:

```text
skeleton-of-thought-pack
```

Prompt contract:

```text
Use SoT only when the answer can be decomposed into independent points or lenses.
First run the suitability gate.
Keep skeletons short and mutually distinct.
Elaborate one skeleton at a time without leaking content from other skeletons.
After elaboration, verify critical claims and run a checkpoint before synthesis.
Use GoT merge/distill for final convergence.
```

---

## Integration With Existing Tools

| Stage | Preferred tool | Notes |
|---|---|---|
| Start | `start_deliberation` | Use `mode="got"` or `mode="reasonkit"`. |
| Suitability | `start_skeleton_of_thought` | Built-in gate; may block mutation. |
| Skeleton creation | `start_skeleton_of_thought` or `expand_thoughts(strategy="skeleton_first")` | Dedicated tool is canonical. |
| Agent-authored skeletons | `add_thought_node` | Use when caller wants semantic control. |
| Pattern seeding | `apply_reasoning_pattern` | Useful before SoT for debugging/systems/dialectical styles. |
| Assumptions | `record_assumption` | Record why SoT is appropriate. |
| Elaboration | `run_skeleton_elaboration` | Prompt pack or scaffold in MVP. |
| Ranking | `score_thoughts` | Score skeletons and elaborations separately. |
| Quality gate | `run_reasoning_checkpoint` | Required before synthesis. |
| Verification | `verify_thoughts` | Required for critical claims from elaborations. |
| Synthesis | `converge_reasoning`, `merge_thought_branches`, `distill_thought_cluster` | Do not concatenate blindly. |
| Final answer | `consensus_answer` | Must respect verification/assumption blockers. |
| Audit | `export_reasoning_audit`, `replay_reasoning_session` | Include skeleton phase resources. |

---

## MVP Implementation Plan

### Phase 0 - Plan Acceptance Gate

- Confirm this feature is not trying to provide real model-backed generation.
- Confirm that heuristic mode returns scaffolds and prompt packs only.
- Confirm SoT-R style suitability gate is mandatory.

Exit criteria:

- The feature file contains source-backed research findings and rubber-duck critique.
- Existing current code surface has been inspected.

### Phase 1 - Data Model And Resources

Files:

- `src/main.rs`
- `docs/ARCHITECTURE.md`
- `scripts/smoke_test.py`
- `docs/tools/skeleton_of_thought.md`

Tasks:

1. Add `SkeletonPhase`, `SkeletonPhaseState`, `SkeletonStyle`, `SotSuitabilityReport`, `SkeletonElaborationMode`, `SkeletonElaborationStatus`.
2. Add `skeleton_phases: HashMap<String, SkeletonPhase>` to `DeliberationSession` with `#[serde(default)]`.
3. Add `reasoning://session/{id}/skeleton-phases`.
4. Add audit export field.
5. Add backward-compat test: old session JSON without `skeleton_phases` deserializes.

Tests:

- session JSON backward compatibility,
- resource returns empty phase map for new sessions,
- audit includes skeleton phases.

### Phase 2 - Suitability Gate And Skeleton Generation

Tasks:

1. Add `start_skeleton_of_thought` tool.
2. Implement conservative suitability heuristic.
3. If blocked, return no mutation.
4. If allowed, create skeleton nodes, parent indexes, strict dependency edges, and phase record.
5. Add `ExpandStrategy::from_text` support for `"skeleton_first"`, `"sot"`, `"outline first"` as compatibility mode.

Important: do not add a nested structured `ExpandStrategy::SkeletonFirst { ... }` variant. Keep schemas simple.

Tests:

- unsuitable short factual question blocks by default,
- `force=true` allows marginal/unsuitable with explicit note,
- `num_skeletons` clamps 2..10,
- skeleton nodes are tagged and linked,
- capacity failure is atomic,
- Vertex schema test covers `StartSkeletonOfThoughtInput`.

### Phase 3 - Elaboration Operator

Tasks:

1. Add `run_skeleton_elaboration`.
2. MVP mode: `HeuristicScaffold` creates bounded prompt/scaffold nodes.
3. Always return `prompt_pack`.
4. Add optional `score_after`.
5. Add optional `checkpoint_after`.
6. Add optional `merge_after=false` default.
7. Update phase state.

Tests:

- elaboration creates nodes under each skeleton,
- elaboration respects `elaboration_depth`,
- `max_edges`/`max_nodes` failures are atomic,
- no skeletons -> structured error,
- repeated elaboration is idempotent or clearly rejected unless `rerun=true` is added later,
- prompt pack is returned in heuristic mode,
- `ModelBacked` mode returns `ModelBackedUnavailable` until real provider exists.

### Phase 4 - GoT Synthesis Integration

Tasks:

1. If `merge_after=true`, merge elaboration frontier nodes, not skeleton nodes only.
2. Attach `depends_on` edges from merge summary to elaboration nodes.
3. Run `run_reasoning_checkpoint` after merge.
4. Mark phase `Merged`.
5. Ensure `converge_reasoning` sees no unresolved phase blockers.

Tests:

- merge uses elaboration nodes,
- checkpoint blocks low quality,
- `consensus_answer` remains blocked if critical assumptions/verification fail.

### Phase 5 - Telemetry And Observability

Metrics to add:

- `reasonkit.think.sot.suitability` counter by decision,
- `reasonkit.think.sot.skeletons_created` counter,
- `reasonkit.think.sot.elaborations_created` counter,
- `reasonkit.think.sot.phase_latency` histogram,
- `reasonkit.think.sot.parallelism_requested` histogram,
- `reasonkit.think.sot.blocked` counter by fallback.

Resource additions:

- include SoT metrics in `reasoning://telemetry/summary`,
- include phase count and current phase ids in `reasoning://session/{id}/skeleton-phases`.

Tests:

- telemetry summary updates after skeleton and elaboration calls.

### Phase 6 - Async Provider Extension (Not MVP)

Only after a real provider binding exists:

1. Make provider elaboration trait async.
2. Use snapshot -> drop lock -> `JoinSet` + `Semaphore` -> commit.
3. Add timeout and partial-failure handling.
4. Add retries only at provider boundary, not around store mutation.
5. Expose provider limitations in output.

Tests:

- bounded parallelism with fake async provider,
- partial failure produces `PartiallyComplete`,
- order is deterministic after commit,
- no lock held across await, tested by forced delay provider,
- cancellation/timeout leaves phase recoverable.

---

## Rubber-Duck Critique

### Failure Verdict

The original feature plan would likely produce a polished but misleading SoT feature if implemented as written.

### Probability Of Failure In Original Form

Estimated 0.65, medium confidence.

Rationale:

- It assumed SoT is broadly useful without a router.
- It treated template fallback as if it preserved the value of parallel reasoning.
- It proposed a nested enum shape that conflicts with current MCP schema ergonomics.
- It did not define how skeletons become verifiable or how they converge.
- It did not account for cost and fanout explosion.

### Future Autopsy

If the original plan failed, it would fail this way:

1. Agents trigger SoT for math/debugging tasks and get worse reasoning.
2. The server creates skeleton-looking nodes that are just generic templates.
3. Users believe the server performed parallel semantic reasoning when it did not.
4. The graph grows quickly without enough scoring, verification, or merge discipline.
5. `consensus_answer` receives poorly grounded frontier nodes and produces caveated noise.
6. The tool becomes hard to explain because `expand_thoughts` silently behaves differently depending on a complex strategy variant.

### Steel-Man Then Refute

Strongest case for the original plan:

- Adding `SkeletonFirst` to `ExpandStrategy` keeps the API small.
- `run_skeleton_elaboration` naturally mirrors the SoT paper.
- Template fallback lets the feature work before model providers exist.

Why that still breaks:

- Small API is not the same as clear API. SoT has phase state, router decisions, fanout controls, prompt packs, and synthesis requirements.
- The paper's value comes from semantic point expansion and real parallel model calls. Template fallback only preserves scaffolding.
- Without a suitability gate, SoT's failure modes become user-visible quality regressions.

### Kill Shots

1. No router = predictable misuse.
2. No honest provider boundary = fake reasoning risk.
3. No phase state = no auditability.
4. No merge/checkpoint discipline = graph bloat.
5. No cost/parallelism limits = runaway fanout.

### Present-Day Recommendation

Implement the routed, phase-based MVP first. Defer true async/model-backed parallel elaboration until the provider boundary is real.

---

## Acceptance Criteria

- [x] `start_skeleton_of_thought` exists and has Vertex-friendly schema.
- [x] `expand_thoughts(strategy="skeleton_first")` works as compatibility shorthand.
- [x] Suitability gate blocks bad-fit tasks by default.
- [x] `SkeletonPhase` is persisted and exported.
- [x] `reasoning://session/{id}/skeleton-phases` works.
- [x] Skeleton nodes have correct tags, branches, parent ids, and dependency edges.
- [x] `run_skeleton_elaboration` returns prompt pack and creates heuristic scaffold nodes without claiming semantic generation.
- [x] Elaboration nodes are grouped by skeleton id.
- [x] `score_after` ranks elaborations.
- [x] `checkpoint_after` persists readiness gate.
- [x] `merge_after` uses elaboration nodes and updates phase state.
- [x] `consensus_answer` remains blocked by unresolved assumptions/verification.
- [x] `skeleton-of-thought-pack` prompt is listed.
- [x] `reasoning_intent_router` suggests SoT only for suitable natural-language triggers.
- [x] Smoke test covers full flow.
- [x] Unit tests cover router, phase state, resource output, atomic limit rejection, and stale phase handling.
- [x] Docs clearly state heuristic mode limitations.

---

## Test Matrix

| Test | Expected |
|---|---|
| Multi-aspect architecture goal | `Suitable`, skeleton nodes created. |
| "What is 2+2?" | `Unsuitable`, no mutation. |
| "Prove this theorem step by step" | fallback recommendation: AoT/ToT, no SoT by default. |
| `num_skeletons=999` | clamped to 10. |
| `max_nodes` nearly exhausted | structured `limit_reached`, no partial phase. |
| Existing old persisted session | deserializes with empty `skeleton_phases`. |
| Re-run elaboration same phase | reject or idempotent result; no duplicate nodes. |
| `ModelBacked` without provider | `ModelBackedUnavailable`, no fake content. |
| `merge_after=true` | merge node created from elaboration nodes. |
| unresolved critical assumption | checkpoint/convergence blocked. |
| telemetry read after SoT | counters updated. |

---

## Documentation Updates

Add:

- `docs/tools/start_skeleton_of_thought.md`
- `docs/tools/run_skeleton_elaboration.md`
- `docs/prompts/skeleton-of-thought-pack.md`
- `docs/resources/skeleton-phases.md`

Update:

- `README.md` natural wording triggers,
- `docs/ARCHITECTURE.md` data model and pipeline diagram,
- `scripts/smoke_test.py`,
- `docs/README.md`.

---

## Example MCP Flow

```json
{
  "tool": "start_skeleton_of_thought",
  "arguments": {
    "deliberation_id": "delib-123",
    "num_skeletons": 4,
    "skeleton_style": "multi_lens",
    "suitability_policy": "conservative"
  }
}
```

```json
{
  "tool": "run_skeleton_elaboration",
  "arguments": {
    "deliberation_id": "delib-123",
    "phase_id": "sot-456",
    "elaboration_depth": 3,
    "max_parallel": 4,
    "mode": "heuristic_scaffold",
    "score_after": true,
    "checkpoint_after": true,
    "merge_after": false
  }
}
```

```json
{
  "tool": "converge_reasoning",
  "arguments": {
    "deliberation_id": "delib-123",
    "strategy": "balanced",
    "require_verified_assumptions": true
  }
}
```

---

## Open Questions Before Implementation

1. Should `start_skeleton_of_thought` create semantic skeletons in heuristic mode, or only scaffold labels/prompts? Recommendation: scaffold labels/prompts only.
2. Should `merge_after=true` call `merge_thought_branches` internally or duplicate merge logic? Recommendation: reuse store helper logic where possible, but ensure source nodes are elaborations.
3. Should SoT phase state allow multiple elaboration runs? Recommendation: reject duplicate elaboration in MVP; add `rerun=true` later.
4. Should suitability gate record assumptions automatically? Recommendation: yes, record a non-critical assumption for why SoT was chosen, and critical assumptions only when user sets them.
5. Should the feature move to done if model-backed mode is unavailable? Recommendation: yes for heuristic/agent-ready MVP, as long as docs say model-backed is unavailable.

---

## Final Route Decision

`PROCEED_WITH_CAVEATS`

This feature is worth implementing, but only in the routed, phase-based form above. The original plan's simple `SkeletonFirst` enum variant is insufficient and should be replaced by a dedicated SoT workflow plus an `expand_thoughts` compatibility shortcut.
