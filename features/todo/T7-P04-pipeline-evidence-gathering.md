# T7-P04: Pipeline Stage — Evidence Gathering

**Tier:** 7 — Real Pipeline Stages  
**Priority:** P2  
**Status:** TODO  
**Effort:** Low–Medium (1–2 days)  
**Stage Position:** 4 of 10 in `run_reasonkit_pipeline`

---

## Problem Statement

After hypotheses are generated, the pipeline currently jumps to evaluation without a dedicated evidence gathering stage. Hypotheses are evaluated against... nothing. The scoring heuristics operate on node content length and marker words, not actual evidence.

Evidence gathering creates a structured process for: identifying what evidence exists, noting what evidence is missing, and classifying evidence quality. Even in agent-driven mode (where the agent provides the intelligence), the MCP server provides the **scaffolding** — a structured place to record evidence and a system that validates evidence before proceeding to evaluation.

---

## Core Architecture

### `EvidenceItem` Struct

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceItem {
    pub evidence_id: String,
    pub content: String,

    /// What hypothesis does this support or contradict?
    pub hypothesis_id: String,
    pub direction: EvidenceDirection,

    /// Source of the evidence
    pub source: EvidenceSource,

    /// Quality tier of this evidence
    pub quality: EvidenceQuality,

    /// Is this evidence direct (shows the hypothesis directly) or indirect (implies it)?
    pub directness: EvidenceDirectness,

    /// Confidence in this piece of evidence itself [0, 1]
    pub evidence_confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EvidenceDirection {
    Supports,
    Contradicts,
    Neutral,  // Relevant context, doesn't confirm or deny
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EvidenceSource {
    Primary,           // Direct measurement, experiment, first-hand
    Secondary,         // Reported measurement, literature, third-party study
    Expert,            // Expert opinion or judgment
    Analogy,           // From analogous domain (weaker)
    Assumption,        // Not actually evidence — marks a gap
    AgentKnowledge,    // Agent's own training knowledge (must be verified)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EvidenceQuality {
    Strong,    // Reproducible, peer-reviewed, directly relevant
    Moderate,  // Good but limited in applicability or scale
    Weak,      // Anecdotal, single data point, not reproducible
    Unknown,   // Quality not assessed
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EvidenceDirectness {
    Direct,    // Shows the claim directly
    Indirect,  // Supports the claim via implication
}
```

---

## Evidence Gathering Protocol

The stage works in two passes:

### Pass 1: Evidence Inventory

Create one evidence request node per hypothesis:

```rust
for hypothesis_node in session.get_hypothesis_nodes() {
    let request_content = format!(
        "[EVIDENCE REQUEST] For hypothesis: '{}'\n\
         Required: What direct evidence exists? What contradicts this?\n\
         Sources: benchmarks, studies, case studies, measurements, expert consensus",
        truncate(&hypothesis_node.content, 150)
    );

    let request_node_id = session.add_node(DeliberationNode {
        content: request_content,
        tags: vec![
            "stage:evidence_gathering".to_string(),
            "evidence_request".to_string(),
            format!("for_hypothesis:{}", extract_hypothesis_id(&hypothesis_node)),
        ],
        confidence_score: 0.1,  // Low until evidence is provided
        ..Default::default()
    });
}
```

### Pass 2: Evidence Scoring

After agent provides evidence (via `add_thought_node` from T1-1A), score it:

```rust
fn score_evidence_item(item: &EvidenceItem) -> f64 {
    let source_multiplier = match item.source {
        EvidenceSource::Primary => 1.0,
        EvidenceSource::Secondary => 0.8,
        EvidenceSource::Expert => 0.75,
        EvidenceSource::Analogy => 0.5,
        EvidenceSource::AgentKnowledge => 0.6,
        EvidenceSource::Assumption => 0.1,  // Not evidence
    };

    let quality_multiplier = match item.quality {
        EvidenceQuality::Strong => 1.0,
        EvidenceQuality::Moderate => 0.7,
        EvidenceQuality::Weak => 0.4,
        EvidenceQuality::Unknown => 0.5,
    };

    let directness_multiplier = match item.directness {
        EvidenceDirectness::Direct => 1.0,
        EvidenceDirectness::Indirect => 0.7,
    };

    item.evidence_confidence * source_multiplier * quality_multiplier * directness_multiplier
}
```

---

## Evidence Aggregation per Hypothesis

After evidence is collected:

```rust
fn aggregate_evidence_for_hypothesis(
    hypothesis_id: &str,
    evidence: &[EvidenceItem],
) -> HypothesisEvidenceScore {
    let supporting: f64 = evidence.iter()
        .filter(|e| e.hypothesis_id == hypothesis_id && matches!(e.direction, EvidenceDirection::Supports))
        .map(score_evidence_item)
        .sum();

    let contradicting: f64 = evidence.iter()
        .filter(|e| e.hypothesis_id == hypothesis_id && matches!(e.direction, EvidenceDirection::Contradicts))
        .map(score_evidence_item)
        .sum();

    let net_score = (supporting - contradicting).clamp(0.0, 1.0);

    HypothesisEvidenceScore {
        hypothesis_id: hypothesis_id.to_string(),
        supporting_weight: supporting,
        contradicting_weight: contradicting,
        net_evidence_score: net_score,
        evidence_count: evidence.iter().filter(|e| e.hypothesis_id == hypothesis_id).count(),
    }
}
```

---

## Stage Gate: Evidence Adequacy

```rust
fn evidence_adequacy_gate(
    hypotheses: &[HypothesisCandidate],
    evidence: &[EvidenceItem],
) -> GateResult {
    let unevidenced = hypotheses.iter()
        .filter(|h| {
            evidence.iter()
                .filter(|e| e.hypothesis_id == h.hypothesis_id)
                .count() == 0
        })
        .count();

    if unevidenced == hypotheses.len() {
        GateResult::Warning("No evidence recorded for any hypothesis — scoring will use heuristics only")
    } else if unevidenced > 0 {
        GateResult::Warning(
            format!("{}/{} hypotheses have no evidence", unevidenced, hypotheses.len())
        )
    } else {
        GateResult::Pass
    }
}
```

---

## Tool: `submit_evidence`

```json
{
  "name": "submit_evidence",
  "description": "Add a piece of evidence to a specific hypothesis in the current reasoning session. Evidence can support or contradict the hypothesis. All evidence is scored by source quality and directness.",
  "parameters": {
    "deliberation_id": "string",
    "hypothesis_id": "string",
    "content": "string — The evidence statement",
    "direction": "string — 'supports' | 'contradicts' | 'neutral'",
    "source": "string — 'primary' | 'secondary' | 'expert' | 'analogy' | 'agent_knowledge' | 'assumption'",
    "quality": "string? — 'strong' | 'moderate' | 'weak' (default: 'unknown')",
    "directness": "string? — 'direct' | 'indirect' (default: 'direct')",
    "evidence_confidence": "number? — Your confidence in this evidence itself [0,1] (default: 0.7)"
  }
}
```

---

## Success Criteria

- [ ] `EvidenceItem` struct with direction, source, quality, directness
- [ ] Evidence request nodes created for each hypothesis
- [ ] `submit_evidence` tool creates evidence items and links to hypothesis nodes
- [ ] Evidence scoring uses source/quality/directness multipliers
- [ ] `aggregate_evidence_for_hypothesis` updates hypothesis plausibility
- [ ] Evidence adequacy gate warns when hypotheses have no evidence
- [ ] `export_reasoning_audit` shows evidence per hypothesis with scores

---

## References

- Heuer, 1999 — "Psychology of Intelligence Analysis" — evidence weighting in ACH
- Popper, 1959 — "The Logic of Scientific Discovery" — falsifiability of hypotheses
- Dunbar, 1995 — "How Scientists Think" (Cognitive Science, 19(1), 1-95) — evidence gathering patterns
