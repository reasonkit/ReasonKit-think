# T6-6A: Cross-Session Pattern Extraction

**Tier:** 6 — Learning and Memory Layer  
**Priority:** P5  
**Status:** TODO  
**Effort:** Medium (2–3 days)  
**Depends on:** None (standalone persistence layer)

---

## Problem Statement

Every reasoning session currently lives and dies in isolation. When a deliberation finishes:
- The reasoning strategies that worked well are forgotten
- The argument structures that produced high-quality conclusions are lost
- Patterns of productive vs. unproductive reasoning paths vanish

A truly intelligent system learns from its own history. If ReasonKit-think has successfully solved "how to prioritize competing technical requirements" 3 times using a specific pattern (e.g., MoSCoW analysis + Bayesian scoring + adversarial challenge), that pattern should be available for similar future sessions.

---

## Academic Research

### Case-Based Reasoning (Aamodt & Plaza, 1994)
- "Case-Based Reasoning: Foundational Issues, Methodological Variations, and System Approaches" (AI Communications, 7(1), 39-59)
- 4-phase cycle: **Retrieve** → **Reuse** → **Revise** → **Retain**
- A case = problem + solution + outcome
- **Application:** Each session = a case; extract successful patterns for future retrieval

### Analogical Reasoning (Gentner, 1983)
- "Structure-Mapping: A Theoretical Framework for Analogy" (Cognitive Science, 7(2), 155-170)
- Analogies work by structural alignment: mapping relations, not just objects
- **Application:** Pattern matching looks for structural similarity in argument graphs, not just topic similarity

### Meta-Learning / Learning to Learn (Schmidhuber, 1987)
- Systems that learn which learning strategies work in which contexts
- **Application:** The pattern extraction system learns which reasoning approaches work for which problem types

### Transfer Learning (Pan & Yang, 2010)
- "A Survey on Transfer Learning" (IEEE TKDE, 22(10), 1345-1359)
- Knowledge from a source domain can be transferred to improve performance in a target domain
- **Application:** Patterns from past sessions transfer to new sessions with similar problem signatures

---

## Persistence Architecture

Two JSON files stored at `~/.local/share/reasonkit/think/`:

