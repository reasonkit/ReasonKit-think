# T7-P08: Pipeline Stage — Verification

**Tier:** 7 — Real Pipeline Stages  
**Priority:** P2  
**Status:** TODO  
**Effort:** Low (1 day) — makes existing `verify_thoughts` actually functional  
**Stage Position:** 8 of 10 in `run_reasonkit_pipeline`

---

## Problem Statement

The `verify_thoughts` tool already exists. The `VerificationPolicy` struct already has rich configuration (VerificationStrategy, min_verifications, require_consensus). But the actual verification implementation is a stub — it marks nodes `Verified` after checking content length, not actual verification quality.

Stage 8 makes verification real by:
1. Applying multiple verification strategies in sequence
2. Updating node status based on actual verification criteria
3. Catching nodes that should fail verification before they enter the consensus

---

## Current Verification Policy

```rust
pub struct VerificationPolicy {
    pub strategy: VerificationStrategy,    // already exists
    pub min_verifications: u32,            // already exists (default: 2)
    pub require_consensus: bool,           // already exists
    pub confidence_threshold: f64,         // already exists
    pub prune_threshold: f64,              // already exists
}

pub enum VerificationStrategy {
    SelfConsistency,         // Verify node is internally consistent
    ChainOfVerification,     // Verify each claim in the chain
    MultiSourceCrossCheck,   // Verify against multiple source nodes
    Constitution,            // Verify against explicit principles
}
```

The data structures are right. The implementation needs to be real.

---

## Verification Checklist per Strategy

### `SelfConsistency` — Internal Consistency Check

```rust
fn verify_self_consistency(node: &DeliberationNode) -> VerificationResult {
    // Check 1: Does this node contradict a `depends_on` parent?
    // Check 2: Are all claims in this node internally non-contradictory?
    // Check 3: Is the confidence score consistent with the node's hedging language?
    //          (if node contains "possibly" or "might", confidence should be < 0.7)

    let hedging_words = ["might", "possibly", "perhaps", "unclear", "unknown", "maybe"];
    let has_hedging = hedging_words.iter().any(|w| node.content.to_lowercase().contains(w));
    let overclaims = has_hedging && node.confidence_score > 0.80;

    let contradiction = check_internal_contradiction(&node.content);

    let issues = build_issue_list(overclaims, contradiction);

    VerificationResult {
        strategy: VerificationStrategy::SelfConsistency,
        passed: issues.is_empty(),
        score: if issues.is_empty() { 1.0 } else { 0.4 },
        issues,
        verified_at: now_iso8601(),
    }
}
```

### `ChainOfVerification` — Chain of Claims

```rust
fn verify_chain(
    node: &DeliberationNode,
    session: &DeliberationSession,
) -> VerificationResult {
    // Get all DependsOn parents
    let parents: Vec<&DeliberationNode> = session.get_parents(node, EdgeType::DependsOn);

    // Check: does this node's confidence exceed the minimum parent confidence?
    let min_parent_confidence = parents.iter()
        .map(|p| p.confidence_score)
        .fold(1.0_f64, f64::min);

    let chain_violation = node.confidence_score > min_parent_confidence + 0.05;

    let issues = if chain_violation {
        vec![format!(
            "Confidence {:.2} exceeds minimum parent confidence {:.2} — \
             downstream cannot be more certain than upstream premises",
            node.confidence_score, min_parent_confidence
        )]
    } else {
        vec![]
    };

    VerificationResult {
        strategy: VerificationStrategy::ChainOfVerification,
        passed: issues.is_empty(),
        score: if chain_violation { 0.3 } else { 1.0 },
        issues,
        verified_at: now_iso8601(),
    }
}
```

### `MultiSourceCrossCheck` — Cross-Source Consistency

