# T6-6B: Failure Mode Memory

**Tier:** 6 — Learning and Memory Layer  
**Priority:** P5  
**Status:** TODO  
**Effort:** Low–Medium (1–2 days)  
**Depends on:** T6-6A (same persistence layer infrastructure)

---

## Problem Statement

When reasoning sessions fail — producing low-quality conclusions, getting stuck in loops, or reaching contradictory results — the current system simply discards the session. The failure patterns are lost.

This is a missed learning opportunity. Failure modes are often more instructive than successes because they reveal:
- What argument structures collapse under adversarial review
- Which reasoning paradigms are ineffective for certain problem types
- What cognitive biases caused the session to go off track
- Which expansion strategies produce noise instead of insight

A failure mode memory lets ReasonKit-think *avoid the same mistakes twice*.

---

## Academic Research

### Error-Driven Learning (Schank, 1982)
- "Dynamic Memory: A Theory of Reminding and Learning in Computers and People"
- Learning happens primarily from failures and surprises, not from smooth successes
- **Application:** Low-quality sessions are the primary learning signal for the failure library

### Double-Loop Learning (Argyris & Schön, 1978)
- "Organizational Learning: A Theory of Action Perspective"
- Single-loop: fix the error (adjust behavior)
- Double-loop: question the assumptions that led to the error
- **Application:** `FailureRecord.root_cause_analysis` captures double-loop learning

### Negative Knowledge (Gartmeier et al., 2008)
- "Negative Knowledge: Understanding Professional Learning and Expertise" (Vocations and Learning, 1(2), 87-103)
- Negative knowledge = knowing what NOT to do, what doesn't work
- "Don't do X because it leads to Y" is as valuable as "do A because it leads to B"
- **Application:** The failure library is a database of negative knowledge

### Pre-Mortem Analysis (Klein, 2007)
- "Performing a Project Premortem" (Harvard Business Review)
- Before a project starts, imagine it has failed and ask: "Why did it fail?"
- **Application:** `recall_failure_warnings` is a premortem tool for reasoning sessions

---

## Core Architecture

