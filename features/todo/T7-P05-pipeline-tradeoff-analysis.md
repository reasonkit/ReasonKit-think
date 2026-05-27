# T7-P05: Pipeline Stage — Tradeoff Analysis

**Tier:** 7 — Real Pipeline Stages  
**Priority:** P2  
**Status:** TODO  
**Effort:** Low–Medium (1–2 days)  
**Stage Position:** 5 of 10 in `run_reasonkit_pipeline`

---

## Problem Statement

After evidence gathering, the pipeline needs a formal mechanism to compare hypotheses/options across multiple evaluation criteria. Currently there's no structured tradeoff representation — the `score_thoughts` tool assigns a single number to each node with no breakdown by criterion.

Tradeoff analysis makes the evaluation matrix explicit:
- Which criteria matter?
- How much does each criterion matter (weights)?
- How does each option score on each criterion?
- What is gained and what is sacrificed with each option?

This prevents the common failure mode of "picking the option that scores best on the criterion we remembered to check."

---

## Core Architecture

### `TradeoffMatrix` Struct

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradeoffMatrix {
    pub matrix_id: String,
    pub session_id: String,

    /// The options being compared (hypothesis node IDs)
    pub options: Vec<TradeoffOption>,

    /// The criteria used for evaluation
    pub criteria: Vec<EvaluationCriterion>,

    /// Scores: option_id → criterion_id → score
    pub scores: HashMap<String, HashMap<String, f64>>,

    /// Computed weighted totals per option
    pub weighted_totals: HashMap<String, f64>,

    /// The recommended option (highest weighted total, if unambiguous)
    pub recommendation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradeoffOption {
    pub option_id: String,
    pub node_id: String,
    pub label: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluationCriterion {
    pub criterion_id: String,
    pub name: String,
    pub description: String,
    /// Relative importance [0, 1] — all weights sum to 1.0
    pub weight: f64,
    /// Higher score = better or worse for this criterion?
    pub higher_is_better: bool,
    /// Source: did this come from a hard constraint or soft preference?
    pub from_constraint: bool,
}
```

---

## Default Criteria by Problem Category

Pre-seeded criteria that agents can override:

```rust
fn default_criteria(category: &ProblemCategory) -> Vec<EvaluationCriterion> {
    match category {
        ProblemCategory::TechnicalArchitecture => vec![
            criterion("performance",    "System performance under load",          0.25),
            criterion("maintainability","Long-term code maintainability",          0.20),
            criterion("cost",           "Implementation + operational cost",       0.20),
            criterion("risk",           "Technical and delivery risk",             0.20),
            criterion("time_to_value",  "Time to first working version",           0.15),
        ],
        ProblemCategory::ProductDecision => vec![
            criterion("user_value",     "Value delivered to end users",            0.30),
            criterion("feasibility",    "Technical and resource feasibility",      0.25),
            criterion("time_to_market", "Speed to market",                         0.20),
            criterion("revenue_impact", "Revenue / business metric impact",        0.25),
        ],
        ProblemCategory::Comparison => vec![
            criterion("correctness",    "Solves the problem correctly",            0.35),
            criterion("simplicity",     "Solution simplicity / DRY",               0.25),
            criterion("compatibility",  "Fits existing constraints",               0.20),
            criterion("longevity",      "How long will this solution hold?",       0.20),
        ],
        _ => vec![
            criterion("quality",        "Overall quality of the solution",         0.40),
            criterion("risk",           "Risk involved",                           0.30),
            criterion("cost",           "Cost (time, money, complexity)",          0.30),
        ],
    }
}
```

---

## Tradeoff Matrix Computation

```rust
fn compute_weighted_totals(matrix: &mut TradeoffMatrix) {
    for option in &matrix.options {
        let total: f64 = matrix.criteria.iter().map(|criterion| {
            let raw_score = matrix.scores
                .get(&option.option_id)
                .and_then(|m| m.get(&criterion.criterion_id))
                .copied()
                .unwrap_or(0.5);  // Default: neutral

            // Invert if lower-is-better
            let normalized = if criterion.higher_is_better { raw_score } else { 1.0 - raw_score };
            normalized * criterion.weight
        }).sum();

        matrix.weighted_totals.insert(option.option_id.clone(), total);
    }

    // Compute recommendation
    let best = matrix.options.iter()
        .max_by(|a, b| {
            matrix.weighted_totals[&a.option_id]
                .partial_cmp(&matrix.weighted_totals[&b.option_id])
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|o| o.option_id.clone());

    matrix.recommendation = best;
}
```

---

## Stage 5 Pipeline Output

```rust
PipelineStage::TradeoffAnalysis => {
    let hypotheses = session.get_hypothesis_nodes();
    let category = &session.problem_category;

    let options: Vec<TradeoffOption> = hypotheses.iter().map(|h| TradeoffOption {
        option_id: extract_hypothesis_id(h),
        node_id: h.node_id.clone(),
        label: format!("Hypothesis {}", extract_hypothesis_id(h)),
        summary: truncate(&h.content, 120),
    }).collect();

    let criteria = default_criteria(category);

    // Create matrix (scores to be filled by agent or evidence aggregation)
    let mut matrix = TradeoffMatrix {
        matrix_id: new_id(),
        session_id: session.session_id.clone(),
        options,
        criteria: criteria.clone(),
        scores: HashMap::new(),
        weighted_totals: HashMap::new(),
        recommendation: None,
    };

    // Seed scores from evidence (T7-P04)
    for evidence_score in session.get_hypothesis_evidence_scores() {
        for criterion in &criteria {
            // Only set quality/evidence criteria from evidence layer
            if criterion.criterion_id == "quality" || criterion.criterion_id == "correctness" {
                let option_scores = matrix.scores.entry(evidence_score.hypothesis_id.clone())
                    .or_insert_with(HashMap::new);
                option_scores.insert(criterion.criterion_id.clone(), evidence_score.net_evidence_score);
            }
        }
    }

    compute_weighted_totals(&mut matrix);
    session.tradeoff_matrix = Some(matrix.clone());

    // Create a summary tradeoff node
    let summary = format_matrix_summary(&matrix);
    session.add_node(DeliberationNode {
        content: summary,
        tags: vec!["stage:tradeoff_analysis".to_string(), "tradeoff_matrix".to_string()],
        confidence_score: 0.8,
        ..Default::default()
    });

    PipelineStageOutput {
        stage: PipelineStage::TradeoffAnalysis,
        nodes_created: 1,
        summary: format!("{} options × {} criteria — recommended: {:?}",
            matrix.options.len(), matrix.criteria.len(), matrix.recommendation),
        ..Default::default()
    }
}
```

---

## Tool: `set_tradeoff_score`

```json
{
  "name": "set_tradeoff_score",
  "description": "Assign a score to a specific option on a specific criterion in the tradeoff matrix. After setting all scores, the matrix computes weighted totals and a recommendation automatically.",
  "parameters": {
    "deliberation_id": "string",
    "option_id": "string — Hypothesis/option ID",
    "criterion_id": "string — Criterion to score",
    "score": "number — Score [0,1] where 1 = best possible on this criterion"
  }
}
```

---

## Success Criteria

- [ ] `TradeoffMatrix` created with default criteria per problem category
- [ ] Evidence scores from Stage 4 seed quality/correctness criteria
- [ ] `set_tradeoff_score` allows agent to complete the matrix
- [ ] Weighted totals computed automatically
- [ ] Recommendation field set to highest-scoring option
- [ ] Tradeoff summary node created with `stage:tradeoff_analysis` tag
- [ ] `export_reasoning_audit` renders the matrix in tabular form

---

## References

- Saaty, 1980 — "The Analytic Hierarchy Process" — structured multi-criteria decision making
- Hammond, Keeney, Raiffa, 1998 — "Smart Choices: A Practical Guide to Making Better Decisions"
- Pugh, 1991 — Pugh Concept Selection (Pugh Matrix) — engineering decision matrices
