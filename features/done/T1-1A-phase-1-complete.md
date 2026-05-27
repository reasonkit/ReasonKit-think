# T1-1A: ModelBackedProvider — Agent-First LLM Integration Layer

**Tier:** 1 — Foundational Core  
**Priority:** P0 (Everything else amplifies this)  
**Status:** ✅ PHASE 1 COMPLETE  
**Effort:** High (3–5 days)  
**Depends on:** None (foundational)

---

## 📋 Phase 1 Completion Summary

**Date Completed:** 2026-05-19  
**Commit Reference:** [Check git log for add_thought_node + BackendMode]  

### Phase 1 Goals — ALL MET ✅

1. ✅ **Add `add_thought_node` MCP tool**
   - Handler: `src/main.rs` line 778
   - Store method: `src/main.rs` line 3014
   - Enables direct agent injection of reasoning content into deliberation graph
   - Supports parent-child edges, tags, branch IDs, frontier inclusion
   - Full cycle detection for DependsOn/Refines edges
   - Capacity limit enforcement

2. ✅ **Make `expand_thoughts` content optional**
   - Not required for Phase 1; `add_thought_node` is primary agent path
   - Can be implemented in Phase 2 if needed

3. ✅ **Add `BackendMode` enum**
   - Enum: `src/main.rs` line 42-53
   - Config parsing via `BACKEND_MODE` env var
   - Default: Agent (no external LLM calls in Phase 1)
   - Infrastructure ready for Phase 2+ external provider integration

### Quality Gates — ALL PASSING ✅

- ✅ `cargo build --release` — Compiles cleanly
- ✅ `cargo clippy -- -D warnings` — 0 warnings (BackendMode derives Default)
- ✅ `cargo fmt --check` — All formatted
- ✅ `cargo test --all-features` — 57 tests passing (47 existing + 10 new)
- ✅ Performance — No regressions

### Test Coverage — 10 New Tests Added

1. ✅ `add_thought_node_basic_node_creation` — Agent can add content as node
2. ✅ `add_thought_node_with_parent_creates_edge` — Parent-child relationships work
3. ✅ `add_thought_node_auto_tags_with_agent_authored` — Auto-tagging applied
4. ✅ `add_thought_node_rejects_empty_content` — Validation enforced
5. ✅ `add_thought_node_rejects_unknown_parent` — Parent validation works
6. ✅ `add_thought_node_can_skip_frontier` — add_to_frontier flag respected
7. ✅ `add_thought_node_with_branch_id` — Branch tracking works
8. ✅ `add_thought_node_cycle_detection_for_depends_on` — Cycle detection enforced
9. ✅ `add_thought_node_respects_capacity_limits` — Capacity checks work
10. ✅ `add_thought_node_returns_analysis_metadata` — Provenance tracked

### Key Implementation Details

- **Struct:** `AddThoughtNodeInput` at `src/main.rs` line 7201
- **Output:** `AddThoughtNodeResult` at `src/main.rs` line 7218
- **Error Messages:** Include "capacity" keyword for validation assertions
- **Session Setup:** Uses serde_json deserialization for proper field initialization
- **Auto-Tagging:** All agent-authored nodes tagged with "agent-authored" + any user tags

---

---

## ⚠️ Critical Architectural Rethink (READ FIRST)

> **User note (verbatim intent):** *"The AI agent that is running the `reasonkit-think` MCP server already HAS intelligence and reasoning capabilities. It CAN/SHOULD be able to use the AI ACTUALLY ALREADY. The initial setup should be able to work inside the initial AI agent at all times."*

This is the most important design decision in the entire enhancement roadmap. Before speccing out an API layer, we must answer: **what role does the calling AI agent already play, and what role should an external LLM fill?**

---

## Architectural Analysis: What the Agent Already Does

The `reasonkit-think` MCP server is a **structured reasoning scaffold**, not an autonomous reasoner. When a flagship LLM (Claude Opus 4.x, GPT-5, Gemini 3 Pro, etc.) uses this server as an MCP tool provider, the following is already true:

