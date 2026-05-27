# T7-P09: Pipeline Stage — Metacognitive Review

**Tier:** 7 — Real Pipeline Stages  
**Priority:** P2  
**Status:** TODO  
**Effort:** Low (1 day) — integration with T3-3A  
**Stage Position:** 9 of 10 in `run_reasonkit_pipeline`

---

## Problem Statement

Before publishing a final answer, the reasoning system must evaluate its own reasoning process, not just the conclusion. Stage 9 applies the metacognitive review engine (T3-3A) as a mandatory checkpoint: **did the reasoning process itself have systematic flaws?**

This is the "stepping back" step that prevents a technically sound conclusion from being undermined by a broken reasoning process (e.g., excellent logic built on anchoring to the first idea).

---

## Integration with T3-3A

T3-3A defined `evaluate_reasoning_quality` which produces a `ReasoningQualityReport`. Stage 9 calls this and uses the result to:
1. Compute a process quality score (separate from conclusion quality)
2. Flag specific cognitive biases detected in the session
3. Warn before consensus if critical biases are present
4. Generate corrective prompts if process quality is low

---

## Stage Implementation

```rust
PipelineStage::MetacognitiveReview => {
    let report = evaluate_reasoning_quality_internal(&session)?;

    // Create a metacognitive review node
    let review_content = format_metacognitive_report(&report);
    let node_id = session.add_node(DeliberationNode {
        content: review_content,
        tags: vec![
            "stage:metacognitive_review".to_string(),
            "quality_report".to_string(),
            format!("quality_score:{:.2}", report.quality_score),
        ],
        confidence_score: report.quality_score,
        ..Default::default()
    });

    // Update session quality score
    session.quality_score = Some(report.quality_score);

    // Check for critical bias detections
    let critical_biases: Vec<&BiasDetection> = report.detected_biases.iter()
        .filter(|b| b.severity >= 0.75)
        .collect();

    if !critical_biases.is_empty() {
        for bias in &critical_biases {
            // Create a warning node for each critical bias
            let warning_content = format!(
                "[COGNITIVE BIAS WARNING — {}] {}\nRecommended correction: {}",
                format!("{:?}", bias.bias_type).to_uppercase(),
                bias.description,
                bias.suggested_correction,
            );

            let warning_node_id = session.add_node(DeliberationNode {
                content: warning_content,
                tags: vec![
                    "stage:metacognitive_review".to_string(),
                    format!("bias:{}", format!("{:?}", bias.bias_type).to_lowercase()),
                    "critical_warning".to_string(),
                ],
                confidence_score: 0.1,  // Low confidence (it's a warning, not a claim)
                ..Default::default()
            });

            // Bias warning conflicts with synthesis
            if let Some(synthesis_id) = session.get_synthesis_node_id() {
                session.add_edge(ThoughtEdge {
                    from: warning_node_id,
                    to: synthesis_id,
                    edge_type: EdgeType::Conflicts,
                    weight: bias.severity,
                    rationale: Some(bias.description.clone()),
                    ..Default::default()
                });
            }
        }
    }

    PipelineStageOutput {
        stage: PipelineStage::MetacognitiveReview,
        nodes_created: 1 + critical_biases.len(),
        summary: format!(
            "Process quality: {:.2} | {} biases detected ({} critical)",
            report.quality_score,
            report.detected_biases.len(),
            critical_biases.len(),
        ),
        ..Default::default()
    }
}
```

---

## Metacognitive Report Format

The review node content:

```
METACOGNITIVE REVIEW — Session Quality Assessment

Process Quality Score: 0.73 / 1.00

✅ Strengths:
• Multiple hypotheses generated (avoided single-track bias)
• Adversarial challenge completed with 2 responses
• Evidence collected from 3+ distinct sources

⚠ Weaknesses:
• Temporal framing not applied (only 4/6 framings used)
• 2 hypotheses eliminated without formal evidence scoring

🚨 BIAS DETECTIONS:
• [ANCHORING — severity: 0.80] First hypothesis received 68% of total elaboration
  → Correction: Re-examine hypotheses 2-4 with equal attention before finalizing

Quality Breakdown:
  Coverage:     0.65  (not all framings explored)
  Consistency:  0.82  (internal consistency good)
  Rigor:        0.71  (evidence present but could be stronger)
  Balance:      0.58  (disproportionate focus on first hypothesis)
  Process:      0.73  (overall)
```

---

## Stage Gate: Quality Threshold

```rust
fn metacognitive_gate(session: &DeliberationSession) -> GateResult {
    let quality = session.quality_score.unwrap_or(0.0);

    if quality >= 0.70 {
        GateResult::Pass
    } else if quality >= 0.55 {
        GateResult::Warning(
            format!("Process quality {:.2} is below recommended 0.70 — consider addressing detected biases",
                quality)
        )
    } else {
        GateResult::Block(
            format!("Process quality {:.2} is critically low — reasoning process had significant flaws; \
                     address biases before finalizing", quality)
        )
    }
}
```

---

## Process Quality Dimensions

The metacognitive review evaluates 5 dimensions:

| Dimension | What It Measures | Formula |
|-----------|-----------------|---------|
| Coverage | Did we use enough framings and paradigms? | `framings_used / 6 * exploration_depth` |
| Consistency | Are there internal contradictions? | `1 - (contradiction_count / node_count)` |
| Rigor | Was evidence collected and scored? | `evidence_nodes / hypothesis_count * 0.5 + verification_rate * 0.5` |
| Balance | Equal treatment of all hypotheses? | `1 - gini_coefficient(elaboration_counts)` |
| Process | Were all required pipeline stages completed? | `completed_stages / total_stages` |

```rust
fn compute_process_quality(session: &DeliberationSession) -> f64 {
    let coverage = compute_coverage(session);
    let consistency = compute_consistency(session);
    let rigor = compute_rigor(session);
    let balance = compute_balance(session);
    let process = compute_process_completeness(session);

    // Equal weights for now; could be configurable
    (coverage + consistency + rigor + balance + process) / 5.0
}
```

---

## Success Criteria

- [ ] `evaluate_reasoning_quality_internal` called in Stage 9
- [ ] `ReasoningQualityReport` (from T3-3A) computed and stored in session
- [ ] Metacognitive review node created with structured text
- [ ] Critical bias warnings create `Conflicts` edges to synthesis node
- [ ] `session.quality_score` updated from process quality
- [ ] Gate: warns below 0.70, blocks below 0.55
- [ ] Quality score visible in `export_reasoning_audit` header
- [ ] Bias detections and severity listed in audit report

---

## References

- Flavell, 1979 — "Metacognition and Cognitive Monitoring" (American Psychologist, 34(10), 906-911)
- T3-3A-meta-cognition-tool.md — full metacognition engine design
- Stanovich, 1999 — "Who is Rational?" — cognitive bias framework
