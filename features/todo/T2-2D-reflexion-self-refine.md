# T2-2D: Reflexion / Self-Refine Loop

**Tier:** 2 — New Reasoning Paradigms  
**Priority:** P1 (Highest quality boost per implementation cost)  
**Status:** TODO  
**Effort:** Low–Medium (1–2 days)  
**Depends on:** T1-1A (add_thought_node for critique nodes), T1-1B (ScoringRubric)

---

## Problem Statement

ReasonKit's current `refine_thoughts` tool applies a user-specified feedback note to existing nodes, creating `refines` edges. This is a manual, one-shot refinement. There is no automated closed-loop where the system:
1. Generates an answer
2. Critically evaluates its own answer
3. Uses that critique to improve
4. Repeats until quality plateaus

Without this loop, the first answer produced by `consensus_answer` is the final answer — even if a single round of self-critique would dramatically improve it.

---

## Academic Research

### Reflexion (Shinn et al., 2023)
- **Paper:** "Reflexion: Language Agents with Verbal Reinforcement Learning" (arXiv:2303.11366)
- **Key insight:** Instead of updating weights (traditional RL), use verbal feedback (a critique stored in memory) to update agent behavior. Outperforms CoT/ReAct on HotpotQA, AlfWorld, HumanEval by 10–25%.
- **Core mechanism:** After each attempt: (1) generate verbal reflection on what went wrong, (2) store reflection in "episodic memory", (3) use memory in next attempt.

### Self-Refine (Madaan et al., 2023)
- **Paper:** "Self-Refine: Iterative Refinement with Self-Feedback" (arXiv:2303.17651)
- **Key insight:** LLMs can generate feedback on their own outputs and use that feedback to iteratively refine them. No additional training required.
- **Results:** Consistent improvements across 7 tasks (code, essays, math, logic) with 2–4 refinement rounds.
- **Stopping criterion:** Stop when delta_score < threshold or max rounds reached.

### Constitutional AI (Anthropic, 2022)
- **Paper:** arXiv:2212.08073 (in SOURCES.md)
- **Critique-and-revision** is the core mechanism: critique by principles, then revise.
- The ReasonKit governance layer is inspired by CAI — extend it with iterative self-critique.

---

## Core Mechanism: Verbal Reflexion Loop

```
Initial Answer (consensus_answer output)
        ↓
[Generate Critique]
"This answer lacks specificity in step 3. It assumes X without evidence.
 Alternative Y was not considered. The proposed solution doesn't address
 constraint Z mentioned in the problem."
        ↓
[Store Critique as ReflexionRound]
        ↓
[Generate Revised Answer incorporating critique]
        ↓
[Compute delta_score = new_score - old_score]
        ↓
[If delta_score > threshold AND rounds < max_rounds: loop]
[Else: finalize answer]
```

---

## Technical Specification