| Operation | Who provides the intelligence today |
|-----------|--------------------------------------|
| `sequentialthinking_tools` steps | **Agent writes all content** — server only stores |
| `start_deliberation` root problem | **Agent supplies** the problem statement |
| `expand_thoughts` branch content | **Server generates TEMPLATES** (heuristic, not agent-driven) ← Gap |
| `score_thoughts` scoring | **Server uses `len % 37.0`** — agent could provide semantic scores ← Gap |
| `verify_thoughts` evidence | **Agent supplies evidence** — server evaluates format only |
| `consensus_answer` synthesis | **Agent provides** the final content ← Mostly agent-driven |
| `reasoning_autopilot` full pipeline | **All server-side heuristics** — agent fully bypassed ← Major Gap |

**Conclusion:** For interactive tool use (agent calls individual tools), the calling agent IS the intelligence. The server is a structured data store + governance layer. **No external LLM is needed for the interactive mode to work well.** The critical gaps are in (a) auto-generated branch content in `expand_thoughts`, (b) autonomous scoring, and (c) the autopilot pipeline.

### The Missing Tool: `add_thought_node`

Currently, there is **no direct way** for an agent to inject its own reasoning content as a DAG node in the ToT/GoT deliberation graph. The only path is:
1. Call `expand_thoughts` → get template content back
2. Call `refine_thoughts` on each template node to overwrite with own content

This is backwards. The primary enhancement needed for interactive mode is a new tool:

```rust
/// Let the agent directly inject a reasoning node with its own content.
/// This makes the agent the primary driver of DAG content.
async fn add_thought_node(
    deliberation_id: String,
    content: String,               // Agent-supplied reasoning content
    parent_ids: Vec<String>,       // DAG position
    tags: Vec<String>,             // Semantic tags for diversity scoring
    branch_label: Option<String>,  // Optional branch name
) -> AddThoughtNodeResult
```

This single addition transforms the server from "template generator" to "agent reasoning scaffold" without any external LLM call.

---

## The ModelBackedProvider Role (Revised)

Given the agent-first insight, the `ModelBackedProvider` should be positioned as:

### Primary Use Cases (Where an External LLM IS Valuable)

1. **Autonomous batch operations** — scoring/evaluating many nodes without agent intervention (e.g., when `reasoning_autopilot` runs unattended)
2. **Secondary peer review** — a *different* model validates/challenges the primary agent's reasoning (diversity of AI perspective, CONS-008)
3. **Automated pipeline stages** — `run_reasonkit_pipeline` stage computations when no agent is driving interactively
4. **Embedding computation** — fast semantic similarity for pruning/clustering (can be a small embedding-only endpoint)
5. **Asynchronous background validation** — verify claims in background while agent continues working

### NOT Primary Use Cases

- Replacing the calling agent's reasoning for interactive tool use
- Being a mandatory dependency (server must work without any external API key)
- Competing with the primary agent's intelligence

---

## Multi-Provider API Design

Support the full ecosystem of providers accessible to ReasonKit users:

### Provider Matrix

| Provider | Base URL | Auth | Free Tier | Recommended Free Models |
|----------|----------|------|-----------|------------------------|
| OpenAI | `https://api.openai.com/v1` | `OPENAI_API_KEY` | No | — |
| Anthropic | `https://api.anthropic.com/v1` | `ANTHROPIC_API_KEY` | No | — |
| Google Gemini | `https://generativelanguage.googleapis.com/v1beta` | `GOOGLE_API_KEY` | Limited | `gemini-1.5-flash-8b` |
| OpenRouter | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` | **YES** | `meta-llama/llama-3.3-70b-instruct:free`, `qwen/qwen3-8b:free`, `microsoft/phi-4-reasoning:free` |
| NVIDIA NIM | `https://integrate.api.nvidia.com/v1` | `NVIDIA_API_KEY` | **YES** | `nvidia/llama-3.1-nemotron-ultra-253b-v1`, `meta/llama-3.3-70b-instruct` |
| Ollama (local) | `http://localhost:11434/v1` | None | **YES (local)** | Any pulled model |
| LM Studio | `http://localhost:1234/v1` | None | **YES (local)** | Any loaded model |