```rust
fn verify_multi_source(
    node: &DeliberationNode,
    evidence_items: &[EvidenceItem],
    policy: &VerificationPolicy,
) -> VerificationResult {
    let supporting = evidence_items.iter()
        .filter(|e| e.direction == EvidenceDirection::Supports)
        .count();

    let sources: HashSet<String> = evidence_items.iter()
        .filter(|e| e.direction == EvidenceDirection::Supports)
        .map(|e| format!("{:?}", e.source))
        .collect();

    let distinct_source_count = sources.len();
    let passes = (supporting as u32 >= policy.min_verifications) && 
                 distinct_source_count >= 2;  // At least 2 different source types

    VerificationResult {
        strategy: VerificationStrategy::MultiSourceCrossCheck,
        passed: passes,
        score: if passes { 0.9 } else { supporting as f64 / policy.min_verifications as f64 },
        issues: if passes { vec![] } else {
            vec![format!("Need {} supporting evidence items from 2+ source types; have {} from {} types",
                policy.min_verifications, supporting, distinct_source_count)]
        },
        verified_at: now_iso8601(),
    }
}
```

---

## `VerificationResult` Struct

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationResult {
    pub strategy: VerificationStrategy,
    pub passed: bool,
    pub score: f64,             // Quality of verification [0, 1]
    pub issues: Vec<String>,    // Specific issues found
    pub verified_at: String,
}
```

Add `verification_results: Vec<VerificationResult>` to `DeliberationNode`.

---

## Stage 8 Pipeline Logic

```rust
PipelineStage::Verification => {
    let policy = &session.verification_policy.clone();
    let synthesis = session.synthesis_output.as_ref()
        .ok_or(ThinkError::PipelineError("No synthesis — run Stage 7 first"))?;

    // Verify the synthesis node + its top supporting nodes
    let nodes_to_verify: Vec<String> = session.get_synthesis_support_chain();

    let mut failed_count = 0;
    let mut verified_count = 0;

    for node_id in &nodes_to_verify {
        let node = session.get_node_mut(node_id)?;
        let evidence = session.get_evidence_for_node(node_id);

        let results: Vec<VerificationResult> = vec![
            verify_self_consistency(node),
            verify_chain(node, session),
            verify_multi_source(node, &evidence, policy),
        ];

        let all_passed = results.iter().all(|r| r.passed);
        let composite_score: f64 = results.iter().map(|r| r.score).sum::<f64>() / results.len() as f64;

        node.verification_status = if all_passed {
            VerificationStatus::Verified
        } else if composite_score >= 0.5 {
            VerificationStatus::PartiallyVerified
        } else {
            VerificationStatus::Failed(results.iter().flat_map(|r| r.issues.clone()).collect())
        };

        node.confidence_score = node.confidence_score * composite_score;
        node.verification_results = results;

        if all_passed { verified_count += 1; } else { failed_count += 1; }
    }

    // Re-run confidence propagation after verification scores
    propagate_confidence(store, &session.session_id)?;

    PipelineStageOutput {
        stage: PipelineStage::Verification,
        nodes_created: 0,
        summary: format!("{} nodes verified, {} failed verification", verified_count, failed_count),
        ..Default::default()
    }
}
```

---

## Gate: Verification Readiness for Consensus

```rust
fn verification_gate(session: &DeliberationSession) -> GateResult {
    let synthesis_node = session.get_synthesis_node();
    match &synthesis_node.verification_status {
        VerificationStatus::Verified => GateResult::Pass,
        VerificationStatus::PartiallyVerified => 
            GateResult::Warning("Synthesis node only partially verified — consider adding more evidence"),
        VerificationStatus::Failed(issues) =>
            GateResult::Block(format!("Verification failed: {}", issues.join("; "))),
        VerificationStatus::NotStarted => 
            GateResult::Warning("Verification not started"),
    }
}
```

---

## Success Criteria

- [ ] `SelfConsistency` check: hedging words vs. high confidence score
- [ ] `ChainOfVerification` check: confidence ceiling from parent nodes
- [ ] `MultiSourceCrossCheck` check: min supporting evidence count + source diversity
- [ ] `VerificationResult` stored on nodes
- [ ] Node `verification_status` updated to Verified/PartiallyVerified/Failed
- [ ] Node confidence adjusted by composite verification score
- [ ] Confidence re-propagation triggered after verification
- [ ] Synthesis node gate: blocks consensus if synthesis fails verification

---

## References

- Weng et al., 2023 — "Large Language Models are Better Reasoners with Self-Verification" (arXiv:2212.09561)
- Zhao et al., 2023 — "Verify-and-Edit: A Knowledge-Enhanced Chain-of-Thought Framework" (arXiv:2305.03268)
- Original SOURCES.md — Chain-of-Verification reference (CoVe paper)
