# T3-3B: Adversarial Deliberation — Built-In Red Team / Devil's Advocate

**Tier:** 3 — Meta-Intelligence Layer  
**Priority:** P4  
**Status:** TODO  
**Effort:** High (3–4 days)  
**Depends on:** T1-1A (add_thought_node), T1-1B (ScoringRubric), T5-5A (ContradictsFatally edge)

---

## Problem Statement

All current deliberation in ReasonKit is **constructive**: branches build on each other, `supports` edges reinforce positive arguments, and `consensus_answer` synthesizes agreement. There is no structural mechanism that forces the system to seriously engage with the **strongest version of opposing arguments** before finalizing a conclusion.

This is a well-known epistemic failure mode: echo chambers, premature consensus, and unexamined assumptions all emerge when reasoning only ever builds rather than challenges. ReasonKit needs a systematic adversarial layer.

---

## Academic Research

### Dialectical Thinking (Hegel's Dialectic)
- Thesis → Antithesis → Synthesis
- The antithesis must be the *strongest possible opposition*, not a strawman
- **Application:** The adversarial session generates true antitheses

### Steel-Manning (Rationalist practice)
- Before accepting any conclusion, articulate the strongest possible version of the opposing view
- Only if the strongest counter-argument can be answered does the conclusion hold
- **Application:** `steelman_threshold` ensures adversarial nodes are substantive, not trivial

### Adversarial Collaboration (Kahneman & Mlodinow, 2016)
- Two parties with opposing views work together to design experiments that could settle the disagreement
- Forces both sides to agree on what evidence would change their mind
- **Application:** `unresolved_challenges` in `AdversarialSession` are exactly these disagreement points

### Constitutional AI Red-Teaming (Anthropic, 2022)
- arXiv:2212.08073 — Red-teaming AI systems by having a model generate adversarial prompts
- **Application:** Adversarial session inverts the scoring function to reward challenge-generation

### Actively Open-Minded Thinking (Stanovich, 1999)
- AOT explicitly requires considering evidence that could *disconfirm* current beliefs
- Not naturally done by greedy constructive reasoning — must be forced structurally

---

## Core Architecture: Mirror Sessions

The adversarial mode creates a **shadow session** that mirrors the main session but inverts all incentives:

```
Main Session (constructive)          Shadow Session (adversarial)
────────────────────────────        ──────────────────────────────
Goal: Find best answer               Goal: Defeat the main answer
Rewards: high score, coherent        Rewards: novelty of attack, strength of contradiction
Edges: supports, depends_on          Edges: conflicts, ContradictsFatally
Pruning: keeps best-supported        Pruning: keeps strongest challenges
Scoring: quality of evidence         Scoring: severity of identified flaw
```

Every positive claim in the main session gets a corresponding challenge in the shadow session.

---

## Technical Specification