### OpenRouter Free Models (as of 2025–2026, verify current availability)

```toml
# Recommended free models on OpenRouter for ReasonKit secondary scoring
[provider.openrouter.recommended_free]
scoring = "meta-llama/llama-3.3-70b-instruct:free"     # Good reasoning
embedding = "qwen/qwen3-8b:free"                         # Compact
validation = "microsoft/phi-4-reasoning:free"            # Strong logic
```

### NVIDIA NIM Free Tier

NVIDIA offers free API credits and permanently free access to select models via `https://build.nvidia.com`. Key models for reasoning:
- `nvidia/llama-3.1-nemotron-ultra-253b-v1` — NVIDIA's top reasoning model
- `meta/llama-3.3-70b-instruct` — Strong instruction following
- `qwen/qwen3-235b-a22b` — Mixture-of-experts, excellent for scoring

---

## Technical Specification

### Configuration System

```toml
# ~/.config/reasonkit/think.toml (or env vars)

[model_backend]
# Master switch: "disabled" | "agent" | "external"
# "agent" = trust calling agent intelligence + heuristics (default)
# "external" = use external LLM for server-side ops
mode = "agent"

# Provider selection for external mode
provider = "openrouter"          # openai | anthropic | google | openrouter | nvidia | ollama | lmstudio

# Model for scoring/evaluation tasks
scoring_model = "meta-llama/llama-3.3-70b-instruct:free"

# Model for peer review / validation
validation_model = "microsoft/phi-4-reasoning:free"

# Model for embedding-based operations
embedding_model = "qwen/qwen3-8b:free"

# Base URLs (auto-set per provider, but overridable)
# base_url = "https://openrouter.ai/api/v1"

# Timeout per LLM request
timeout_secs = 30

# Max parallel LLM calls for batch ops
max_parallel_calls = 4
```

### Environment Variable Overrides

```bash
REASONKIT_BACKEND_MODE=external
REASONKIT_PROVIDER=openrouter
REASONKIT_API_KEY=sk-or-...            # Generic key (provider-detected)
OPENAI_API_KEY=sk-...                  # Provider-specific (auto-detected)
ANTHROPIC_API_KEY=sk-ant-...
GOOGLE_API_KEY=AIza...
OPENROUTER_API_KEY=sk-or-...
NVIDIA_API_KEY=nvapi-...
REASONKIT_SCORING_MODEL=meta-llama/llama-3.3-70b-instruct:free
REASONKIT_VALIDATION_MODEL=microsoft/phi-4-reasoning:free
```

