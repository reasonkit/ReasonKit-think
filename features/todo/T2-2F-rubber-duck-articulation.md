# T2-2F: Rubber Duck Articulation Tool

**Tier:** 2 — New Reasoning Paradigms  
**Priority:** P1 (Highest impact on reasoning quality)  
**Status:** TODO  
**Effort:** Medium (2–3 days)  
**Depends on:** T1-1A, T1-1B, T2-2D (Reflexion/Self-Refine)

---

## Problem Statement

Current `refine_thoughts` requires external critique as input — it cannot generate its own. The system lacks a **self-articulation primitive** that prompts a reasoning chain to explain itself step-by-step, where the act of structured explanation itself surfaces gaps, contradictions, and self-identified weaknesses.

This is the **rubber duck effect** — the cognitive phenomenon where explaining a problem aloud (or to a rubber duck) reveals solutions through the articulation process itself, not through external feedback.

---

## Academic Research

### Self-Explanation Effect (Chi et al., 1994)
- **Finding:** Students who self-explain during learning show 2.5× better transfer and comprehension
- **Mechanism:** Articulation forces **knowledge compilation** — implicit understanding becomes explicit
- **Key insight:** The explanation *itself* creates the insight, not the listener

### Rubber Duck Debugging (Pragmatic Programmer, 1999)
- **Method:** Explain code line-by-line to an inanimate object
- **Result:** Incongruity between "what code is supposed to do" vs "what it actually does" becomes apparent
- **Why it works:** Externalization + forced sequencing + commitment to verbal claims

### Existing MCP Implementations

| Implementation | Approach | Limitation |
|----------------|----------|------------|
| `francoisjosephlacroix/rubber-duck-mcp` | Silent listener (classic rubber duck) | Passive, no structured prompts |
| `Omer-Sadeh/RubberDuckMCP` | `explain_to_duck` tool | Single-perspective, no gap detection |
| `nesquikm/mcp-rubber-duck` | Multi-LLM "duck panel" — queries multiple models | External validation, not self-articulation |

**Gap:** No existing rubber-duck tool generates **structured articulation prompts** that actively force the reasoner to expose assumptions, walk through logic, and self-identify contradictions.

---

## Core Mechanism: Articulate-to-Discover

```
Current Thought/Answer
        ↓
[Generate Structured Articulation Prompt]
   "Walk me through your reasoning step-by-step.
    For each step, state: (1) what you conclude,
    (2) what evidence supports it, (3) what
    assumption you made, (4) what could go wrong."
        ↓
[Reasoner Produces Step-by-Step Walkthrough]
        ↓
[Auto-Analyze Walkthrough for:]
  - Unstated assumptions
  - Evidence gaps
  - Logical jumps
  - Contradictions with other nodes
  - Overconfident claims (no uncertainty markers)
        ↓
[Surface Self-Identified Issues as Critique Nodes]
        ↓
[Optional: Trigger refine_thoughts loop (T2-2D)]
```

---

## Technical Specification

### New Tool: `articulate_reasoning`

```json
{
  "name": "articulate_reasoning",
  "description": "Apply the rubber-duck effect — prompt the reasoning to explain itself step-by-step and auto-detect self-identified gaps, assumptions, and contradictions. Generates a structured walkthrough that surfaces issues through articulation itself.",
  "parameters": {
    "deliberation_id": "string",
    "target_node_id": "string? — Node to articulate. Default: consensus answer or frontier node.",
    "articulation_style": "string? — 'linear' | 'contrarian' | 'socratic' | 'evidence-first' (default: 'linear')",
    "auto_critique": "boolean? — If true, automatically create critique nodes from detected gaps (default: true)",
    "max_steps": "integer? — Maximum walkthrough steps to generate (default: 7)",
    "include_uncertainty_markers": "boolean? — Require uncertainty flags per step (default: true)"
  }
}
```

### Tool: `duck_panel_multi_perspective`

A multi-LLM "duck panel" inspired by nesquikm but integrated into reasonkit-think:

```json
{
  "name": "duck_panel_multi_perspective",
  "description": "Query multiple reasoning perspectives simultaneously on a thought. Each 'duck' applies a different lens: Skeptic, Advocate, Implementer, User, Auditor. Results returned as parallel articulation walkthroughs for cross-validation.",
  "parameters": {
    "deliberation_id": "string",
    "target_node_id": "string?",
    "duck_providers": "array? — List of LLM providers to query (default: all available)",
    "duck_lenses": "array? — 'skeptic' | 'advocate' | 'implementer' | 'user' | 'auditor' (default: all 5)"
  }
}
```