### `FailureRecord` Struct

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailureRecord {
    pub failure_id: String,

    /// Source session metadata
    pub session_id: String,
    pub session_intent: String,

    /// Classification of how the session failed
    pub failure_mode: FailureMode,

    /// Final quality score (must be below failure threshold to be recorded)
    pub final_quality_score: f64,

    /// What was the session trying to solve?
    pub problem_category: ProblemCategory,  // Reuse from T6-6A

    /// What specifically went wrong (agent or system self-annotation)
    pub failure_description: String,

    /// Root cause analysis (optional — added if agent performs post-mortem)
    pub root_cause_analysis: Option<RootCauseAnalysis>,

    /// Warning signals that appeared early and should have triggered a strategy change
    pub early_warning_signals: Vec<WarningSignal>,

    /// What should have been done differently
    pub corrective_actions: Vec<String>,

    /// Timestamp
    pub recorded_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum FailureMode {
    /// Session ran out of high-quality nodes to expand — dead end
    SearchSpaceExhausted,

    /// Final conclusion contradicted itself internally
    LogicalContradiction,

    /// All branches converged to the same shallow answer (no real exploration)
    PrematureConvergence,

    /// Session generated many nodes but none with high confidence
    LowConfidenceAcrossAll,

    /// Too many branches; no clear winner; consensus was meaningless
    BranchProliferation,

    /// Session was abandoned without reaching consensus
    Abandoned,

    /// Adversarial review identified fatal flaws in the main argument
    AdversariallyDefeated { surviving_challenges: u32 },

    /// Reasoning was circular (A depends on B, B depends on A)
    CircularReasoning,

    /// Problem was too underspecified to reason about productively
    UnderspecifiedProblem,

    /// The chosen reasoning paradigm was wrong for this problem type
    WrongParadigm { used: String, recommended: String },

    /// External tool calls (T2-2E ReAct) failed repeatedly
    ToolCallFailureLoop,

    /// Other / unknown
    Other { description: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootCauseAnalysis {
    /// The "5 Whys" chain
    pub why_chain: Vec<String>,  // Why did X happen? Because Y. Why Y? Because Z...

    /// Identified cognitive bias (from T3-3A meta-cognition)
    pub cognitive_bias: Option<String>,

    /// Contributing factors
    pub contributing_factors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WarningSignal {
    /// When (which reasoning phase) the signal appeared
    pub phase: String,
    /// What the signal was
    pub signal: String,
    /// Should this signal have triggered action? What action?
    pub recommended_intervention: String,
}
```

---

## Failure Detection: Auto-Classification

When `export_reasoning_audit` is called or a session ends with low quality, auto-classify:

```rust
pub fn classify_failure_mode(session: &DeliberationSession) -> Option<FailureMode> {
    let quality = session.quality_score.unwrap_or(0.0);

    // Only classify as failure if below threshold
    if quality >= 0.65 { return None; }

    let node_count = session.nodes.len();
    let high_conf_nodes = session.nodes.iter()
        .filter(|n| n.confidence_score >= 0.7)
        .count();

    // All branches low confidence
    if node_count > 5 && high_conf_nodes == 0 {
        return Some(FailureMode::LowConfidenceAcrossAll);
    }

    // Too many nodes without consensus
    if node_count > 30 && session.consensus_answer.is_none() {
        return Some(FailureMode::BranchProliferation);
    }

    // Session abandoned
    if session.status == SessionStatus::Abandoned {
        return Some(FailureMode::Abandoned);
    }

    // Circular reasoning detection (cycle in DAG)
    if has_cycle(&session.nodes, &session.edges) {
        return Some(FailureMode::CircularReasoning);
    }

    // Adversarially defeated
    if let Some(adv) = &session.adversarial_session {
        if let AdversarialStatus::Complete { final_verdict } = &adv.status {
            if let AdversarialVerdict::MainSessionFailed { .. } = final_verdict {
                let open = adv.unresolved_challenges.len() as u32;
                return Some(FailureMode::AdversariallyDefeated {
                    surviving_challenges: open
                });
            }
        }
    }

    Some(FailureMode::Other {
        description: format!("Quality: {:.2}, {} nodes", quality, node_count)
    })
}
```

---

## New Tools

### `record_failure`

```json
{
  "name": "record_failure",
  "description": "Record a reasoning session failure to the failure mode memory. Call at the end of any session that failed to reach a satisfactory conclusion. The failure record helps future sessions avoid the same mistakes.",
  "parameters": {
    "deliberation_id": "string",
    "failure_description": "string — What went wrong in plain language",
    "failure_mode": "string? — Explicit failure mode classification (auto-detected if omitted)",
    "corrective_actions": "string[]? — What should have been done differently",
    "root_cause": "string[]? — The why-chain (5 Whys analysis)"
  }
}
```

### `recall_failure_warnings`

```json
{
  "name": "recall_failure_warnings",
  "description": "Before or during a reasoning session, check the failure library for similar past failures. Returns warnings and corrective actions to help avoid repeating known mistakes. Use as a pre-mortem: 'How have similar sessions failed before?'",
  "parameters": {
    "problem_description": "string",
    "top_k": "number? — Return top K matching failure records (default: 3)"
  }
}
```

### `get_failure_statistics`

```json
{
  "name": "get_failure_statistics",
  "description": "Summary statistics from the failure mode library: most common failure modes, which problem categories fail most often, average quality at failure, most effective corrective actions.",
  "parameters": {}
}
```

---

## Failure Library File Format

`~/.local/share/reasonkit/think/failures.json`:

```json
{
  "version": "1.0",
  "failure_count": 7,
  "failures": [
    {
      "failure_id": "fail-001",
      "session_id": "session-abc",
      "failure_mode": { "type": "BranchProliferation" },
      "final_quality_score": 0.42,
      "problem_category": "TechnicalArchitecture",
      "failure_description": "Generated 45 nodes comparing database options but no clear evaluation criteria were set first. All branches had similar, low-differentiation quality scores.",
      "early_warning_signals": [
        {
          "phase": "expansion",
          "signal": "After 15 nodes, all quality scores were in 0.55-0.65 range — no standout options",
          "recommended_intervention": "Stop expansion, apply MoSCoW or scoring rubric to differentiate options"
        }
      ],
      "corrective_actions": [
        "Set explicit evaluation criteria before expanding options",
        "Use adversarial mode to force differentiation between similar branches",
        "Apply prune_thoughts with a higher threshold (0.7) to cut undifferentiated branches early"
      ],
      "recorded_at": "2025-01-15T14:22:00Z"
    }
  ]
}
```

---

## Integration with `reasoning_autopilot`

The autopilot tool should consult the failure library before choosing strategies:

```rust
async fn autopilot_strategy_selection(
    intent: &str,
    failure_library: &[FailureRecord],
) -> Vec<AutopilotStep> {
    // Check for warnings from similar past failures
    let warnings = find_similar_failures(intent, failure_library);

    // Avoid strategies associated with failures
    let avoid_strategies: HashSet<String> = warnings.iter()
        .flat_map(|f| f.corrective_actions.iter().cloned())
        .collect();

    // Build strategy avoiding known failure modes...
}
```

---

## Prompt: `failure-premortem-pack`

```
FAILURE PRE-MORTEM GUIDE

Before starting a complex reasoning session:
1. Call: recall_failure_warnings(problem_description="<your problem>")
2. Read the returned failure patterns — what traps have similar sessions fallen into?
3. Take the corrective actions proactively (e.g., "set evaluation criteria first")

After a failed session:
1. Call: record_failure(deliberation_id="...", failure_description="<what went wrong>")
2. Analyze the why-chain: Why did it fail? Why that? Why that? (5 Whys)
3. This helps future sessions avoid the same mistake.

The failure library grows smarter with each session.
```

---

## Success Criteria

- [ ] `FailureRecord` struct with all failure mode variants implemented
- [ ] `classify_failure_mode` auto-detects BranchProliferation, CircularReasoning, AdversariallyDefeated, Abandoned, LowConfidenceAcrossAll
- [ ] `failures.json` persisted at `~/.local/share/reasonkit/think/failures.json`
- [ ] `record_failure` tool creates and persists failure records
- [ ] `recall_failure_warnings` returns similar failures with corrective actions
- [ ] `get_failure_statistics` returns failure mode frequency and common corrective actions
- [ ] `reasoning_autopilot` consults failure library before strategy selection
- [ ] `failure-premortem-pack` prompt accessible

---

## References

- Schank, 1982 — "Dynamic Memory: A Theory of Reminding and Learning in Computers and People" (Cambridge University Press)
- Argyris & Schön, 1978 — "Organizational Learning: A Theory of Action Perspective" (Addison-Wesley)
- Gartmeier et al., 2008 — "Negative Knowledge: Understanding Professional Learning and Expertise" (Vocations and Learning 1(2), 87-103)
- Klein, 2007 — "Performing a Project Premortem" (Harvard Business Review, 85(9), 18-19)
- Reason, 1990 — "Human Error" (Cambridge University Press) — Swiss Cheese model of failure
