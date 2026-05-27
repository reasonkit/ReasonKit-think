# T3-3A: Meta-Cognition Tool — Reasoning About the Reasoning Process

**Tier:** 3 — Meta-Intelligence Layer  
**Priority:** P2  
**Status:** TODO  
**Effort:** Medium (2 days)  
**Depends on:** T1-1B (ScoringRubric for diversity/coverage metrics), T1-1C (cluster analysis)

---

## Problem Statement

ReasonKit has no ability to examine its own reasoning process. An AI using the server can generate hundreds of thought nodes, run beam search, verify claims — but no tool asks: *"Is this reasoning any good? Are there obvious blind spots? Is the exploration actually diverse? Are we anchoring on a specific hypothesis without realizing it?"*

Meta-cognition — the ability to reason about one's own reasoning — is a critical component of expert human thinking. Metacognitive awareness allows problem-solvers to notice when they've gone down a dead end, when they've been prematurely narrowing their focus, or when their confidence is out of sync with their evidence.

---

## Academic Research

### Metacognitive Learning Theory (Flavell, 1979)
- Metacognition = knowledge and regulation of one's own cognitive processes
- Three types: metacognitive knowledge (what you know about cognition), monitoring (tracking your own process), and control (adjusting strategy based on monitoring)
- **Application:** The `evaluate_reasoning_quality` tool IS metacognitive monitoring

### Think-Aloud Protocols (Ericsson & Simon, 1993)
- Expert problem-solvers verbalize their reasoning process and self-monitor
- When they notice inconsistencies or gaps, they explicitly note them
- **Application:** Making reasoning quality explicit (our tool does this)

### Cognitive Bias Research (Kahneman, 2011 — Thinking Fast and Slow)
- Anchoring bias, confirmation bias, availability heuristic — all detectable from reasoning graph structure
- **Application:** Rule-based bias detection from DAG topology without requiring LLM

### Active Open-Minded Thinking (AOT) — Stanovich, 1999
- Systematically considering alternatives and alternative perspectives
- Measurable: % of frontier nodes tagged with opposing viewpoints
- **Application:** Our diversity score and blind spot detection

---

## Core Concept: Structural Bias Detection

Cognitive biases have detectable *structural signatures* in the reasoning DAG:

| Bias | DAG Signature | Detection Rule |
|------|--------------|----------------|
| **Anchoring** | >60% of all nodes descend from a single root-level branch | `max_branch_fraction > 0.6` |
| **Confirmation** | All top-5 scored nodes share the same dominant tag | Tag uniformity in top-K |
| **Availability** | One branch has 4× more nodes than the median branch | Outlier branch size |
| **Bandwagon** | One cluster has >50% of all frontier nodes | Cluster size imbalance |
| **Premature Closure** | Tree has <2 levels of depth despite multiple expansions | Low depth/expansion ratio |
| **Scope Creep** | Tags from >5 distinct problem domains in one session | Tag domain scatter |
| **False Dichotomy** | Only 2 branches exist at root level with no alternatives explored | Binary root split |

---

## Technical Specification

