# T3-3C: Socratic Questioning Engine

**Tier:** 3 — Meta-Intelligence Layer  
**Priority:** P4  
**Status:** TODO  
**Effort:** Low–Medium (1–2 days)  
**Depends on:** T1-1A (add_thought_node for question nodes)

---

## Problem Statement

Nodes in the current deliberation graph are accepted uncritically. An agent adds a node, it gets scored, it may get pruned — but **no systematic interrogation happens**. No process asks: "What do you mean by this? What are you assuming? What would falsify this?"

The Socratic method is the oldest and most battle-tested tool for exposing weak reasoning. By asking structured, probing questions about any claim, it forces precision, surfaces hidden assumptions, and reveals when an argument is less solid than it appears.

---

## Academic Research

### The Socratic Method (Plato, ~380 BCE)
- Elenchus: cross-examination to expose contradictions in beliefs
- Works by asking for clarification, probing assumptions, following implications
- The 6-question taxonomy used here is from Paul & Elder's Critical Thinking Framework

### Critical Thinking Framework (Paul & Elder, 2006)
- **Book:** "Critical Thinking: Tools for Taking Charge of Your Learning and Your Life"
- Defines 6 Socratic question categories used in education and debate:
  1. Clarifying — "What do you mean by...?"
  2. Probing assumptions — "What are you assuming when you say...?"
  3. Probing evidence — "What evidence supports...?"
  4. Alternative perspectives — "What would someone who disagrees say?"
  5. Probing implications — "If that's true, what follows?"
  6. Meta-questioning — "Why is this question important?"

### Epistemic Scaffolding (Vygotsky, Zone of Proximal Development)
- Questions scaffold reasoning to a higher level
- Asking "why?" repeatedly reveals the depth (or shallowness) of a belief
- **Application:** `generate_socratic_questions` reveals depth of reasoning tree

---

## Core Concept: Question Nodes