### `patterns.json` — Successful Reasoning Patterns

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReasoningPattern {
    pub pattern_id: String,
    pub name: String,

    /// What kind of problem does this pattern apply to?
    pub problem_signature: ProblemSignature,

    /// The reasoning strategy that worked
    pub strategy: ReasoningStrategy,

    /// Evidence of success
    pub success_evidence: SuccessEvidence,

    /// How many sessions used this pattern successfully?
    pub usage_count: u32,

    /// Average quality improvement vs sessions without this pattern
    pub avg_quality_delta: f64,

    /// ISO 8601 date first observed
    pub first_seen: String,
    pub last_seen: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProblemSignature {
    /// High-level problem category (inferred from session intent)
    pub category: ProblemCategory,

    /// Keywords frequently appearing in the session root nodes
    pub keywords: Vec<String>,

    /// Number of branches typically explored
    pub typical_branch_count: u32,

    /// Whether temporal ordering was important
    pub temporal: bool,

    /// Whether the problem involved multi-stakeholder tradeoffs
    pub tradeoff_heavy: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProblemCategory {
    TechnicalArchitecture,
    ProductDecision,
    TroubleDebugging,
    PlanningSequencing,
    EthicalDilemma,
    RiskAssessment,
    ResearchSynthesis,
    Comparison,
    RootCauseAnalysis,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReasoningStrategy {
    /// Ordered list of tools/paradigms used most effectively
    pub tool_sequence: Vec<String>,

    /// Expansion strategies that worked (DiverseLens, LeastToMost, etc.)
    pub effective_strategies: Vec<String>,

    /// Verification approaches that improved quality
    pub verification_approaches: Vec<String>,

    /// Optimal branch count for this problem type
    pub optimal_branch_count: Option<u32>,

    /// Whether adversarial mode helped
    pub adversarial_improved_quality: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuccessEvidence {
    /// Final quality score of the session
    pub quality_score: f64,

    /// Number of nodes in final consensus path
    pub consensus_node_count: u32,

    /// Fraction of challenged claims that survived adversarial review
    pub adversarial_survival_rate: Option<f64>,

    /// Source sessions this pattern was extracted from
    pub source_session_ids: Vec<String>,
}
```

---

## New Tools

### `extract_reasoning_patterns`

```json
{
  "name": "extract_reasoning_patterns",
  "description": "At the end of a successful reasoning session, extract the effective reasoning patterns and save them to the cross-session pattern library. Patterns include: which tools were used in which order, what expansion strategies worked, how adversarial review changed the outcome.",
  "parameters": {
    "deliberation_id": "string",
    "min_quality_threshold": "number? — Only extract if session quality ≥ this value (default: 0.70)",
    "pattern_name": "string? — Human-readable label for this pattern"
  }
}
```

### `recall_similar_patterns`

```json
{
  "name": "recall_similar_patterns",
  "description": "Before starting a reasoning session, search the pattern library for similar past sessions. Returns the most relevant patterns with their successful strategies. Use this to initialize your reasoning approach with battle-tested strategies.",
  "parameters": {
    "problem_description": "string — Brief description of what you're trying to reason about",
    "top_k": "number? — Return top K matching patterns (default: 3)",
    "min_usage_count": "number? — Only return patterns used at least N times (default: 2)"
  }
}
```

### `list_known_patterns`

```json
{
  "name": "list_known_patterns",
  "description": "List all patterns in the cross-session library with their statistics. Shows which reasoning strategies have been validated most often.",
  "parameters": {
    "category": "string? — Filter by problem category",
    "sort_by": "string? — 'usage_count' | 'quality_score' | 'recency' (default: usage_count)"
  }
}
```

---

## Pattern Matching Algorithm

Simple keyword + category matching (no vector embeddings required):

```rust
pub fn find_similar_patterns(
    query: &str,
    patterns: &[ReasoningPattern],
    top_k: usize,
    min_usage: u32,
) -> Vec<(f64, &ReasoningPattern)> {
    let query_lower = query.to_lowercase();
    let query_tokens: HashSet<&str> = query_lower.split_whitespace().collect();

    let mut scored: Vec<(f64, &ReasoningPattern)> = patterns.iter()
        .filter(|p| p.usage_count >= min_usage)
        .map(|p| {
            // Token overlap with problem keywords
            let keyword_overlap = p.problem_signature.keywords.iter()
                .filter(|kw| query_tokens.contains(kw.to_lowercase().as_str()))
                .count() as f64;

            let keyword_score = keyword_overlap / (query_tokens.len() as f64 + 1.0);

            // Boost for patterns with high evidence
            let quality_boost = p.success_evidence.quality_score * 0.3;
            let usage_boost = (p.usage_count as f64).ln() * 0.1;

            let score = keyword_score * 0.6 + quality_boost + usage_boost;
            (score, p)
        })
        .filter(|(s, _)| *s > 0.1)
        .collect();

    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(top_k);
    scored
}
```

---

## `solutions.json` — Session Summary Archive

A lighter-weight archive of all completed sessions for general lookup:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub session_id: String,
    pub intent: String,           // Initial reasoning intent
    pub conclusion: String,       // consensus_answer output (truncated to 500 chars)
    pub quality_score: f64,
    pub tool_sequence: Vec<String>,
    pub node_count: u32,
    pub paradigm_used: Vec<String>, // e.g., ["ToT", "adversarial", "Bayesian"]
    pub completed_at: String,
}
```

---

## Prompt: `pattern-recall-pack`

```
CROSS-SESSION PATTERN RECALL

Before starting a new reasoning session:
1. Call: recall_similar_patterns(problem_description="<your problem>")
2. Review the returned patterns' tool_sequence and effective_strategies
3. Adapt the best-matching strategy to your current session
4. When done, call: extract_reasoning_patterns(deliberation_id="...", min_quality_threshold=0.75)
   to contribute your session to the library

This is how ReasonKit-think learns from its own experience.
The more sessions run, the smarter the initialization recommendations become.
```

---

## Success Criteria

- [ ] `patterns.json` created and persisted at `~/.local/share/reasonkit/think/patterns.json`
- [ ] `solutions.json` created and persisted at `~/.local/share/reasonkit/think/solutions.json`
- [ ] `extract_reasoning_patterns` extracts tool_sequence, strategy, and quality from completed session
- [ ] `recall_similar_patterns` returns ranked matching patterns using keyword scoring
- [ ] `list_known_patterns` returns all patterns with statistics
- [ ] Pattern file version-controlled (format version field in JSON header)
- [ ] `pattern-recall-pack` prompt accessible
- [ ] `export_reasoning_audit` includes note when pattern was recalled for session

---

## References

- Aamodt & Plaza, 1994 — "Case-Based Reasoning: Foundational Issues" (AI Communications 7(1), 39-59)
- Gentner, 1983 — "Structure-Mapping: A Theoretical Framework for Analogy" (Cognitive Science 7(2), 155-170)
- Schmidhuber, 1987 — Thesis on meta-learning
- Pan & Yang, 2010 — "A Survey on Transfer Learning" (IEEE TKDE 22(10), 1345-1359)