### `AdversarialSession` Struct

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdversarialSession {
    pub main_session_id: String,
    pub shadow_session_id: String,

    /// Minimum composite score for an adversarial node to be "taken seriously"
    pub steelman_threshold: f64,     // default: 0.6 (high bar for challenges)

    /// Unresolved challenges: adversarial nodes that main session hasn't responded to
    pub unresolved_challenges: Vec<Challenge>,

    /// Challenges that main session has successfully addressed
    pub resolved_challenges: Vec<ResolvedChallenge>,

    /// Whether to block consensus_answer while unresolved_challenges exist
    pub block_on_unresolved: bool,   // default: false (warn, not block)

    /// Status
    pub status: AdversarialStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Challenge {
    pub challenge_id: String,
    pub adversarial_node_id: String,
    pub main_node_id: String,         // Which main session node is challenged
    pub challenge_type: ChallengeType,
    pub challenge_content: String,
    pub strength_score: f64,          // How strong is this challenge? [0,1]
    pub status: ChallengeStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ChallengeType {
    LogicalContradiction,    // The argument contains a logical error
    CounterExample,          // Here is a specific case where the claim fails
    MissingEvidence,         // The claim requires evidence that isn't provided
    AlternativeExplanation,  // Here is a simpler/better explanation
    ScopeChallenge,          // The claim only works in a limited scope
    AssumptionChallenge,     // The claim rests on an unstated assumption
    PracticalObstacle,       // The proposed solution faces a practical blocker
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ChallengeStatus {
    Open,           // Not yet responded to
    ResponsePending, // Main session is working on a response
    Resolved,       // Main session has addressed this challenge
    Accepted,       // Main session concedes the point
    Dismissed,      // Challenge is invalid or trivial (with rationale)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedChallenge {
    pub challenge: Challenge,
    pub resolution_node_id: String,
    pub resolution_type: ResolutionType,
    pub resolution_content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ResolutionType {
    Rebutted,           // Challenge defeated with counter-evidence
    Acknowledged,       // Challenge valid; conclusion updated to address it
    ScopeNarrowed,      // Conclusion now applies to narrower scope
    Conceded,           // Main session concedes; conclusion revised
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AdversarialStatus {
    Inactive,
    Active,
    PausedAwaitingResponses,
    Complete { final_verdict: AdversarialVerdict },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AdversarialVerdict {
    MainSessionPrevails,          // Main argument survived all challenges
    MainSessionPrevailsWithCaveats { caveats: Vec<String> },
    Inconclusive,                 // Some challenges unresolved
    MainSessionFailed { reasons: Vec<String> },
}
```

---

## New Tools

### `start_adversarial_mode`

```json
{
  "name": "start_adversarial_mode",
  "description": "Activate adversarial deliberation mode for the current session. Creates a shadow session that systematically challenges every claim in the main reasoning session. The shadow session uses inverted scoring: it rewards strength of attack, not quality of construction.",
  "parameters": {
    "deliberation_id": "string",
    "steelman_threshold": "number? — Minimum quality bar for challenges (default: 0.6)",
    "block_on_unresolved": "boolean? — Block consensus_answer if unresolved challenges exist (default: false)",
    "auto_generate_challenges": "boolean? — Auto-create challenge nodes for all main session nodes (default: true)"
  }
}
```

### `submit_challenge`

```json
{
  "name": "submit_challenge",
  "description": "Add a challenge to a specific claim or node in the main session. The challenge will be added to unresolved_challenges until the main session responds. This is the primary tool for adversarial reasoning — challenge claims before accepting them.",
  "parameters": {
    "deliberation_id": "string",
    "target_node_id": "string — Main session node being challenged",
    "challenge_type": "string — 'logical_contradiction' | 'counter_example' | 'missing_evidence' | 'alternative_explanation' | 'scope_challenge' | 'assumption_challenge' | 'practical_obstacle'",
    "challenge_content": "string — The specific challenge argument (must be a steelman)",
    "strength_score": "number? — Your assessment of this challenge's strength [0,1]"
  }
}
```

### `respond_to_challenge`

```json
{
  "name": "respond_to_challenge",
  "description": "Submit a response from the main session to an open adversarial challenge. Moves the challenge from 'open' to 'resolved' status. Responses can rebut the challenge, acknowledge it and update the conclusion, or concede the point.",
  "parameters": {
    "deliberation_id": "string",
    "challenge_id": "string",
    "resolution_type": "string — 'rebutted' | 'acknowledged' | 'scope_narrowed' | 'conceded'",
    "response_content": "string — The main session's response to the challenge"
  }
}
```

### `get_adversarial_status`

```json
{
  "name": "get_adversarial_status",
  "description": "Get the current status of the adversarial deliberation: all open challenges, resolved challenges, and overall adversarial verdict.",
  "parameters": {
    "deliberation_id": "string"
  }
}
```

---

## Inverted Scoring for Shadow Session

The shadow session uses a modified scoring rubric:

```rust
impl ScoringRubric {
    pub fn adversarial() -> Self {
        Self {
            // In adversarial mode: novelty = finding NEW attack angles (high weight)
            novelty_weight: 0.45,
            // Logical coherence still matters (attacks must be valid)
            logical_coherence_weight: 0.30,
            // Actionability = "does this challenge block the main argument?" 
            actionability_weight: 0.20,
            // Evidence density = specific counter-examples matter
            evidence_density_weight: 0.05,
            // No prune threshold reduction — we want all attacks surfaced
            prune_threshold: 0.3,
            ..Default::default()
        }
    }
}
```

---

## Auto-Challenge Generation Template

When `auto_generate_challenges = true`, the server creates template challenges for each main node:

For each main session node with score > 0.5, create challenge templates:

```
Challenge template for node "{node_content}":

1. [LogicalContradiction] Does this argument assume its conclusion? What is the unstated premise?
2. [CounterExample] Describe a specific case where this claim would fail.
3. [AlternativeExplanation] What simpler explanation could account for the same observations?
4. [AssumptionChallenge] What must be true for this claim to hold? Are those conditions verified?
```

Agent fills in the content; server creates the Challenge structs.

---

## Adversarial Verdict Logic

```rust
fn compute_adversarial_verdict(session: &AdversarialSession) -> AdversarialVerdict {
    let open_high_strength: Vec<&Challenge> = session.unresolved_challenges.iter()
        .filter(|c| c.strength_score >= session.steelman_threshold)
        .collect();

    let conceded_count = session.resolved_challenges.iter()
        .filter(|r| matches!(r.resolution_type, ResolutionType::Conceded))
        .count();

    if open_high_strength.is_empty() && conceded_count == 0 {
        AdversarialVerdict::MainSessionPrevails
    } else if open_high_strength.is_empty() && conceded_count > 0 {
        let caveats = session.resolved_challenges.iter()
            .filter(|r| matches!(r.resolution_type, ResolutionType::Conceded | ResolutionType::Acknowledged))
            .map(|r| r.resolution_content.clone())
            .collect();
        AdversarialVerdict::MainSessionPrevailsWithCaveats { caveats }
    } else if open_high_strength.len() >= 3 || conceded_count >= 2 {
        AdversarialVerdict::MainSessionFailed {
            reasons: open_high_strength.iter().map(|c| c.challenge_content.clone()).collect()
        }
    } else {
        AdversarialVerdict::Inconclusive
    }
}
```

---

## Prompt: `adversarial-deliberation-pack`

```
ADVERSARIAL DELIBERATION GUIDE: Steel-Manning and Red Teaming

You are operating in adversarial deliberation mode.
Your role alternates between:
  MAIN SESSION: Build the strongest case for your hypothesis
  SHADOW SESSION: Attack the main case as forcefully as possible (steel-man the opposition)

STEEL-MANNING RULES:
1. Never attack a strawman — attack the strongest version of the opposing argument
2. A challenge must be specific — "this might be wrong" is not a challenge
3. Counter-examples must be concrete
4. Missing evidence claims must specify exactly what evidence would be needed

RESOLUTION PROTOCOL:
- For each open challenge, the main session must:
  a) Rebut it with evidence
  b) Acknowledge and narrow the scope of the claim
  c) Concede if the challenge is valid

A conclusion is robust only when it survives all steelmanned challenges.
```

---

## Success Criteria

- [ ] `start_adversarial_mode` creates shadow session linked to main session
- [ ] `submit_challenge` adds challenges with proper `ChallengeType` and `strength_score`
- [ ] `respond_to_challenge` moves challenges from Open to Resolved
- [ ] `AdversarialVerdict` computed correctly from challenge resolution status
- [ ] `block_on_unresolved` mode prevents `consensus_answer` when active
- [ ] `get_adversarial_status` returns full challenge inventory
- [ ] `adversarial-deliberation-pack` prompt accessible
- [ ] `export_reasoning_audit` includes adversarial challenge/resolution history

---

## References

- Dialectical method: Hegel, 1807 — "Phenomenology of Spirit"
- Steel-manning: rationalist community practice, LessWrong.com
- Adversarial Collaboration: Kahneman et al., 2016 — "A Proposal for Adversarial Collaboration"
- Constitutional AI red-teaming: arXiv:2212.08073
- Active Open-Minded Thinking: Stanovich, 1999 — "Who is Rational?"
