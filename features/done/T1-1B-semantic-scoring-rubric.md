# T1-1B: Semantic Scoring Rubric — Replace Heuristic `len % 37.0` Scoring

**Tier:** 1 — Foundational Core  
**Priority:** P0  
**Status:** READY-TO-IMPLEMENT (spec revised 2026-05-18)  
**Effort:** Medium (2–3 days)  
**Depends on:** Nothing — standalone; LLM-backed path wires to T1-1A later  
**Rubber-duck reviewed:** Yes — blocking issue (intra-batch novelty), 9 non-blocking issues fixed  
**Research sources:** 8 verified arXiv papers + codebase deep-dive

---

## Problem Statement

Every scoring operation in `reasonkit-think` currently uses arithmetic on string lengths:

```rust
// src/main.rs ~line 1965–1970 (score() method in DeliberationStore)
let len = node.content.len() as f64;
let correctness_proxy = (0.4 + (len % 37.0) / 100.0).clamp(0.0, 1.0);
let evidence_quality  = (0.3 + (len % 23.0) / 100.0).clamp(0.0, 1.0);
let risk              = (0.2 + (len % 19.0) / 100.0).clamp(0.0, 1.0);
let cost              = (0.2 + (len % 17.0) / 100.0).clamp(0.0, 1.0);
let novelty           = (0.3 + (len % 29.0) / 100.0).clamp(0.0, 1.0);
```

**The math is modular arithmetic on byte lengths. It is meaningless:**
- A 37-character node and a 74-character node score identically (`len % 37 == 0` for both)
- A long incoherent rant can outscore a short precise insight
- Two nodes with semantically identical content but different whitespace score differently
- The `prune_thoughts` tool sorts exclusively by `node.score` → pruning is random noise

All downstream reasoning — **pruning**, **consensus routing**, **autopilot quality checks**, **pipeline stage scoring** — is built on random numbers. This is the single most foundational defect in the codebase.

### What the Composite Score Formula Currently Does

```rust
// src/main.rs ~line 1972–1976
let total = correctness_proxy * w.correctness_proxy   // 0.30
          + evidence_quality  * w.evidence_quality    // 0.25
          + (1.0 - risk)      * w.risk                // 0.20 — risk INVERTED
          + (1.0 - cost)      * w.cost                // 0.10 — cost INVERTED
          + novelty           * w.novelty;            // 0.15
```

The inversion of `risk` and `cost` is intentional and must be preserved: `risk=0` means safe/confident → rewarded; `cost=0` means efficient/concise → rewarded.

### Affected Call Sites (full inventory)

```bash
grep -n "% 37\|% 23\|% 19\|% 17\|% 29\|content_len\|len % " src/main.rs
```

**Found at (verified via code inspection):**
1. `score()` in `DeliberationStore` (~line 1954–2006) — **primary site, all 5 dimensions**
2. No secondary sites in autopilot or pipeline — they call `score()` then read `node.score`

The `consensus_answer` handler reads `node.score` (set by `score_thoughts`) but does not re-compute scores.

---

## Research Foundation

All papers verified via direct arXiv access (2026-05-18).

### R1 — Process Reward Models (Lightman et al., 2023)
- **Citation:** arXiv:2305.20050 — "Let's Verify Step by Step" (NeurIPS 2024)
- **Abstract verified:** "process supervision significantly outperforms outcome supervision for training models to solve problems from the MATH dataset. Process-supervised model solves 78% of problems."
- **Application:** Each node in our DAG IS a reasoning step (process reward). Scoring node-level quality is the correct architecture. The rubric must score STEPS, not sessions.

### R2 — Self-Consistency (Wang et al., 2022)
- **Citation:** arXiv:2203.11171 — "Self-Consistency Improves Chain of Thought Reasoning" (ICLR 2023)
- **Abstract verified:** "samples a diverse set of reasoning paths...selects the most consistent answer by marginalizing out the sampled reasoning paths. +17.9% on GSM8K."
- **Application:** Diversity = semantic diversity, not surface-form variation. The novelty dimension MUST compare against actual content, not branch tags.

### R3 — Tree of Thoughts (Yao et al., 2023)
- **Citation:** arXiv:2305.10601 — "Tree of Thoughts: Deliberate Problem Solving with LLMs" (NeurIPS 2023)
- **Abstract verified:** "enables exploration over coherent units of text (thoughts)...self-evaluating choices to decide the next course of action. GPT-4 CoT: 4%, ToT: 74% on Game of 24."
- **Application:** Self-evaluation = scoring each thought candidate before selecting which to expand. This confirms the `score_thoughts` → `prune_thoughts` workflow is architecturally correct.

### R4 — Reflexion (Shinn et al., 2023)
- **Citation:** arXiv:2303.11366 — "Reflexion: Language Agents with Verbal Reinforcement Learning" (NeurIPS 2023)
- **Abstract verified:** "Reflexion agents verbally reflect on task feedback signals...91% pass@1 on HumanEval, surpassing GPT-4 at 80%."
- **Application:** Uncertainty acknowledgment in reasoning steps (epistemic markers like "might", "unclear") is a valid signal. Steps that express appropriate uncertainty are more trustworthy than falsely confident ones.

### R5 — MCTSr (Zhang et al., 2024)
- **Citation:** arXiv:2406.07394 — "MCT Self-Refine: LLMs + Monte Carlo Tree Search"
- **Abstract verified:** "constructs a Monte Carlo search tree through iterative Selection, self-refine, self-evaluation, and Backpropagation, utilizing improved UCB formula. Significant improvements on GSM8K, GSM Hard, MATH, AIME."
- **Application:** UCB balance of exploration (novelty) vs exploitation (coherence) validates having BOTH novelty and coherence as dimensions. High-novelty nodes get explored even if currently lower-scored.

### R6 — DUP (Wang et al., 2024)
- **Citation:** arXiv:2404.14963 — "Deeply Understanding the Problems" (Frontiers of Computer Science 2025)
- **Abstract verified:** "semantic misunderstanding errors...the major factor limiting the reasoning performance of LLMs. DUP achieves 97.1% accuracy on GSM8K zero-shot."
- **Application:** Correctness proxy must capture SEMANTIC alignment with the problem/goal, not just surface-form token overlap. Jaccard similarity is a proxy — we explicitly document its limitations.