### Response Struct

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArticulationWalkthrough {
    pub node_id: String,
    pub steps: Vec<ArticulationStep>,
    pub self_identified_issues: Vec<SelfIdentifiedIssue>,
    pub confidence_adjustment: f64, // Delta from original confidence
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArticulationStep {
    pub step_number: u32,
    pub conclusion: String,           // What this step concludes
    pub evidence: String,              // Supporting evidence stated
    pub assumption: String,           // Assumption made (explicit or implicit)
    pub uncertainty_flag: Option<f64>, // 0.0 = certain, 1.0 = uncertain
    pub risk_note: String,            // "What could go wrong"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelfIdentifiedIssue {
    pub issue_type: IssueType,        // AssumptionGap | EvidenceWeakness | LogicJump | Contradiction | Overconfidence
    pub step_number: u32,
    pub description: String,
    pub severity: f64,                // 0.0–1.0
    pub self_discovered: bool,        // True if reasoner flagged it themselves
}
```

---

## Articulation Prompt Templates

### Linear Walkthrough (Default)

```
RUBBER DUCK ARTICULATION — LINEAR WALKTHROUGH

You are explaining your reasoning to a rubber duck. The duck knows nothing 
about your problem. Be explicit and thorough.

Target to explain: {node_content}

Walk through your reasoning step-by-step (max {max_steps} steps). 
For EACH step, provide:

1. CONCLUSION: What you conclude or decide in this step
2. EVIDENCE: What data, facts, or prior reasoning supports this
3. ASSUMPTION: What you're assuming without proof
4. UNCERTAINTY: How confident are you? (0.0 = certain, 1.0 = uncertain)
5. RISK: What could go wrong if this step is wrong?

Format each step as:
[STEP N] CONCLUSION: ... | EVIDENCE: ... | ASSUMPTION: ... | UNCERTAINTY: X.X | RISK: ...
```

### Contrarian Walkthrough

```
RUBBER DUCK ARTICULATION — CONTRARIAN

You're explaining to a skeptical rubber duck who keeps asking "But what if 
you're wrong?" Challenge your own reasoning.

Target: {node_content}

For each claim in your reasoning, answer:
- What's the strongest counter-argument?
- What's the weakest assumption?
- What's the scenario where this completely fails?

Don't defend — find flaws.
```

### Socratic Walkthrough

```
RUBBER DUCK ARTICULATION — SOCRATIC

The duck asks you questions to probe deeper. For each step, the duck 
challenges your assumptions with "Why?"

Target: {node_content}

Walk through answering:
- WHY do you believe this? (Go deeper than surface)
- WHAT if your foundational assumption is wrong?
- HOW would you prove this wrong if you tried?
- WHO benefits from this conclusion? Who loses?
```

---

## Gap Detection Algorithm

The walkthrough is parsed and analyzed for patterns:

```rust
fn detect_self_identified_issues(walkthrough: &ArticulationWalkthrough) -> Vec<SelfIdentifiedIssue> {
    let mut issues = Vec::new();
    
    // 1. Assumption gaps — steps with "ASSUMPTION" but no evidence
    for step in &walkthrough.steps {
        if !step.assumption.is_empty() && step.evidence.is_empty() {
            issues.push(SelfIdentifiedIssue {
                issue_type: IssueType::AssumptionGap,
                step_number: step.step_number,
                description: format!("Assumption '{}' has no supporting evidence", step.assumption),
                severity: 0.7,
                self_discovered: false, // Flagged by algorithm, not reasoner
            });
        }
        
        // 2. Low uncertainty on complex claims (proxy for overconfidence)
        if step.uncertainty_flag.unwrap_or(0.0) < 0.2 && step.conclusion.contains("always|never|definitely") {
            issues.push(SelfIdentifiedIssue {
                issue_type: IssueType::Overconfidence,
                step_number: step.step_number,
                description: "High-confidence claim uses absolute language without justification".to_string(),
                severity: 0.6,
                self_discovered: false,
            });
        }
        
        // 3. Risk note is empty on high-stakes steps
        if step.risk_note.is_empty() && step.conclusion.len() > 50 {
            issues.push(SelfIdentifiedIssue {
                issue_type: IssueType::RiskBlindSpot,
                step_number: step.step_number,
                description: "Complex conclusion with no risk acknowledgment".to_string(),
                severity: 0.5,
                self_discovered: false,
            });
        }
        
        // 4. Self-discovered issues — reasoner's own uncertainty markers
        if let Some(unc) = step.uncertainty_flag {
            if unc > 0.6 {
                issues.push(SelfIdentifiedIssue {
                    issue_type: IssueType::SelfAcknowledgedUncertainty,
                    step_number: step.step_number,
                    description: "Reasoner flagged their own uncertainty".to_string(),
                    severity: unc, // Use actual uncertainty as severity
                    self_discovered: true,
                });
            }
        }
    }
    
    issues
}
```

---

## Integration with Existing Tools

### With `refine_thoughts`

The rubber-duck tool can trigger `refine_thoughts` for auto-improvement:

```rust
// After articulate_reasoning detects issues, optionally auto-refine
if config.auto_refine && !issues.is_empty() {
    let critique_summary = issues.iter()
        .map(|i| format!("[{}] {}", i.issue_type.as_str(), i.description))
        .collect::<Vec<_>>()
        .join("\n");
    
    // Uses T2-2D's refine mechanism
    refine_thoughts(RefineMode::SelfReflexionLoop {
        max_rounds: 2,
        initial_critique: critique_summary,
    });
}
```

### With `duck_panel_multi_perspective`

The multi-perspective panel can feed into articulation:

```rust
// Get multiple perspectives on the same node
let perspectives = duck_panel_multi_perspective(duck_lenses: ["skeptic", "implementer"]);

// Cross-reference their walkthroughs for contradictions
let cross_issues = detect_contradictions_across_perspectives(perspectives);
```

### With `run_reasonkit_pipeline`

Rubber-duck can be added as a pipeline stage:

```rust
// In pipeline definition (after T7-P06 adversarial challenge)
PipelineStage::RubberDuckArticulation => {
    // Articulate the frontrunner, detect self-identified issues
    let walk = articulate_reasoning(
        target_node_id: frontrunner.node_id,
        articulation_style: "socratic",
    )?;
    
    // Issues become critique nodes with refines edges
    for issue in walk.self_identified_issues {
        create_critique_node(issue, &frontrunner.node_id)?;
    }
    
    // Update confidence based on self-identified weaknesses
    propagate_confidence(store, &session_id)?;
}
```

---

## Unique Value Proposition vs. Existing MCP Rubber Ducks

| Feature | Existing Rubber Duck MCPs | ReasonKit Rubber Duck |
|---------|---------------------------|----------------------|
| Structured articulation prompts | ❌ | ✅ Linear, Contrarian, Socratic |
| Auto-detection of gaps/assumptions | ❌ | ✅ Walkthrough parser |
| Self-identified issues as critique nodes | ❌ | ✅ DAG integration |
| Multi-perspective duck panel | ✅ (nesquikm) | ✅ Integrated with DAG |
| Triggers refine/reflexion loop | ❌ | ✅ T2-2D integration |
| Uncertainty quantification per step | ❌ | ✅ Confidence tracking |
| Pipeline stage integration | ❌ | ✅ T7-P07/P08 |
| Audit trail of self-discovery | ❌ | ✅ export_reasoning_audit |

---

## Implementation Checklist

- [ ] `articulate_reasoning` tool registered in main.rs
- [ ] Articulation prompt templates (linear, contrarian, socratic, evidence-first)
- [ ] Walkthrough parsing and issue detection algorithm
- [ ] SelfIdentifiedIssue types and severity scoring
- [ ] `duck_panel_multi_perspective` tool (integrates with T1-1A model provider)
- [ ] DAG node creation with `articulating` and `self_discovered` tags
- [ ] `refines` edge from critique nodes to original
- [ ] Confidence adjustment based on self-identified weaknesses
- [ ] Integration with T2-2D `run_reflexion_loop` (optional auto-refine)
- [ ] Pipeline stage addition to run_reasonkit_pipeline
- [ ] Audit output includes articulation walkthroughs

---

## File Changes

| File | Change |
|------|--------|
| `src/main.rs` | Register `articulate_reasoning`, `duck_panel_multi_perspective` |
| `src/schema.rs` | Add `ArticulationWalkthrough`, `ArticulationStep`, `SelfIdentifiedIssue` |
| `src/deliberation.rs` | Add `articulate()` method to `DeliberationSession` |
| `src/prompts/rubber_duck_prompts.md` | Articulation prompt templates |
| `src/pipeline/stages.rs` | Add `PipelineStage::RubberDuckArticulation` |

---

## Success Criteria

- [ ] `articulate_reasoning` generates step-by-step walkthrough from any node
- [ ] Auto-detects 5 issue types: AssumptionGap, EvidenceWeakness, LogicJump, Contradiction, Overconfidence
- [ ] Self-identified issues (reasoner's own uncertainty) vs algorithm-detected issues distinguished
- [ ] Creates proper DAG nodes with `articulating` tag and `refines` edges
- [ ] `duck_panel_multi_perspective` returns parallel walkthroughs from 5 lenses
- [ ] Pipeline integration adds rubber-duck stage after adversarial challenge
- [ ] Audit report includes full articulation walkthrough with issues

---

## References

- Chi et al., 1994 — "Self-Explanation: Generating Good Examples to Promote Learning" (Stanford)
- Rubin, 1977 — "Mnemonic Vocabulary" — original rubber duck reference
- Hunt & Thomas, 1999 — *The Pragmatic Programmer* — rubber duck debugging popularized
- Madaan et al., 2023 — *Self-Refine* (arXiv:2303.17651) — iterative self-critique
- nesquikm/mcp-rubber-duck — multi-LLM duck panel implementation
