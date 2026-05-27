# T5-5A: New Edge Types for Richer Reasoning Relationships

**Tier:** 5 — Graph Topology Enhancement  
**Priority:** P3  
**Status:** TODO  
**Effort:** Low (1 day) — data structure additions, no algorithmic complexity  
**Depends on:** None (pure data model extension)

---

## Problem Statement

The current DAG has only 3 edge types: `supports`, `conflicts`, and `depends_on`. This is severely limited:

- How do you express "Node A makes Node B unnecessary"? (Subsumption)
- How do you express "Node A is an analogy that illuminates Node B"? (Analogy)
- How do you express "Node A directly contradicts Node B's fundamental premise"? (Fatal contradiction, stronger than mere conflict)
- How do you express "Node A must happen before Node B in time"? (Temporal ordering)
- How do you express "Node A is an unverified claim that needs grounding"? (Grounding requirement)

Without these edge types, the DAG cannot accurately represent the rich semantic structure of real arguments. Multiple semantically different relationships all collapse to `supports` or `conflicts`, losing information.

---

## Academic Research

### Argument Dependency Graphs (Dung, 1995)
- "On the Acceptability of Arguments and Its Fundamental Role in Nonmonotonic Reasoning" (Artificial Intelligence, 77(2), 321-357)
- Abstract argumentation: attacks and supports between abstract arguments
- Defeat semantics: an argument is defeated if attacked by a non-defeated argument
- **Application:** `ContradictsFatally` implements defeat semantics (one fatal contradiction defeats the node)

### Toulmin Argument Structure (Toulmin, 1958)
- "The Uses of Argument" — 6 components: Claim, Data, Warrant, Backing, Qualifier, Rebuttal
- **Warrant** (C because D, via W) is what `AnalogousTo` represents: "By analogy with X..."
- **Backing** is `supports` with explicit evidence
- **Rebuttal** condition is `ContradictsFatally`

### Formal Ontologies and Relation Types
- OWL/RDF: `subClassOf` (subsumption), `sameAs`, `analogousTo`, etc.
- Software engineering: `implements`, `extends`, `uses`, `precedes`
- **Application:** Structured edge types enable richer semantic queries

### Temporal Reasoning (Allen, 1983)
- "Maintaining Knowledge about Temporal Intervals" (CACM, 26(11), 832-843)
- 13 temporal relations between intervals (before, after, overlaps, contains, etc.)
- **Application:** `TemporallyPrecedes` is the most practically useful single temporal relation

---

## New Edge Types

Extending the `EdgeType` enum:

```rust
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum EdgeType {
    // ── EXISTING ──────────────────────────────────────────────────────
    Supports,        // Node A provides evidence/argument for Node B
    Conflicts,       // Node A partially contradicts Node B (both may coexist)
    DependsOn,       // Node B logically requires Node A to be true

    // ── NEW ───────────────────────────────────────────────────────────

    /// Node A makes Node B unnecessary or redundant.
    /// A subsumes B when A's claim is stronger/more general and covers B's territory.
    /// Semantics: if A is true, B adds nothing new.
    /// Use case: "We have a complete microservices solution (A) — no need for 
    ///           the intermediate partial solution (B)"
    Subsumes,

    /// Node A is an analogy or structural parallel to Node B.
    /// Does not provide logical support, but illuminates B through similarity.
    /// Semantics: A helps understand B; "like A, B also..."
    /// Use case: "Refactoring a codebase (B) is like renovating a building (A) —
    ///           you can't move the load-bearing walls without replacing them"
    AnalogousTo,

    /// Node A directly and fatally contradicts Node B's foundational premise.
    /// Stronger than Conflicts: if A is true, B CANNOT be true.
    /// Semantics: strict logical incompatibility (¬A ∨ ¬B)
    /// Use case: "This system processes at most 1000 req/s (A) —
    ///           this contradicts our requirement for 10,000 req/s (B)"
    ContradictsFatally,

    /// Node A must be completed/established before Node B can be pursued.
    /// Semantics: temporal ordering, not logical dependency.
    /// (DependsOn means B logically requires A; TemporallyPrecedes means A comes first in time)
    /// Use case: "Complete auth system (A) before implementing protected routes (B)"
    TemporallyPrecedes,

    /// Node B requires Node A to be externally verified/grounded before use.
    /// Marks an assumption chain that depends on unverified external data.
    /// Semantics: B's confidence is limited by A's grounding status.
    /// Use case: "This performance claim (B) requires grounding in actual benchmarks (A)"
    RequiresGrounding,

    /// Node A provides context or background that makes Node B interpretable.
    /// Weaker than DependsOn: B can exist without A, but A makes B clearer.
    /// Use case: "This market analysis (A) contextualizes the product decision (B)"
    Contextualizes,

    /// Node A is an instance or specific example of the general claim in Node B.
    /// Used for evidence: specific → general.
    /// Use case: "Our deployment took 45 mins (A) exemplifies slow deployments (B)"
    Exemplifies,
}
```

---

## Semantic Weight Table

Different edge types carry different semantic weight for confidence propagation (T4-4A):