### R7 — Mind Evolution (Schuurmans et al., 2025)
- **Citation:** arXiv:2501.09891 — "Mind Evolution: Evolving Inference-Time Compute in LLMs"
- **Abstract verified:** "Mind Evolution solves more than 98% of TravelPlanner instances using Gemini 1.5 Pro...significantly outperforms Best-of-N and Sequential Revision."
- **Application:** Recombination + refinement strategies require good scoring to guide search. The scoring rubric is the fitness function of an evolutionary search over reasoning graphs.

### R8 — HellaSwag (Zellers et al., 2019)
- **Citation:** arXiv:1905.07830 — "HellaSwag: Can a Machine Really Finish Your Sentence?" (ACL 2019)
- **Abstract verified:** "state-of-the-art models struggle (<48%) on commonsense inference despite near-human BERT scores...adversarial filtering reveals inner workings of deep pretrained models."
- **Application:** Lexical overlap is insufficient for coherence judgment. Our correctness_proxy explicitly acknowledges it measures *lexical coherence*, not logical entailment. The LLM-backed path (T1-1A) handles true semantic evaluation.

---

## Design Philosophy: Five-Axis Proxy System

### Why Keep the Existing 5-Axis Interface

The existing `ScoreWeights` struct has 5 named fields (`correctness_proxy`, `evidence_quality`, `risk`, `cost`, `novelty`) that are:
1. Used in `ScoreThoughtsInput` (MCP API surface — breaking changes need major version bump)
2. Tested in `src/main.rs:5413–5415` (the `score_weights_from_text` test)
3. Already well-understood by callers (Claude, Codex, Gemini passing natural language weight descriptions)

**We keep all 5 field names exactly as-is and replace only the COMPUTATION inside each.**

### Revised Semantic Meaning of Each Axis

| Axis Field | Old Computation | New Semantic | New Heuristic Proxy |
|------------|-----------------|-------------|---------------------|
| `correctness_proxy` | `len % 37.0` | Lexical coherence with parent/goal | Jaccard similarity: node ↔ parent+goal blend |
| `evidence_quality` | `len % 23.0` | Evidence signal density | Numbers, citations, URLs, units normalized by word count |
| `risk` | `len % 19.0` | Epistemic uncertainty level | Uncertainty marker density (inverted in formula: `1-risk` = certainty) |
| `cost` | `len % 17.0` | Verbosity / redundancy overhead | Filler phrase + extreme length penalty (inverted: `1-cost` = conciseness) |
| `novelty` | `len % 29.0` | Semantic divergence from all peers | `1 - max_jaccard_sim` against **full peer pool** (intra-batch + prior nodes) |

**Default weights (unchanged from existing defaults):**

| Axis | Default Weight | Rationale |
|------|---------------|-----------|
| `correctness_proxy` | 0.30 | Coherence of reasoning chain — most important dimension |
| `evidence_quality` | 0.25 | Verifiability — critical for reliable conclusions |
| `risk` | 0.20 | Certainty — confident steps advance deliberation |
| `cost` | 0.10 | Efficiency — minor factor, filters pure fluff |
| `novelty` | 0.15 | Diversity — prevents branch collapse in search |

---

## Technical Specification

### Helper Functions (new, free-standing)

```rust
/// Tokenize text to lowercase content tokens, filtering stopwords.
/// Only retains tokens ≥ 2 chars with at least one alphabetic character.
fn tokenize_lower(text: &str) -> Vec<String> {
    const STOPWORDS: &[&str] = &[
        "the", "a", "an", "is", "are", "was", "were", "be", "been", "being",
        "have", "has", "had", "do", "does", "did", "will", "would", "could",
        "should", "may", "might", "shall", "can", "of", "in", "on", "at",
        "to", "for", "with", "by", "from", "up", "about", "into", "through",
        "during", "before", "after", "above", "below", "between", "each",
        "all", "both", "few", "more", "most", "other", "some", "such",
        "than", "then", "so", "and", "or", "but", "if", "its", "it",
        "this", "that", "these", "those", "we", "you", "he", "she", "they",
        "me", "him", "her", "us", "them", "my", "your", "his", "our",
        "what", "which", "who", "when", "where", "how", "why",
    ];
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 2 && w.chars().any(|c| c.is_alphabetic()))
        .map(|w| w.to_lowercase())
        .filter(|w| !STOPWORDS.contains(&w.as_str()))
        .collect()
}

/// Jaccard similarity between two string token sets.
/// Returns 1.0 if both empty (identical empty sets), 0.0 if one is empty.
fn jaccard_sim(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    if union == 0.0 { 0.0 } else { intersection / union }
}
```

### Scoring Function 1: `compute_correctness_proxy`

**What it measures:** Lexical coherence — does this step continue from its parent(s) and stay aligned with the session goal?

**Research basis:** DUP (R6) — semantic understanding errors are #1 bottleneck. HellaSwag (R8) — lexical overlap is insufficient but remains a fast proxy.