### `ReasoningQualityReport` Structure

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReasoningQualityReport {
    pub session_id: String,
    pub generated_at: String,

    // Coverage metrics
    pub total_nodes: usize,
    pub frontier_nodes: usize,
    pub max_depth: usize,
    pub avg_branching_factor: f64,
    pub coverage_score: f64,       // [0,1] — How thoroughly is the problem decomposed?

    // Diversity metrics
    pub semantic_diversity_score: f64,  // [0,1] — How varied are the active branches?
    pub unique_branch_count: usize,
    pub branch_size_distribution: Vec<(String, usize)>,  // (branch_label, node_count)
    pub tag_diversity_score: f64,       // [0,1]

    // Verification metrics
    pub total_claims: usize,
    pub verified_claims: usize,
    pub verification_ratio: f64,
    pub unverified_high_score_nodes: Vec<String>,  // Node IDs needing verification

    // Quality metrics
    pub avg_node_composite_score: f64,
    pub score_variance: f64,
    pub low_quality_fraction: f64,  // % of nodes below prune_threshold

    // Identified issues
    pub cognitive_bias_flags: Vec<CognitiveBiasFlag>,
    pub blind_spots: Vec<BlindSpot>,
    pub recommended_actions: Vec<RecommendedAction>,

    // Overall quality
    pub overall_quality_score: f64,   // [0,1] weighted composite
    pub quality_tier: QualityTier,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CognitiveBiasFlag {
    pub bias_type: BiasType,
    pub severity: BiasSeverity,
    pub evidence: String,           // Why this bias was flagged
    pub affected_nodes: Vec<String>,
    pub suggested_remedy: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BiasType {
    AnchoringBias,
    ConfirmationBias,
    AvailabilityHeuristic,
    BandwagonEffect,
    PrematureClosure,
    ScopeCreep,
    FalseDichotomy,
    OverconfidenceBias,      // High scores with low verification
    RecencyBias,             // Recent nodes dominate; early insights forgotten
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BiasSeverity {
    Low,     // Minor flag — worth noting
    Medium,  // Likely affecting quality
    High,    // Significantly distorting reasoning
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlindSpot {
    pub description: String,
    pub suggested_exploration: String,
    pub recommended_strategy: Option<String>,  // e.g., "use Contrarian expand strategy"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecommendedAction {
    pub action: String,              // What to do
    pub tool_suggestion: String,     // Which tool to call
    pub priority: ActionPriority,
    pub reasoning: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum QualityTier {
    Excellent,    // > 0.85: ready for consensus
    Good,         // 0.70–0.85: one more expansion recommended
    Adequate,     // 0.55–0.70: several issues to address
    Poor,         // 0.40–0.55: significant gaps
    Inadequate,   // < 0.40: restart recommended
}
```

---

## Detection Algorithms

### Anchoring Bias Detection

```rust
fn detect_anchoring_bias(session: &DeliberationSession) -> Option<CognitiveBiasFlag> {
    let total_nodes = session.nodes.len();
    if total_nodes < 5 { return None; }

    // Find root-level branches (children of root node)
    let root_children: Vec<&DeliberationNode> = session.nodes.values()
        .filter(|n| n.parent_ids.is_empty() || n.parent_ids.iter().all(|p| p == &session.root_node_id))
        .collect();

    if root_children.is_empty() { return None; }

    // Count all descendants per root branch
    let branch_sizes: Vec<(String, usize)> = root_children.iter()
        .map(|n| (n.node_id.clone(), count_descendants(session, &n.node_id)))
        .collect();

    let total: usize = branch_sizes.iter().map(|(_, s)| s).sum();
    let max_branch = branch_sizes.iter().max_by_key(|(_, s)| s).unwrap();
    let max_fraction = max_branch.1 as f64 / total.max(1) as f64;

    if max_fraction > 0.6 {
        Some(CognitiveBiasFlag {
            bias_type: BiasType::AnchoringBias,
            severity: if max_fraction > 0.8 { BiasSeverity::High } else { BiasSeverity::Medium },
            evidence: format!("{:.0}% of all reasoning nodes descend from a single branch '{}'",
                             max_fraction * 100.0, max_branch.0),
            affected_nodes: vec![max_branch.0.clone()],
            suggested_remedy: "Use expand_thoughts with Contrarian or Diverse strategy to explore alternative branches".to_string(),
        })
    } else { None }
}
```

### Confirmation Bias Detection

```rust
fn detect_confirmation_bias(session: &DeliberationSession) -> Option<CognitiveBiasFlag> {
    // Check if all high-scoring nodes share the same dominant tag
    let top_nodes: Vec<&DeliberationNode> = {
        let mut sorted: Vec<_> = session.nodes.values().collect();
        sorted.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap());
        sorted.into_iter().take(5).collect()
    };

    if top_nodes.len() < 3 { return None; }

    // Count tag frequency across top nodes
    let mut tag_counts: HashMap<&str, usize> = HashMap::new();
    for node in &top_nodes {
        for tag in &node.tags {
            *tag_counts.entry(tag.as_str()).or_default() += 1;
        }
    }

    let dominant_tag = tag_counts.iter().max_by_key(|(_, c)| *c);
    if let Some((tag, &count)) = dominant_tag {
        let uniformity = count as f64 / top_nodes.len() as f64;
        if uniformity > 0.8 {
            return Some(CognitiveBiasFlag {
                bias_type: BiasType::ConfirmationBias,
                severity: BiasSeverity::Medium,
                evidence: format!("{}% of top-5 scored nodes share tag '{}'",
                                  uniformity * 100.0, tag),
                affected_nodes: top_nodes.iter().map(|n| n.node_id.clone()).collect(),
                suggested_remedy: "Add Contrarian or alternative-perspective nodes. Consider adversarial deliberation mode.".to_string(),
            });
        }
    }
    None
}
```

---

## Tool: `evaluate_reasoning_quality`

```json
{
  "name": "evaluate_reasoning_quality",
  "description": "Generate a comprehensive meta-cognitive quality assessment of the current deliberation session. Analyzes coverage, diversity, verification ratio, and detects structural cognitive bias signatures in the reasoning graph. Use before calling consensus_answer to identify gaps.",
  "parameters": {
    "deliberation_id": "string",
    "include_recommendations": "boolean? — Include recommended next actions (default: true)",
    "bias_detection_level": "string? — 'basic' | 'full' (default: 'full')"
  }
}
```

---

## Quality Score Formula

```
overall_quality = (
    coverage_score        × 0.25 +
    semantic_diversity    × 0.20 +
    verification_ratio    × 0.25 +
    avg_composite_score   × 0.20 +
    bias_penalty          × -0.10  // Deducted per High severity bias found
)
```

Where `bias_penalty = sum(severity_weights_of_high_flags) × 0.10`

---

## Recommended Actions Generator

```rust
fn generate_recommendations(report: &ReasoningQualityReport) -> Vec<RecommendedAction> {
    let mut recs = vec![];

    if report.verification_ratio < 0.3 {
        recs.push(RecommendedAction {
            action: "Run verification on top-scored unverified claims",
            tool_suggestion: "verify_thoughts",
            priority: ActionPriority::High,
            reasoning: format!("Only {:.0}% of claims verified — risk of hallucinated content in consensus",
                              report.verification_ratio * 100.0),
        });
    }

    if report.semantic_diversity_score < 0.5 {
        recs.push(RecommendedAction {
            action: "Expand with Diverse or Contrarian strategy to increase branch variety",
            tool_suggestion: "expand_thoughts with strategy='Contrarian'",
            priority: ActionPriority::High,
            reasoning: "Low semantic diversity may indicate premature convergence on suboptimal path",
        });
    }

    for flag in &report.cognitive_bias_flags {
        if matches!(flag.severity, BiasSeverity::High) {
            recs.push(RecommendedAction {
                action: flag.suggested_remedy.clone(),
                tool_suggestion: "expand_thoughts or start_adversarial_mode",
                priority: ActionPriority::High,
                reasoning: format!("{:?} detected: {}", flag.bias_type, flag.evidence),
            });
        }
    }

    recs
}
```

---

## Integration

| Location | Change |
|----------|--------|
| New tool | Register `evaluate_reasoning_quality` |
| `reasoning_autopilot` | Auto-call `evaluate_reasoning_quality` after each expansion round |
| `run_reasonkit_pipeline` | Call as final stage before `confidence-routing` |
| Prompts | Add metacognition guidance to all existing prompts as a footer note |

---

## Success Criteria

- [ ] `evaluate_reasoning_quality` returns `ReasoningQualityReport`
- [ ] All 7 bias types detectable via rule-based algorithms
- [ ] `QualityTier` correctly maps to quality score ranges
- [ ] Recommendations include specific tool suggestions with rationale
- [ ] Works without any external dependencies (pure graph analysis)
- [ ] Report visible in `export_reasoning_audit`

---

## References

- Flavell, 1979 — "Metacognition and cognitive monitoring" (Psych. Today)
- Kahneman, 2011 — "Thinking Fast and Slow"
- Stanovich, 1999 — "Who is Rational?" (Active Open-Minded Thinking)
- Cognitive bias taxonomy: https://en.wikipedia.org/wiki/List_of_cognitive_biases