### New Data Structures

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReflexionRound {
    pub round_number: u32,
    pub critique_node_id: String,    // DAG node containing the critique
    pub revised_answer_node_id: String,
    pub pre_refinement_score: f64,
    pub post_refinement_score: f64,
    pub delta_score: f64,
    pub critique_content: String,    // The actual critique text
    pub improvement_summary: String, // What changed and why
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReflexionConfig {
    /// Maximum number of refinement rounds
    pub max_rounds: u32,             // default: 3

    /// Stop if score improvement below this threshold
    pub convergence_threshold: f64, // default: 0.05 (5% improvement)

    /// Which critique lens to apply
    pub critique_mode: CritiqueMode,

    /// Whether to store all rounds in DAG (vs only final)
    pub persist_all_rounds: bool,   // default: true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CritiqueMode {
    /// Apply all diverse-lens perspectives as critique
    DiverseLens,
    /// Apply verification-focused critique (evidence, claims, citations)
    Verification,
    /// Apply adversarial/red-team critique (find flaws, counterarguments)
    Adversarial,
    /// Apply custom critique prompt
    Custom { prompt: String },
}
```

Add to `DeliberationSession`:
```rust
pub reflexion_rounds: Vec<ReflexionRound>,
pub reflexion_config: Option<ReflexionConfig>,
```

### Extended `RefineMode` Enum

```rust
// Extend existing refine_thoughts handler
pub enum RefineMode {
    Manual { feedback: String },          // Existing
    SelfReflexion,                        // NEW: Auto-generate critique, then refine
    SelfReflexionLoop { max_rounds: u32 }, // NEW: Full automated loop
}
```

---

## New Tool: `run_reflexion_loop`

```json
{
  "name": "run_reflexion_loop",
  "description": "Run an automated self-critique and refinement loop on the current reasoning session. Starting from the current consensus answer (or latest thought), the system generates a critique, then a revised answer, repeating until quality converges or max rounds reached. Each round is stored as a ReflexionRound in the session.",
  "parameters": {
    "deliberation_id": "string",
    "starting_node_id": "string — Node to start reflexion from (typically consensus answer node)",
    "max_rounds": "integer? — Maximum refinement iterations (default: 3)",
    "convergence_threshold": "number? — Stop if delta_score < this (default: 0.05)",
    "critique_mode": "string? — 'diverse_lens' | 'verification' | 'adversarial' | 'custom'",
    "custom_critique_prompt": "string? — Required when critique_mode = 'custom'"
  }
}
```

### Tool: `generate_critique`

A lower-level tool for agent-driven critique (without full loop automation):

```json
{
  "name": "generate_critique",
  "description": "Generate a structured critique of a specific reasoning node or the current consensus answer. The critique is added as a new DAG node with a 'refines' edge to the target. Use this for manual reflexion where you want to control each round.",
  "parameters": {
    "deliberation_id": "string",
    "target_node_id": "string",
    "critique_mode": "string? — 'diverse_lens' | 'verification' | 'adversarial' | 'custom'",
    "critique_content": "string? — If provided, uses this as the critique (agent-supplied). If omitted, server generates a structured critique template."
  }
}
```

---

## Critique Prompt Templates

When the agent uses the server-generated critique template (not LLM-backed), use these structured templates:

### Diverse Lens Critique Template

```
STRUCTURED SELF-CRITIQUE — DIVERSE LENS

Reviewing: {node_content}

Answer the following:
1. LOGICAL GAPS: What assumptions are made without justification?
2. MISSING ALTERNATIVES: What other approaches were not considered?
3. EVIDENCE WEAKNESSES: What claims lack supporting evidence?
4. SCOPE ISSUES: What aspects of the problem remain unaddressed?
5. IMPLEMENTATION RISKS: What practical obstacles are not acknowledged?
6. STAKEHOLDER GAPS: Whose perspective is missing?

For each identified weakness, suggest a specific improvement.
```

### Verification Critique Template

```
STRUCTURED SELF-CRITIQUE — VERIFICATION

Review claims in: {node_content}

For each claim:
- Is it verifiable? (Can evidence be found to confirm/deny it?)
- Is it specific? (Vague claims = low evidence density)
- Is it falsifiable? (Can it be proven wrong?)
- Sources needed: (List what evidence would strengthen this claim)

Flag any claims as UNVERIFIED, WEAK, or STRONG.
```

---

## Critique Node in DAG

Critique nodes get special tagging:
- `tags: ["critique", "reflexion_round_{n}", "critique_mode:{mode}"]`
- Edge from critique_node → target_node: `EdgeType::Refines`
- Revised answer node gets edge from original: `EdgeType::Refines`

This creates a visible "improvement chain" in the DAG:
```
original_answer → [reflexion_round_1_critique] → revised_answer_1
                                               ↘
                → [reflexion_round_2_critique] → revised_answer_2 (final)
```

---

## Example Flow (Agent-Driven)

```
1. consensus_answer → "We should use microservices for this system"

2. generate_critique({
     target_node_id: "consensus_1",
     critique_mode: "diverse_lens"
   })
   → Creates critique_1 node: "Missing: complexity trade-off analysis.
     No consideration of team size. Assumes network reliability.
     Alternative: modular monolith not considered."

3. Agent reads critique, adds revised answer:
   add_thought_node({
     content: "Microservices if team > 10 engineers and clear domain boundaries exist;
               else modular monolith. Key decision factors: team size, deploy frequency,
               network reliability requirements.",
     parent_ids: ["consensus_1", "critique_1"]
   })

4. Score improved: 0.62 → 0.84
5. Round 2 critique: score delta = 0.03 < threshold → stop
```

---

## Integration

| Location | Change |
|----------|--------|
| `DeliberationSession` | Add `reflexion_rounds: Vec<ReflexionRound>`, `reflexion_config: Option<ReflexionConfig>` |
| `refine_thoughts` | Add `RefineMode::SelfReflexion` and `SelfReflexionLoop` variants |
| New tools | Register `run_reflexion_loop`, `generate_critique` |
| `export_reasoning_audit` | Include reflexion rounds in audit output |
| Prompts | Extend `diverse-lens-pack` with critique sub-prompt |

---

## Success Criteria

- [ ] `run_reflexion_loop` runs up to `max_rounds` and terminates at convergence
- [ ] Each round creates proper DAG nodes with `refines` edges
- [ ] `delta_score` correctly computed and stored per round
- [ ] `generate_critique` creates critique node with structured template
- [ ] Reflexion rounds visible in `export_reasoning_audit`
- [ ] Agent-driven reflexion works without ModelBackedProvider (uses templates)
- [ ] LLM-backed critique available when ModelBackedProvider active

---

## References

- Reflexion: arXiv:2303.11366 — "Reflexion: Language Agents with Verbal Reinforcement Learning"
- Self-Refine: arXiv:2303.17651 — "Self-Refine: Iterative Refinement with Self-Feedback"
- Constitutional AI: arXiv:2212.08073
- Iterative prompting literature: various, including chain-of-thought extensions