| Edge Type | Propagation Effect | Direction | Strength |
|-----------|-------------------|-----------|----------|
| `Supports` | Positive boost | upstream → downstream | Soft (+0.10 to +0.20) |
| `Conflicts` | Negative dampening | upstream → downstream | Soft (-0.10 to -0.20) |
| `DependsOn` | Hard ceiling | upstream → downstream | Hard (downstream ≤ upstream) |
| `Subsumes` | Marks target as lower priority | upstream devalues downstream | Soft (-0.15 to subsumed node) |
| `AnalogousTo` | Weak positive (illumination) | bidirectional | Soft (+0.05) |
| `ContradictsFatally` | Strong negative (near-defeat) | upstream → downstream | Strong (-0.40) |
| `TemporallyPrecedes` | Ordering signal (no confidence change) | — | None |
| `RequiresGrounding` | Ceiling tied to grounding node | upstream limits downstream | Hard (downstream ≤ grounding.confidence) |
| `Contextualizes` | Weak positive (clarity) | upstream → downstream | Soft (+0.05) |
| `Exemplifies` | Positive evidence boost | upstream → downstream | Soft (+0.15) |

---

## Edge Metadata Extension

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThoughtEdge {
    pub from: String,
    pub to: String,
    pub edge_type: EdgeType,

    // ── EXISTING ──
    pub weight: f64,    // [0, 1]
    pub label: Option<String>,

    // ── NEW ──────
    /// Free-text rationale explaining why this edge exists.
    /// Required for ContradictsFatally and RequiresGrounding.
    pub rationale: Option<String>,

    /// For AnalogousTo: how precise is the analogy? [0, 1]
    /// 1.0 = structurally isomorphic; 0.1 = loose metaphor
    pub analogy_precision: Option<f64>,

    /// For TemporallyPrecedes: is the ordering hard (cannot proceed without) 
    /// or soft (strongly recommended)?
    pub temporal_hard: Option<bool>,

    /// Who created this edge?
    pub created_by: EdgeCreator,

    /// ISO 8601 timestamp
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EdgeCreator {
    Agent,                // Created by the reasoning AI agent
    System,               // Auto-created by the MCP server
    Adversarial,          // Created during adversarial session (T3-3B)
}
```

---

## Tool Extension: `link_thoughts`

Update `link_thoughts` to support all new edge types with proper validation:

```json
{
  "name": "link_thoughts",
  "description": "Create a typed edge between two reasoning nodes. The edge type determines the semantic relationship and how confidence propagates between them.\n\nEdge type semantics:\n- supports: Node A provides evidence for Node B\n- conflicts: Node A partially contradicts Node B (both can coexist)\n- depends_on: Node B logically requires Node A (hard dependency)\n- subsumes: Node A makes Node B redundant\n- analogous_to: Node A illuminates Node B through structural similarity\n- contradicts_fatally: Node A directly defeats Node B (logical incompatibility)\n- temporally_precedes: Node A must be done before Node B\n- requires_grounding: Node B needs Node A to be externally verified first\n- contextualizes: Node A provides background that makes Node B interpretable\n- exemplifies: Node A is a specific instance that supports general claim Node B",
  "parameters": {
    "deliberation_id": "string",
    "from_node_id": "string",
    "to_node_id": "string",
    "edge_type": "string — one of: supports | conflicts | depends_on | subsumes | analogous_to | contradicts_fatally | temporally_precedes | requires_grounding | contextualizes | exemplifies",
    "weight": "number? — Strength of relationship [0,1] (default: 0.7)",
    "rationale": "string? — Why this relationship exists (required for contradicts_fatally and requires_grounding)",
    "analogy_precision": "number? — How precise is this analogy [0,1] (only for analogous_to)",
    "temporal_hard": "boolean? — Is temporal ordering mandatory? (only for temporally_precedes)"
  }
}
```

---

## Validation Rules

| Edge Type | Required Fields | Validation |
|-----------|----------------|------------|
| `ContradictsFatally` | `rationale` | Must explain the logical incompatibility |
| `RequiresGrounding` | `rationale` | Must specify what grounding is needed |
| `AnalogousTo` | `analogy_precision` recommended | Warn if precision not specified |
| `TemporallyPrecedes` | — | Warn if creates cycles with other temporal edges |
| All edges | `from` ≠ `to` | No self-loops |
| `DependsOn`, `TemporallyPrecedes` | — | Check for circular dependencies |

---

## Success Criteria

- [ ] All 7 new edge types added to `EdgeType` enum
- [ ] `EdgeCreator` and metadata fields added to `ThoughtEdge`
- [ ] `link_thoughts` tool updated to accept all new types
- [ ] `rationale` required for `ContradictsFatally` and `RequiresGrounding`
- [ ] Circular dependency check for `DependsOn` and `TemporallyPrecedes`
- [ ] T4-4A propagation uses semantic weight table for edge-type-specific adjustments
- [ ] `export_reasoning_audit` displays edge types with labels
- [ ] `prune_thoughts` treats `Subsumes` target as lower priority

---

## References

- Dung, 1995 — "On the Acceptability of Arguments" (Artificial Intelligence 77(2), 321-357)
- Toulmin, 1958 — "The Uses of Argument" (Cambridge University Press)
- Allen, 1983 — "Maintaining Knowledge about Temporal Intervals" (CACM 26(11), 832-843)
- Besnard & Hunter, 2008 — "Elements of Argumentation" (MIT Press)