Add a special node type for Socratic questions:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum QuestionCategory {
    Clarifying,              // What do you mean by X?
    ProbingAssumptions,      // What are you assuming?
    ProbingEvidence,         // What evidence supports this?
    AlternativePerspectives, // What would an opponent say?
    ProbingImplications,     // What follows if this is true?
    MetaQuestioning,         // Why does this question matter?
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SocraticQuestion {
    pub question_id: String,
    pub node_id: String,          // Which node is being interrogated
    pub category: QuestionCategory,
    pub question_text: String,
    pub answer_node_id: Option<String>,  // Populated when answered
    pub requires_answer_before_advance: bool,  // Blocks node status advancement
    pub created_at: String,
}
```

Add `socratic_questions: Vec<SocraticQuestion>` to `DeliberationSession`.

---

## Question Generation Templates

For each of the 6 categories, generate targeted questions from node content:

```rust
fn generate_questions_for_node(
    node: &DeliberationNode,
    categories: &[QuestionCategory],
) -> Vec<SocraticQuestion> {
    categories.iter().map(|cat| {
        let question_text = match cat {
            QuestionCategory::Clarifying => {
                // Extract first noun phrase from content as target
                let target = extract_key_term(&node.content);
                format!("What exactly do you mean by '{}'? How would you define it precisely?", target)
            },
            QuestionCategory::ProbingAssumptions => {
                format!("What assumptions are you making in: '{}'? \
                         Are those assumptions justified and stated explicitly?",
                        truncate(&node.content, 100))
            },
            QuestionCategory::ProbingEvidence => {
                format!("What specific evidence supports: '{}'? \
                         Is this evidence primary (direct) or secondary (reported)?",
                        truncate(&node.content, 100))
            },
            QuestionCategory::AlternativePerspectives => {
                format!("What would someone who strongly disagrees with '{}' say? \
                         What is the strongest counter-argument?",
                        truncate(&node.content, 100))
            },
            QuestionCategory::ProbingImplications => {
                format!("If '{}' is true, what are the most important consequences? \
                         Does this lead anywhere problematic?",
                        truncate(&node.content, 100))
            },
            QuestionCategory::MetaQuestioning => {
                format!("Why is addressing '{}' important to the overall problem? \
                         What changes if this is answered differently?",
                        truncate(&node.content, 100))
            },
        };
        SocraticQuestion {
            question_id: new_id(),
            node_id: node.node_id.clone(),
            category: cat.clone(),
            question_text,
            answer_node_id: None,
            requires_answer_before_advance: matches!(cat,
                QuestionCategory::ProbingAssumptions | QuestionCategory::ProbingEvidence),
            created_at: now_iso8601(),
        }
    }).collect()
}
```

---

## New Tools

### `generate_socratic_questions`

```json
{
  "name": "generate_socratic_questions",
  "description": "Generate structured Socratic questions for a specific reasoning node. Questions probe the node's assumptions, evidence, implications, and clarity. The agent must answer each question (via answer_socratic_question) to demonstrate epistemic rigor before the node can be considered fully validated.",
  "parameters": {
    "deliberation_id": "string",
    "node_id": "string",
    "categories": "array of string? — Which question types to generate. Options: 'clarifying' | 'probing_assumptions' | 'probing_evidence' | 'alternative_perspectives' | 'probing_implications' | 'meta_questioning'. Default: all 6.",
    "require_answers": "boolean? — Whether unanswered questions block node advancement (default: false)"
  }
}
```

### `answer_socratic_question`

```json
{
  "name": "answer_socratic_question",
  "description": "Provide an answer to a Socratic question. The answer is stored as a new reasoning node linked to both the question and the original node being interrogated.",
  "parameters": {
    "deliberation_id": "string",
    "question_id": "string",
    "answer_content": "string — The substantive answer to the question"
  }
}
```

### `get_unanswered_questions`

```json
{
  "name": "get_unanswered_questions",
  "description": "List all Socratic questions that have not yet been answered in this session, grouped by node. Use to audit epistemics before finalizing consensus.",
  "parameters": {
    "deliberation_id": "string",
    "require_answers_only": "boolean? — Only show questions that block advancement (default: false)"
  }
}
```

---

## Integration with DAG

When a Socratic question is generated:
1. A question node is created with `tags: ["socratic_question", "category:{cat}", "status:open"]`
2. A `depends_on` edge points FROM the question TO the interrogated node (question depends on claim existing)
3. When answered, an answer node is created with `tags: ["socratic_answer", "question:{q_id}"]`
4. The answer node has a `refines` edge to the interrogated node (answer refines the original claim)

**Visual structure in DAG:**
```
[Target Node: "Microservices are better for this system"]
      ↑ depends_on
[Question: "What assumptions are you making?"] ← tags: [socratic_question, probing_assumptions]
      ↑ parent
[Answer: "Assumes team > 10 engineers, high deploy frequency, independent scaling needs"]
      ↓ refines (answer refines original claim)
[Target Node: updated understanding]
```

---

## Node Status Extension

Add `socratic_status` to `DeliberationNode`:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SocraticStatus {
    /// No questions generated for this node
    Unexamined,
    /// Questions generated, some unanswered
    PartiallyExamined { open_count: u32, total_count: u32 },
    /// All required questions answered
    FullyExamined,
    /// All questions answered with high-quality answers (score > 0.7)
    Validated,
}
```

This status is visible in `export_reasoning_audit` and factors into `evaluate_reasoning_quality` (T3-3A).

---

## Epistemic Rigor Score

The presence of answered Socratic questions contributes to node quality:

```rust
fn compute_epistemic_rigor_bonus(node: &DeliberationNode, questions: &[SocraticQuestion]) -> f64 {
    let node_questions: Vec<_> = questions.iter()
        .filter(|q| q.node_id == node.node_id)
        .collect();

    if node_questions.is_empty() { return 0.0; }

    let answered = node_questions.iter().filter(|q| q.answer_node_id.is_some()).count();
    let answer_ratio = answered as f64 / node_questions.len() as f64;

    // Bonus: up to 0.15 added to node composite score for fully examined nodes
    answer_ratio * 0.15
}
```

---

## Prompt: `socratic-interrogation-pack`

```
SOCRATIC REASONING GUIDE

For any claim or reasoning node you're uncertain about, apply the 6 Socratic questions:

1. CLARIFYING: "What exactly do I mean by X? Could this be misinterpreted?"
   → Call generate_socratic_questions with category: clarifying

2. ASSUMPTIONS: "What am I taking for granted? Is that assumption justified?"
   → Call generate_socratic_questions with category: probing_assumptions

3. EVIDENCE: "What evidence do I have? Is it direct or indirect? How strong?"
   → Call generate_socratic_questions with category: probing_evidence

4. ALTERNATIVES: "What would a smart opponent say? Am I ignoring a better explanation?"
   → Call generate_socratic_questions with category: alternative_perspectives

5. IMPLICATIONS: "If I'm right, what follows? Any problematic consequences?"
   → Call generate_socratic_questions with category: probing_implications

6. META: "Why does this matter? What changes if the answer is different?"
   → Call generate_socratic_questions with category: meta_questioning

THEN answer each question via answer_socratic_question.
Nodes with answered Socratic questions get an epistemic rigor bonus in scoring.
```

---

## Practical Application

**Best used for:**
- High-stakes nodes that form the core argument of the session
- Nodes that have high scores but low verification
- Root-level assumptions that everything else builds on
- Nodes the agent feels uncertain about

**Not needed for:**
- Purely factual nodes with clear evidence
- Structural/template nodes from expand_thoughts
- Notes and observations (Reflexion's critique nodes)

---

## Success Criteria

- [ ] `generate_socratic_questions` creates question nodes with all 6 category options
- [ ] `answer_socratic_question` creates answer nodes with proper DAG links
- [ ] `get_unanswered_questions` returns grouped open questions
- [ ] `SocraticStatus` populated on nodes with questions
- [ ] Epistemic rigor bonus computed and applied in scoring
- [ ] `socratic-interrogation-pack` prompt accessible
- [ ] Works without any external dependencies (pure structural + template-based)

---

## References

- Plato, ~380 BCE — Socratic dialogues (Meno, Theaetetus, Republic)
- Paul & Elder, 2006 — "Critical Thinking: Tools for Taking Charge of Your Learning and Your Life"
- Vygotsky, 1978 — "Mind in Society: The Development of Higher Psychological Processes"
- Wikipedia: "Socratic questioning" — https://en.wikipedia.org/wiki/Socratic_questioning