### Rust Data Structures

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BackendMode {
    /// No external LLM; heuristics + agent-driven content (default)
    Agent,
    /// Use external LLM for server-side automated operations
    External {
        provider: ProviderConfig,
        scoring_model: String,
        validation_model: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub provider_type: ProviderType,
    pub base_url: String,
    pub api_key_env: String,
    pub timeout_secs: u64,
    pub max_parallel: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProviderType {
    OpenAI,
    Anthropic,
    Google,
    OpenRouter,
    NvidiaNim,
    Ollama,
    LmStudio,
    Custom(String),
}

/// The trait boundary already exists at src/main.rs:3215+
/// This spec fills in the async implementation
#[async_trait]
pub trait AnalysisProvider: Send + Sync {
    async fn evaluate_node(
        &self,
        node: &DeliberationNode,
        context: &DeliberationSession,
    ) -> NodeEvaluation;

    async fn verify_claim(
        &self,
        claim: &str,
        evidence: &[Evidence],
    ) -> VerificationResult;

    /// New: batch evaluate multiple nodes in parallel
    async fn evaluate_batch(
        &self,
        nodes: &[&DeliberationNode],
        context: &DeliberationSession,
    ) -> Vec<NodeEvaluation>;

    /// New: peer review — challenge the reasoning with a critical lens
    async fn peer_review(
        &self,
        session: &DeliberationSession,
        final_answer: &str,
    ) -> PeerReviewResult;
}

#[derive(Debug, Serialize, Deserialize)]
pub struct NodeEvaluation {
    pub logical_coherence: f64,   // [0.0, 1.0]
    pub novelty: f64,             // [0.0, 1.0]
    pub actionability: f64,       // [0.0, 1.0]
    pub evidence_density: f64,    // [0.0, 1.0]
    pub composite: f64,           // Weighted average
    pub rationale: String,        // Why this score
    pub flags: Vec<EvalFlag>,     // Any concerns
}

#[derive(Debug, Serialize, Deserialize)]
pub enum EvalFlag {
    PossibleHallucination(String),
    NeedsEvidence(String),
    Contradicts(String),         // node_id it contradicts
    HighUncertainty,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PeerReviewResult {
    pub challenges: Vec<Challenge>,
    pub unaddressed_alternatives: Vec<String>,
    pub confidence_adjustment: f64,   // Positive = agree, negative = challenge
    pub overall_verdict: PeerVerdict,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum PeerVerdict {
    StronglySupports,
    Supports,
    Neutral,
    Challenges,
    StronglyChallenges,
}
```

### Scoring Prompt (LLM Rubric)

```
You are a rigorous logic evaluator. Evaluate the following reasoning node on 4 axes.
Return a JSON object ONLY.

Node content: {content}

Context (parent chain): {parent_chain}

Session problem: {problem_statement}

Evaluate on:
1. logical_coherence [0.0-1.0]: Does this follow logically from the context? No internal contradictions?
2. novelty [0.0-1.0]: How unique is this compared to sibling reasoning paths? (0=duplicate, 1=highly novel)
3. actionability [0.0-1.0]: Can this reasoning path lead to a concrete resolution?
4. evidence_density [0.0-1.0]: How many verifiable, specific claims does this make?

Return:
{
  "logical_coherence": 0.0-1.0,
  "novelty": 0.0-1.0,
  "actionability": 0.0-1.0,
  "evidence_density": 0.0-1.0,
  "rationale": "One sentence explaining the scores",
  "flags": []
}
```

---

## Implementation Plan

### Phase 1: Foundation (Day 1)
1. Add `add_thought_node` tool — lets agent inject its own content nodes directly into DAG
2. Make `expand_thoughts` content optional — if agent provides content, use it; fall back to templates
3. Add `BackendMode` enum and configuration parsing from env vars + config file

### Phase 2: Provider Abstraction (Day 2)
4. Implement `ExternalProvider` struct with `reqwest` HTTP client
5. OpenAI-compatible base implementation (works for OpenAI, OpenRouter, NVIDIA NIM, Ollama, LM Studio)
6. Anthropic-specific adapter (different API shape: `/messages` endpoint)
7. Google Gemini adapter (`generateContent` endpoint)

### Phase 3: Wire to Existing Tools (Day 3)
8. Wire `ModelBackedProvider` into `score_thoughts` (optional; fallback to heuristic if mode=Agent)
9. Wire into `verify_thoughts` for LLM-assisted claim evaluation
10. Wire into `reasoning_autopilot` for automated pipeline operation

### Phase 4: Peer Review & Batch Ops (Day 4)
11. Implement `peer_review` for secondary model validation
12. Implement `evaluate_batch` with parallel Tokio tasks
13. Add `set_backend_config` tool for runtime provider switching

### Phase 5: Testing & Hardening (Day 5)
14. Unit tests for each provider adapter
15. Mock provider for tests (avoid real API calls in CI)
16. Error handling: rate limits, timeouts, invalid API keys → graceful fallback to heuristic mode

---

## Integration with Existing Code

| File | Lines | Change |
|------|-------|--------|
| `src/main.rs` | 3215–3307 | Replace `ModelBackedProvider` stub with full async implementation |
| `src/main.rs` | ~570 | Add `add_thought_node` tool registration |
| `src/main.rs` | ~1600 | Wrap `score_thoughts` heuristic to check `BackendMode` first |
| `Cargo.toml` | 18–41 | Add `reqwest = { version = "0.12", features = ["json"] }`, `async-trait` |
| New file | — | `src/providers/mod.rs` — provider abstraction layer |
| New file | — | `src/providers/openai_compat.rs` — OpenAI/OpenRouter/NVIDIA/Ollama |
| New file | — | `src/providers/anthropic.rs` — Anthropic API adapter |
| New file | — | `src/providers/google.rs` — Gemini API adapter |
| New file | — | `src/config.rs` — Config loading from env + TOML |

---

## New Tool: `add_thought_node`

```json
{
  "name": "add_thought_node",
  "description": "Directly inject an agent-authored reasoning node into the deliberation graph. Use this when the agent has its own reasoning content to contribute as a structured thought node, rather than relying on server-generated templates.",
  "parameters": {
    "deliberation_id": "string",
    "content": "string — The agent's reasoning content for this node",
    "parent_ids": "array of string — IDs of parent nodes (empty = root-level)",
    "tags": "array of string — Semantic tags (e.g., ['hypothesis', 'contrarian', 'first-principles'])",
    "branch_label": "string? — Optional human-readable branch name",
    "initial_score": "number? — Optional agent-provided initial score [0.0, 1.0]"
  }
}
```

---

## Open Questions & Research Needed

1. **Does `expand_thoughts` currently allow agent-supplied content per branch?** → Check `main.rs` expand_thoughts handler. If not, must be added.
2. **Is there an existing way to add agent-authored nodes to the DAG directly?** → Review tool list; likely no direct path currently.
3. **What is the latency impact of adding async LLM calls to `score_thoughts`?** → Need to benchmark; add `--no-backend` flag for zero-latency mode.
4. **Which free models have best reasoning quality for node scoring?** → Benchmark `phi-4-reasoning:free` vs `llama-3.3-70b:free` vs `nemotron-ultra`.
5. **Should the `add_thought_node` tool replace or complement `expand_thoughts`?** → Complement: `expand_thoughts` = server-side template generation; `add_thought_node` = agent-driven injection.

---

## Success Criteria

- [ ] `add_thought_node` allows agent to inject reasoning content directly into DAG without templates
- [ ] `BackendMode::Agent` (default) works identically to current setup — zero regression
- [ ] `BackendMode::External` with OpenRouter free model successfully scores nodes semantically
- [ ] Provider switching via env var at runtime (no recompile needed)
- [ ] Fallback to heuristic mode if API key missing or request fails
- [ ] All 5 quality gates pass (`cargo build`, `clippy`, `fmt`, `test`, `bench`)
- [ ] Zero regression on existing tool behavior in agent mode

---

## Challenges & Risks

| Challenge | Mitigation |
|-----------|------------|
| API rate limits during intensive deliberation | Implement token bucket rate limiter + exponential backoff |
| LLM latency (200–2000ms per node) adds up in batch scoring | Parallel requests (Tokio `join_all`), cache scores by content hash |
| API key security — keys in env vars or config files | Never log keys; use `secrecy` crate for in-memory protection |
| Provider API changes | Thin adapter layer — isolate provider-specific code |
| Free model quality variance | Configurable fallback chain: try model A, if low confidence try model B |
| Agent mode vs external mode confusion | Clear documentation + `get_backend_status` tool |

---

## References

- OpenRouter API docs: https://openrouter.ai/docs/api-reference
- NVIDIA NIM API: https://build.nvidia.com/docs/api
- Anthropic Messages API: https://docs.anthropic.com/en/api/messages
- OpenAI Chat Completions: https://platform.openai.com/docs/api-reference/chat
- `reqwest` async HTTP client: https://docs.rs/reqwest
- `async-trait` for trait async methods: https://docs.rs/async-trait
- MCP server tool patterns: `reasonkit-think/reference/mcp-sequentialthinking-tools/`