**Multi-parent design (rubber-duck finding #5):** Must aggregate across ALL parent nodes, not just `first()`. Merge/distill nodes have multiple parents. Using only the first parent would mis-score synthesis nodes.

```rust
/// Compute lexical coherence of `content` relative to its parent(s) and goal.
///
/// - No parents: scores against `goal` alone (root node or add_thought_node without parent)
/// - Single parent: 0.75 * parent_sim + 0.25 * goal_sim (rubber-duck finding #4 fix)
/// - Multiple parents: mean of parent similarities, then blend with goal
/// - Returns [0.15, 0.95] — never zero (empty/garbage gets 0.15 minimum)
fn compute_correctness_proxy(content: &str, parent_contents: &[&str], goal: &str) -> f64 {
    let content_tokens: HashSet<String> = tokenize_lower(content).into_iter().collect();

    // Degenerate case: empty content → very low coherence
    if content_tokens.is_empty() {
        return 0.15;
    }

    let goal_tokens: HashSet<String> = tokenize_lower(goal).into_iter().collect();
    let goal_sim = jaccard_sim(&content_tokens, &goal_tokens);

    if parent_contents.is_empty() {
        // Root node or parentless agent-authored node: score against goal
        return (0.40 + goal_sim * 0.55).min(0.95);
    }

    // Aggregate over all parents (handles merge/distill multi-parent nodes)
    let parent_sims: Vec<f64> = parent_contents
        .iter()
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            let parent_tokens: HashSet<String> = tokenize_lower(p).into_iter().collect();
            jaccard_sim(&content_tokens, &parent_tokens)
        })
        .collect();

    let avg_parent_sim = if parent_sims.is_empty() {
        0.0
    } else {
        parent_sims.iter().sum::<f64>() / parent_sims.len() as f64
    };

    // Weighted blend: parent continuity more important than goal alignment
    // (rubber-duck finding #4: max() was too easy to game)
    let blended = 0.75 * avg_parent_sim + 0.25 * goal_sim;
    (0.40 + blended * 0.55).clamp(0.15, 0.95)
}
```

### Scoring Function 2: `compute_evidence_quality`

**What it measures:** Evidence signal density — does the step contain verifiable specifics?

**Research basis:** PRM (R1) — each reasoning step should be verifiable. Lightman: "feedback for each intermediate reasoning step."

**Conservative design (rubber-duck finding #6):** Evidence markers CAN be faked (spam numbers). Cap signals conservatively. Length bonus is log-scaled and small.

```rust
/// Compute evidence signal density in `content`.
///
/// Signals: numbers/quantities, URLs/citations, unit-bearing values.
/// Returns [0.10, 1.0] — no-evidence floor at 0.10 (even unsupported claims have baseline value)
fn compute_evidence_quality(content: &str) -> f64 {
    let words: Vec<&str> = content.split_whitespace().collect();
    let total = words.len().max(1) as f64;

    // Signal 1: bare numbers (e.g. "78%", "42", "3.14")
    let numbers = words.iter()
        .filter(|w| w.trim_matches(|c: char| !c.is_numeric())
            .parse::<f64>().is_ok())
        .count() as f64;

    // Signal 2: URL/reference present
    let has_url = content.contains("http") || content.contains("arxiv")
        || content.contains("doi:") || content.contains("github.com");
    let url_score = if has_url { 0.20 } else { 0.0 };

    // Signal 3: citation-like patterns
    let lower = content.to_lowercase();
    let has_citation = lower.contains("et al")
        || (content.contains('[') && content.contains(']'))
        || lower.contains("arXiv")  // capitalized in original
        || lower.contains("cited");
    let citation_score = if has_citation { 0.15 } else { 0.0 };

    // Signal 4: unit-bearing quantities (strongly specific)
    let unit_count = words.iter().filter(|w| {
        let w_lower = w.to_lowercase();
        w_lower.ends_with('%') || w_lower.ends_with("ms") || w_lower.ends_with("kb")
            || w_lower.ends_with("mb") || w_lower.ends_with("gb") || w_lower.ends_with("hz")
            || w_lower.ends_with("px") || w_lower.ends_with("req/s") || w_lower.ends_with("k")
    }).count() as f64;

    // Cap number + unit contribution: prevent spam inflation
    let quantity_score = ((numbers * 0.06 + unit_count * 0.08) / (total / 10.0).max(1.0))
        .min(0.30);

    // Small log-scaled length bonus (longer steps have more opportunity for evidence)
    let length_bonus = ((total / 30.0).ln().max(0.0) * 0.06).min(0.15);

    let raw = quantity_score + url_score + citation_score + length_bonus;
    raw.clamp(0.10, 1.0)
}
```

### Scoring Function 3: `compute_novelty`

**What it measures:** Semantic divergence from ALL peers — both the other nodes being scored NOW (intra-batch) and prior session nodes.

**Research basis:** Self-Consistency (R2) — diverse reasoning paths improve accuracy. MCTSr (R5) — UCB exploration requires novelty signal.

**CRITICAL FIX (rubber-duck blocking issue #1):** The novelty pool MUST include intra-batch comparisons. When `expand_thoughts` creates 3 near-duplicate branches and you score them together, they must compete against each other. Prior version excluded the current scoring batch, letting all 3 claim high novelty.

```rust
/// Compute semantic novelty of `content` against all peer nodes.
///
/// `peer_pool`: ALL other node content strings — includes both:
///   - Prior session nodes (not in the current scoring batch)
///   - Other nodes IN the current scoring batch (intra-batch peers)
/// This prevents duplicate branches from all claiming high novelty.
///
/// Returns [0.10, 1.0] — floor at 0.10 (even duplicates have minimal value as
/// alternative expression; they may express the same idea more clearly).
fn compute_novelty(content: &str, peer_pool: &[&str]) -> f64 {
    if peer_pool.is_empty() {
        return 1.0;  // Trivially novel: no peers exist
    }

    let content_tokens: HashSet<String> = tokenize_lower(content).into_iter().collect();

    // Degenerate: empty content is not novel (it's nothing)
    if content_tokens.is_empty() {
        return 0.10;
    }

    let max_similarity = peer_pool.iter()
        .map(|peer| {
            let peer_tokens: HashSet<String> = tokenize_lower(peer).into_iter().collect();
            jaccard_sim(&content_tokens, &peer_tokens)
        })
        .fold(0.0_f64, f64::max);

    // novelty = 1 - max_similarity; floor at 0.10
    (1.0 - max_similarity).max(0.10)
}
```

**Construction of `peer_pool` in the `score()` caller:**
```rust
// For each node_id being scored:
// peer_pool = (all other nodes in scoring batch) + (all prior session nodes NOT in batch)
let batch_ids: HashSet<&str> = input.node_ids.iter().map(|s| s.as_str()).collect();
let peer_pool: Vec<&str> = all_node_content.iter()
    .filter(|(id, _)| *id != node_id)  // all nodes EXCEPT self
    .map(|(_, (c, _))| c.as_str())
    .collect();
// Note: this includes both batch-peers and prior-session nodes
// This is intentional per the rubber-duck fix
```

### Scoring Function 4: `compute_uncertainty_level` → stored in `risk` field

**What it measures:** Epistemic uncertainty — does the step acknowledge what it doesn't know?

**Research basis:** Reflexion (R4) — linguistic feedback signals include confidence. Steps that are highly uncertain should be flagged for verification, not simply discarded.

**Formula usage:** Stored in `risk` field. Code applies `(1.0 - risk) * w.risk`, so: high uncertainty → high risk score → low contribution → uncertain steps are deprioritized (but NOT silently pruned).

```rust
/// Estimate epistemic uncertainty level in `content`.
/// Returns [0.05, 0.95]:
///   - 0.05 = strongly confident assertions
///   - 0.95 = highly uncertain, heavily qualified statements
///
/// Inverted in formula: (1 - uncertainty_level) = certainty score.
fn compute_uncertainty_level(content: &str) -> f64 {
    const UNCERTAINTY_MARKERS: &[&str] = &[
        "uncertain", "unclear", "maybe", "perhaps", "possibly", "probably",
        "might be", "could be", "not sure", "i think", "i believe", "seems like",
        "appears to", "roughly", "approximately", "estimated", "guessing",
        "speculate", "hypothesis", "tentatively", "somewhat", "sort of",
        "kind of", "hard to say", "difficult to determine",
    ];
    const CONFIDENCE_MARKERS: &[&str] = &[
        "definitely", "certainly", "clearly", "obviously", "proven", "confirmed",
        "verified", "exactly", "precisely", "demonstrated", "established",
        "evidence shows", "it is clear", "we know", "fact", "confirmed by",
    ];

    let lower = content.to_lowercase();
    let word_count = lower.split_whitespace().count().max(1) as f64;

    let uncertainty_count = UNCERTAINTY_MARKERS.iter()
        .filter(|m| lower.contains(*m))
        .count() as f64;
    let confidence_count = CONFIDENCE_MARKERS.iter()
        .filter(|m| lower.contains(*m))
        .count() as f64;

    // Normalize by document size to avoid penalizing long thorough analysis
    let density = (uncertainty_count - confidence_count) / (word_count / 15.0).max(1.0);

    // Baseline: moderate uncertainty is normal in reasoning steps
    (0.25 + density * 0.20).clamp(0.05, 0.95)
}
```

### Scoring Function 5: `compute_verbosity_penalty` → stored in `cost` field

**What it measures:** Verbosity/redundancy overhead — is the step padded with filler?

**Research basis:** Mind Evolution (R7) — efficient paths to solution. Steps should advance deliberation, not repeat prior content.

**Revised short-node design (rubber-duck finding #7):** `add_thought_node` supports valid terse thoughts ("rollback migration first"). The original spec penalized `<10 words` — too aggressive. The revised approach only penalizes `<3 tokens` (i.e., content that tokenizes to fewer than 3 meaningful words after stopword removal) AND very long verbose blocks (>350 words).

**Formula usage:** Stored in `cost` field. Code applies `(1.0 - cost) * w.cost`, so: high verbosity → high cost → low contribution → concise steps are rewarded.

```rust
/// Estimate verbosity/redundancy overhead in `content`.
/// Returns [0.0, 0.95]:
///   - 0.0 = perfectly concise and substantive
///   - 0.95 = heavily padded with filler phrases
///
/// Inverted in formula: (1 - verbosity) = conciseness score.
fn compute_verbosity_penalty(content: &str) -> f64 {
    const FILLER_PHRASES: &[&str] = &[
        "it is worth noting that", "it should be mentioned that",
        "as mentioned above", "as noted earlier", "as stated above",
        "in other words", "to put it differently", "needless to say",
        "it goes without saying", "to be honest", "to be clear",
        "as i said", "to reiterate", "let me rephrase",
        "at the end of the day", "all things considered",
        "it is important to note", "it is crucial to understand",
    ];

    let lower = content.to_lowercase();
    let word_count = content.split_whitespace().count();
    let token_count = tokenize_lower(content).len();

    // Ultra-short nodes: only penalize when TOKENS (not words) < 3
    // This allows imperative commands like "rollback migration" (2 words but meaningful)
    // (rubber-duck finding #7: original < 10 word threshold was too aggressive)
    let brevity_penalty = if token_count < 3 { 0.25 } else { 0.0 };

    // Very long nodes: likely verbose/rambling (>350 words is unusual for a single thought)
    let length_penalty = if word_count > 350 {
        0.30
    } else if word_count > 200 {
        0.10
    } else {
        0.0
    };

    let filler_count = FILLER_PHRASES.iter()
        .filter(|f| lower.contains(*f))
        .count() as f64;

    // Normalize filler by document size
    let filler_penalty = (filler_count * 0.08 / (word_count as f64 / 50.0).max(1.0)).min(0.40);

    (brevity_penalty + length_penalty + filler_penalty).min(0.95)
}
```

---

## Data Structure Changes

### `DeliberationSession` — Add `session_weights`

```rust
// In struct DeliberationSession { ... } — ADD:
session_weights: Option<ScoreWeights>,
// After: verification_policy: VerificationPolicy,
```

Since it's `Option`, this is fully backward-compatible. Old persisted `state.json` without this field deserializes as `None`.

### `SetScoringRubricInput` and `SetScoringRubricResult` — New tool structs

```rust
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct SetScoringRubricInput {
    deliberation_id: String,
    /// Weight for lexical coherence with parent/goal (default: 0.30)
    #[serde(default)]
    correctness_proxy_weight: Option<f64>,
    /// Weight for evidence signal density (default: 0.25)
    #[serde(default)]
    evidence_quality_weight: Option<f64>,
    /// Weight for certainty/confidence (risk inverted in formula) (default: 0.20)
    #[serde(default)]
    certainty_weight: Option<f64>,
    /// Weight for conciseness (cost inverted in formula) (default: 0.10)
    #[serde(default)]
    conciseness_weight: Option<f64>,
    /// Weight for semantic novelty vs. peers (default: 0.15)
    #[serde(default)]
    novelty_weight: Option<f64>,
    /// Preset profile name: "creative", "analytical", "decision", "balanced", "research"
    #[serde(default)]
    preset: Option<String>,
    /// Pass true to clear session rubric and revert to global defaults
    #[serde(default)]
    reset: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct SetScoringRubricResult {
    deliberation_id: String,
    /// Effective weights now active for this session
    effective_weights: ScoreWeightsPublic,
    /// Whether a preset was applied
    preset_applied: Option<String>,
    /// Whether the rubric was reset to defaults
    reset: bool,
}

/// Public-facing weight struct (user-readable field names)
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ScoreWeightsPublic {
    correctness_proxy: f64,
    evidence_quality: f64,
    certainty: f64,    // maps from risk
    conciseness: f64,  // maps from cost
    novelty: f64,
}
```

### `score()` Method Refactor — Two-Pass Approach

The current `score()` method iterates over nodes with `get_mut()`, causing a borrow conflict if we need to look up parents and siblings simultaneously. The two-pass approach resolves this:

```rust
fn score(&mut self, input: ScoreThoughtsInput) -> Result<ScoreThoughtsResult, String> {
    let session = self.get_mut(&input.deliberation_id)?;
    let w = input.weights
        .or_else(|| session.session_weights.clone())
        .unwrap_or_default()
        .normalize();
    let analysis = heuristic_metadata("weighted_score_heuristic", input.node_ids.clone());

    // ─── PASS 1: Snapshot all node data (avoids get_mut/iteration borrow conflict) ───
    // Owned types only: no borrows escape this block.
    let all_node_content: HashMap<String, (String, Vec<String>)> = session.nodes
        .iter()
        .map(|(id, n)| (id.clone(), (n.content.clone(), n.parent_ids.clone())))
        .collect();
    let session_goal = session.goal.clone();
    let batch_ids: HashSet<&str> = input.node_ids.iter().map(|s| s.as_str()).collect();

    // Validate all targets exist atomically before any mutation
    for node_id in &input.node_ids {
        if !all_node_content.contains_key(node_id.as_str()) {
            return Err(format!("unknown node: {node_id}"));
        }
    }

    // ─── PASS 2: Compute scores (no mutation yet) ───
    // Use pre-built HashSet for O(1) batch_ids.contains() (rubber-duck finding #2)
    let mut raw: Vec<(String, f64, f64, f64, f64, f64, f64)> = Vec::new();

    for node_id in &input.node_ids {
        let (content, parent_ids) = &all_node_content[node_id.as_str()];

        // Collect ALL parent contents (multi-parent for merge/distill nodes)
        let parent_contents: Vec<&str> = parent_ids
            .iter()
            .filter_map(|pid| all_node_content.get(pid.as_str()))
            .map(|(c, _)| c.as_str())
            .collect();

        // Peer pool: all other nodes (intra-batch peers + prior session nodes)
        // CRITICAL: includes intra-batch peers to prevent duplicate branches
        // all claiming high novelty (rubber-duck blocking finding #1)
        let peer_pool: Vec<&str> = all_node_content
            .iter()
            .filter(|(id, _)| *id != node_id)  // exclude self only
            .map(|(_, (c, _))| c.as_str())
            .collect();

        let cp  = compute_correctness_proxy(content, &parent_contents, &session_goal);
        let eq  = compute_evidence_quality(content);
        let nov = compute_novelty(content, &peer_pool);
        let unc = compute_uncertainty_level(content);  // stored as risk
        let vb  = compute_verbosity_penalty(content);  // stored as cost

        let total = cp  * w.correctness_proxy
                  + eq  * w.evidence_quality
                  + (1.0 - unc) * w.risk    // certainty = 1 - uncertainty
                  + (1.0 - vb)  * w.cost    // conciseness = 1 - verbosity
                  + nov * w.novelty;
        raw.push((node_id.clone(), total, cp, eq, unc, vb, nov));
    }

    // ─── PASS 3: Apply scores back to nodes (mutation) ───
    let mut scores = Vec::with_capacity(raw.len());
    for (node_id, total, cp, eq, unc, vb, nov) in raw {
        if let Some(node) = session.nodes.get_mut(&node_id) {
            node.score = Some(total);
        }
        scores.push(NodeScore {
            node_id,
            total,
            correctness_proxy: cp,
            evidence_quality: eq,
            risk: unc,
            cost: vb,
            novelty: nov,
            rationale_tags: vec![
                "weighted".to_string(),
                "heuristic".to_string(),          // KEEP: test at line 5685 asserts this tag
                "structural-proxy".to_string(),   // NEW: clarifies scoring type
            ],
            analysis: analysis.clone(),
        });
    }

    scores.sort_by(|a, b| b.total.partial_cmp(&a.total).unwrap_or(std::cmp::Ordering::Equal));
    let ranked_node_ids = scores.iter().map(|s| s.node_id.clone()).collect();
    session.record_analysis(analysis.clone());

    Ok(ScoreThoughtsResult {
        deliberation_id: session.deliberation_id.clone(),
        scores,
        ranked_node_ids,
        analysis,
    })
}
```

---

## New Tool: `set_scoring_rubric`

Allows per-session persistent configuration of scoring weights. **One call configures all future `score_thoughts` calls** in that session (unless overridden per-call with `weights` field).

### Tool Description (for MCP manifest)
```
Configure the scoring rubric for a deliberation session. Set dimension weights to
prioritize what matters for your problem type. Weights are normalized automatically.

Use 'preset' shortcuts: "creative" (novelty-heavy), "analytical" (coherence+evidence),
"decision" (conciseness+evidence), "balanced" (default), "research" (evidence-heavy).

Pass reset=true to revert to global defaults.

Returns effective_weights showing exactly what weights are now active, so you can
verify the configuration before starting a scoring round.
```

### Preset Weight Profiles

| Preset | `correctness_proxy` | `evidence_quality` | `risk` (certainty) | `cost` (conciseness) | `novelty` | Use Case |
|--------|---------------------|--------------------|--------------------|----------------------|-----------|----------|
| `balanced` (default) | 0.30 | 0.25 | 0.20 | 0.10 | 0.15 | General reasoning |
| `creative` | 0.15 | 0.10 | 0.15 | 0.10 | 0.50 | Brainstorming, ideation |
| `analytical` | 0.40 | 0.30 | 0.15 | 0.05 | 0.10 | Code review, debugging |
| `decision` | 0.25 | 0.30 | 0.25 | 0.10 | 0.10 | Tradeoff analysis, strategy |
| `research` | 0.25 | 0.45 | 0.15 | 0.05 | 0.10 | Evidence-gathering, synthesis |

### Rubric Tool Handler (implementation sketch)

```rust
#[tool(description = "Configure per-session scoring rubric weights and presets.")]
fn set_scoring_rubric(
    &self,
    Parameters(input): Parameters<SetScoringRubricInput>,
) -> CallToolResult {
    let started = std::time::Instant::now();
    let result = {
        let mut store = lock_or_return!(self.deliberations, "deliberation");
        store.set_rubric(input)
    };
    self.obs.record_tool_latency("set_scoring_rubric", started.elapsed());
    match result {
        Ok(out) => self.persisted_success(&out),
        Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
    }
}
```

### `set_rubric()` in `DeliberationStore`

```rust
fn set_rubric(&mut self, input: SetScoringRubricInput) -> Result<SetScoringRubricResult, String> {
    let session = self.get_mut(&input.deliberation_id)?;

    // Handle reset path (rubber-duck finding #9)
    if input.reset.unwrap_or(false) {
        session.session_weights = None;
        return Ok(SetScoringRubricResult {
            deliberation_id: input.deliberation_id,
            effective_weights: weights_to_public(&ScoreWeights::default()),
            preset_applied: None,
            reset: true,
        });
    }

    // Apply preset if provided
    let preset_name = input.preset.as_deref().map(canonical_token);
    let base = match preset_name.as_deref() {
        Some("creative") => ScoreWeights {
            correctness_proxy: 0.15, evidence_quality: 0.10,
            risk: 0.15, cost: 0.10, novelty: 0.50,
        },
        Some("analytical") => ScoreWeights {
            correctness_proxy: 0.40, evidence_quality: 0.30,
            risk: 0.15, cost: 0.05, novelty: 0.10,
        },
        Some("decision") => ScoreWeights {
            correctness_proxy: 0.25, evidence_quality: 0.30,
            risk: 0.25, cost: 0.10, novelty: 0.10,
        },
        Some("research") => ScoreWeights {
            correctness_proxy: 0.25, evidence_quality: 0.45,
            risk: 0.15, cost: 0.05, novelty: 0.10,
        },
        _ => session.session_weights.clone().unwrap_or_default(),
    };

    // Apply any per-field overrides on top of preset
    let merged = ScoreWeights {
        correctness_proxy: input.correctness_proxy_weight.unwrap_or(base.correctness_proxy),
        evidence_quality:  input.evidence_quality_weight.unwrap_or(base.evidence_quality),
        risk:              input.certainty_weight.unwrap_or(base.risk),
        cost:              input.conciseness_weight.unwrap_or(base.cost),
        novelty:           input.novelty_weight.unwrap_or(base.novelty),
    }.normalize();

    session.session_weights = Some(merged.clone());

    Ok(SetScoringRubricResult {
        deliberation_id: input.deliberation_id,
        effective_weights: weights_to_public(&merged),
        preset_applied: preset_name,
        reset: false,
    })
}
```

---

## Backward Compatibility Analysis

### What does NOT change (guaranteed stable):
| Component | Status |
|-----------|--------|
| `ScoreWeights` struct field names | **UNCHANGED** |
| `ScoreThoughtsInput` schema | **UNCHANGED** |
| `NodeScore` struct field names | **UNCHANGED** |
| `score_weights_from_text()` aliases | **UNCHANGED** (new aliases only added) |
| `rationale_tags` "heuristic" tag | **PRESERVED** (test line 5685 passes) |
| State file format (state.json) | **BACKWARD COMPAT** via `Option<ScoreWeights>` |
| Existing test at line 5413–5415 | **PASSES** (weight parsing unchanged) |

### What changes (semantically, not structurally):
| Component | Old behavior | New behavior |
|-----------|--------------|-------------|
| `node.score` value | Random `len % N` result | Structured semantic proxy |
| `NodeScore.rationale_tags` | `["weighted", "heuristic"]` | `["weighted", "heuristic", "structural-proxy"]` |
| Pruning order | Random/noise | Semantically guided |
| Session state | No rubric field | Has `session_weights: None` field |

### Serialization Regression Test (required):
```rust
#[test]
fn old_state_without_session_weights_deserializes_correctly() {
    let old_session_json = r#"{
        "deliberation_id": "delib-old",
        "session_id": "sess-1",
        "mode": "reasonkit",
        "profile": "balanced",
        "goal": "Test backward compat",
        "constraints": [],
        "limits": {"max_nodes": 64, "max_edges": 256, "max_branches_per_expand": 4},
        "verification_policy": {"min_independent_groups": 2, "allow_tier3_for_independence": false, "require_tier1_unambiguous_for_critical": true, "fail_closed_on_critical_unresolved": true},
        "nodes": {},
        "children_by_parent": {},
        "branch_index": {},
        "frontier": [],
        "verification_matrix": [],
        "stage_findings": [],
        "route_decision": null,
        "edges": [],
        "strict_adjacency": {},
        "analysis_runs": []
    }"#;
    // Must NOT fail — old state has no session_weights field
    let session: DeliberationSession = serde_json::from_str(old_session_json)
        .expect("backward compat: old state must deserialize");
    assert!(session.session_weights.is_none());
}
```

---

## Test Plan

### New Unit Tests Required

All tests go in the `#[cfg(test)]` section of `src/main.rs`.

#### Test Group A: Scoring Function Correctness

```rust
#[test]
fn correctness_proxy_is_higher_for_coherent_continuation() {
    // A step that directly continues its parent should score higher than
    // a step that introduces unrelated vocabulary
    let parent = "The database connection pool is exhausted under load";
    let coherent = "We need to increase the connection pool size and set max connections";
    let tangential = "The user interface should have better accessibility features";

    let coherent_score = compute_correctness_proxy(
        coherent, &[parent], "fix database performance issues"
    );
    let tangential_score = compute_correctness_proxy(
        tangential, &[parent], "fix database performance issues"
    );
    assert!(coherent_score > tangential_score,
        "coherent: {coherent_score:.3}, tangential: {tangential_score:.3}");
}

#[test]
fn correctness_proxy_handles_multi_parent_merge_nodes() {
    let parent_a = "Database queries are slow under heavy concurrent load";
    let parent_b = "Connection pooling configuration affects throughput";
    let synthesis = "Increasing pool size and adding query caching addresses both the load and configuration issues";
    
    let score = compute_correctness_proxy(synthesis, &[parent_a, parent_b], "optimize database");
    assert!(score > 0.5, "synthesis node should have decent coherence: {score:.3}");
}

#[test]
fn correctness_proxy_parentless_node_scores_against_goal() {
    let goal = "implement authentication system";
    let relevant = "design JWT token validation with expiry";
    let irrelevant = "paint the walls blue in the office";
    
    let r = compute_correctness_proxy(relevant, &[], goal);
    let ir = compute_correctness_proxy(irrelevant, &[], goal);
    assert!(r > ir, "relevant: {r:.3}, irrelevant: {ir:.3}");
}

#[test]
fn evidence_quality_is_higher_for_cited_claims() {
    let bare = "This approach is probably better for performance";
    let cited = "BenchmarkX shows 42% throughput improvement (see arxiv:2305.20050)";
    
    let bare_eq = compute_evidence_quality(bare);
    let cited_eq = compute_evidence_quality(cited);
    assert!(cited_eq > bare_eq, "cited: {cited_eq:.3}, bare: {bare_eq:.3}");
}

#[test]
fn novelty_decreases_for_duplicate_nodes_in_same_batch() {
    // Two near-identical nodes scored together must not both claim high novelty
    let content_a = "We should increase the thread pool size to handle concurrent requests";
    let content_b = "We need to increase thread pool size to manage concurrent requests";
    
    let pool_a: Vec<&str> = vec![content_b];  // content_b is a peer of content_a
    let pool_b: Vec<&str> = vec![content_a];  // content_a is a peer of content_b
    
    let nov_a = compute_novelty(content_a, &pool_a);
    let nov_b = compute_novelty(content_b, &pool_b);
    
    assert!(nov_a < 0.5, "near-duplicate node_a should have low novelty: {nov_a:.3}");
    assert!(nov_b < 0.5, "near-duplicate node_b should have low novelty: {nov_b:.3}");
}

#[test]
fn novelty_is_high_for_truly_different_nodes() {
    let diverse = "Consider rate limiting at the API gateway level using token buckets";
    let peers: Vec<&str> = vec![
        "Database connection pooling is the main bottleneck",
        "Memory usage spikes during garbage collection cycles",
    ];
    let nov = compute_novelty(diverse, &peers);
    assert!(nov > 0.5, "truly different node should be novel: {nov:.3}");
}

#[test]
fn uncertainty_level_is_higher_for_hedged_claims() {
    let confident = "The root cause is definitely the unindexed foreign key column";
    let hedged = "This might possibly be related to the database, but I'm not sure";
    
    let c_unc = compute_uncertainty_level(confident);
    let h_unc = compute_uncertainty_level(hedged);
    assert!(h_unc > c_unc, "hedged: {h_unc:.3}, confident: {c_unc:.3}");
}

#[test]
fn verbosity_penalty_does_not_punish_short_meaningful_nodes() {
    // "rollback migration" is 2 words but a valid terse agent-authored thought
    // tokenize_lower produces ["rollback", "migration"] = 2 tokens > 3 threshold? NO: 2 < 3
    // Per spec: only penalize if token_count < 3. Here = 2 → slight brevity penalty
    // But 5-word version should have LESS penalty
    let terse = "rollback migration first";
    let padded = "it is worth noting that you should probably rollback the migration first";
    
    let t_cost = compute_verbosity_penalty(terse);
    let p_cost = compute_verbosity_penalty(padded);
    // terse should have LOWER penalty than heavily padded version
    assert!(t_cost < p_cost, "terse: {t_cost:.3}, padded: {p_cost:.3}");
}

#[test]
fn empty_content_gets_degenerate_scores() {
    // Empty string should produce near-zero scores (not inflated by floors)
    let cp = compute_correctness_proxy("", &[], "any goal");
    let eq = compute_evidence_quality("");
    let nov = compute_novelty("", &["some peer content"]);
    
    assert!(cp <= 0.20, "empty correctness_proxy should be near-zero: {cp:.3}");
    assert!(eq <= 0.15, "empty evidence_quality should be near-zero: {eq:.3}");
    assert!(nov <= 0.15, "empty novelty should be near-zero: {nov:.3}");
}
```

#### Test Group B: `score()` Integration

```rust
#[test]
fn score_produces_differentiated_results_for_semantically_different_nodes() {
    let mut store = DeliberationStore::new(64);
    let session = store.start(StartDeliberationInput {
        session_id: None,
        mode: Some(ReasoningMode::Reasonkit),
        goal: "Optimize a slow Postgres query".to_string(),
        constraints: None, profile: None, limits: None, verification_policy: None,
    });
    
    // Add a relevant node and an irrelevant node
    let relevant = store.add_thought_node(AddThoughtNodeInput {
        deliberation_id: session.deliberation_id.clone(),
        content: "Add composite index on (user_id, created_at) to speed the common query".to_string(),
        parent_node_id: None, confidence: None, tags: None, edge_kind: None,
        edge_note: None, add_to_frontier: Some(true),
    }).expect("add_thought_node").node_id;
    
    let irrelevant = store.add_thought_node(AddThoughtNodeInput {
        deliberation_id: session.deliberation_id.clone(),
        content: "Painting office walls improves employee mood and creativity".to_string(),
        parent_node_id: None, confidence: None, tags: None, edge_kind: None,
        edge_note: None, add_to_frontier: Some(true),
    }).expect("add_thought_node").node_id;
    
    let scored = store.score(ScoreThoughtsInput {
        deliberation_id: session.deliberation_id.clone(),
        node_ids: vec![relevant.clone(), irrelevant.clone()],
        weights: None,
    }).expect("score");
    
    let rel_score = scored.scores.iter().find(|s| s.node_id == relevant).unwrap().total;
    let irr_score = scored.scores.iter().find(|s| s.node_id == irrelevant).unwrap().total;
    
    assert!(rel_score > irr_score,
        "relevant node (index suggestion) should outscore irrelevant (office painting): {rel_score:.3} vs {irr_score:.3}");
    assert_eq!(scored.ranked_node_ids[0], relevant, "relevant node should rank first");
}

#[test]
fn session_weights_are_used_when_no_per_call_weights_given() {
    let mut store = DeliberationStore::new(64);
    let session = store.start(StartDeliberationInput {
        goal: "creative brainstorm".to_string(), ..Default::default()
    });
    
    // Set creative rubric (novelty-heavy)
    store.set_rubric(SetScoringRubricInput {
        deliberation_id: session.deliberation_id.clone(),
        preset: Some("creative".to_string()),
        ..Default::default()
    }).expect("set_rubric");
    
    let session_state = store.get(&session.deliberation_id).expect("get");
    let weights = session_state.session_weights.clone().expect("session_weights set");
    assert!(weights.novelty > 0.40, "creative preset should have high novelty weight: {}", weights.novelty);
}

#[test]
fn set_rubric_reset_clears_session_weights() {
    let mut store = DeliberationStore::new(64);
    let session = store.start(StartDeliberationInput {
        goal: "test".to_string(), ..Default::default()
    });
    
    store.set_rubric(SetScoringRubricInput {
        deliberation_id: session.deliberation_id.clone(),
        preset: Some("creative".to_string()),
        ..Default::default()
    }).expect("set creative");
    
    let result = store.set_rubric(SetScoringRubricInput {
        deliberation_id: session.deliberation_id.clone(),
        reset: Some(true),
        ..Default::default()
    }).expect("reset");
    
    assert!(result.reset);
    let session_state = store.get(&session.deliberation_id).expect("get");
    assert!(session_state.session_weights.is_none(), "reset should clear session_weights");
}

#[test]
fn heuristic_tag_preserved_in_new_score_output() {
    // Ensures existing test at line 5685 still passes after migration
    let mut store = DeliberationStore::new(64);
    let session = store.start(StartDeliberationInput {
        goal: "test tag preservation".to_string(), ..Default::default()
    });
    
    let node = store.add_thought_node(AddThoughtNodeInput {
        deliberation_id: session.deliberation_id.clone(),
        content: "Some test content for scoring".to_string(),
        ..Default::default()
    }).expect("add");
    
    let scored = store.score(ScoreThoughtsInput {
        deliberation_id: session.deliberation_id.clone(),
        node_ids: vec![node.node_id],
        weights: None,
    }).expect("score");
    
    assert!(scored.scores.iter().all(|s| s.rationale_tags.contains(&"heuristic".to_string())),
        "heuristic tag must be preserved for backward compat");
}
```

---

## Implementation Steps (Ordered)

1. **Add helper functions** `tokenize_lower()` and `jaccard_sim()` after the existing `canonical_token()` helper
2. **Add 5 scoring functions** `compute_correctness_proxy()`, `compute_evidence_quality()`, `compute_novelty()`, `compute_uncertainty_level()`, `compute_verbosity_penalty()` after the helpers
3. **Add `session_weights: Option<ScoreWeights>`** field to `DeliberationSession` struct
4. **Add `Default` derive/impl** for `StartDeliberationInput` if not present (needed for test brevity; check first)
5. **Refactor `score()` method** in `DeliberationStore` with the three-pass approach described above
6. **Add `SetScoringRubricInput` and `SetScoringRubricResult` structs** near the other scoring structs
7. **Add `set_rubric()` method** to `DeliberationStore`
8. **Add `set_scoring_rubric` tool handler** to `ThinkServer` `#[tool_router]` impl
9. **Add `weights_to_public()` helper** function
10. **Update `score_weights_from_text()`** to also handle new semantic aliases ("coherence", "certainty", "conciseness")
11. **Add all new unit tests** from Test Plan above
12. **Run all quality gates:** `cargo build`, `cargo clippy -- -D warnings`, `cargo fmt`, `cargo test --all-features`
13. **Verify differentiation:** score two clearly different nodes (relevant vs. irrelevant to goal) and assert ordered output

---

## Success Criteria

| Criterion | Verification Method |
|-----------|---------------------|
| Zero `% 37`, `% 23`, `% 19`, `% 17`, `% 29` patterns in score path | `grep -c "% 37\|% 23\|% 19\|% 17\|% 29" src/main.rs` → 0 |
| Semantically different nodes receive differentiated scores | Unit test: index suggestion vs. office painting on Postgres goal |
| Duplicate nodes in same batch receive low novelty | Unit test: two near-identical paraphrases |
| Multi-parent merge nodes score correctly | Unit test: synthesis node with 2 parents |
| `set_scoring_rubric` tool registers in MCP manifest | Integration: `list_tools` includes "set_scoring_rubric" |
| Session rubric persists across multiple score calls | Unit test: set creative preset → score → verify creative weights used |
| Reset clears session rubric to defaults | Unit test: set → reset → verify `session_weights == None` |
| `"heuristic"` tag preserved in output | Unit test + existing test at line 5685 |
| Old state.json without `session_weights` loads cleanly | Backward compat deserialization test |
| All 13 existing tests still pass | `cargo test --all-features` |

---

## Risk Register

| Risk | Likelihood | Impact | Mitigation |
|------|-----------|--------|------------|
| Borrow checker conflict in two-pass | Low | High | All pass-1 data is owned (HashMap of cloned Strings); no borrows escape |
| Tests rely on specific score VALUES | Low | Medium | Existing tests check tags/provenance, not numeric score values |
| `score_weights_from_text` text parse changes results | Low | Low | Existing aliases preserved; new aliases additive only |
| Short valid thoughts penalized by verbosity heuristic | Low | Low | `tokenize_lower` threshold is 3 meaningful tokens (not raw words) |
| Evidence quality gamed by number spam | Medium | Medium | Quantity signal capped at 0.30 and normalized by word count |
| Different LLM styles (terse vs. verbose) affect scores | Medium | Medium | Expose `effective_weights` in `set_scoring_rubric` result; agents can adapt rubric |
| State file schema change breaks old servers | None | High | `Option<ScoreWeights>` is backward-compatible; old JSON omits the field → `None` |

---

## Future Upgrade Path (T1-1A Integration)

Once `ModelBackedProvider` is wired (T1-1A), the `ScoringEngine::LlmBacked` path replaces heuristic proxies with:
- `correctness_proxy` → LLM-rated logical entailment score [0,1]  
- `evidence_quality` → LLM-rated verifiability of claims
- `novelty` → Vector cosine distance (if embedding API available)
- `risk` → LLM-rated confidence calibration
- `cost` → LLM-rated information density vs. verbosity

The `session_weights` mechanism, `normalize()`, and composite formula remain **identical**. Only the per-dimension computation changes. This means T1-1B is the complete foundation that T1-1A plugs into — no rework required.
