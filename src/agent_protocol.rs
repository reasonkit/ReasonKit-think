//! Agent-native reasoning protocol: orchestration without server-side LLM semantics.
//!
//! The host agent authors thought content; this module supplies structural gates,
//! pipeline stage artifacts, coaching (`NextAction`), ReAct node shapes, MCTS path
//! selection, and cross-session failure memory.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// Minimal node view for protocol logic (decoupled from `main.rs` store types).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct NodeView {
    pub node_id: String,
    pub content: String,
    pub tags: Vec<String>,
    pub parent_ids: Vec<String>,
    pub score: Option<f64>,
    pub branch_id: Option<String>,
    pub node_type: ThoughtNodeType,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, JsonSchema)]
#[serde(tag = "node_type", rename_all = "snake_case")]
pub enum ThoughtNodeType {
    #[default]
    Thought,
    Action {
        tool_name: String,
        #[serde(default)]
        parameters: Value,
        #[serde(default)]
        status: ActionStatus,
    },
    Observation {
        action_node_id: String,
        #[serde(default)]
        result: Value,
    },
    Reflection {
        observation_node_id: String,
        #[serde(default)]
        belief_updates: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    #[default]
    Planned,
    Submitted,
    Complete,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct NextAction {
    pub action: String,
    pub reason: String,
    pub prompt_pack: Option<String>,
    pub blocking: bool,
    pub recommended_tools: Vec<String>,
    pub required_tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct GraphAuthorshipStats {
    pub total_nodes: usize,
    pub agent_authored: usize,
    pub scaffold_nodes: usize,
    pub react_action_nodes: usize,
    pub react_observation_nodes: usize,
    pub frontier_scaffold_only: bool,
    pub authorship_ratio: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExpansionContractItem {
    pub branch_id: String,
    pub scaffold_node_id: String,
    pub hypothesis_template: String,
    pub required_tags: Vec<String>,
    pub prompt_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageGate {
    pub stage: String,
    pub passed: bool,
    pub blockers: Vec<String>,
    pub recommended_tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineStageArtifact {
    pub stage: String,
    pub finding: String,
    pub confidence: f64,
    pub confidence_basis: String,
    pub structured: Value,
    pub gate: StageGate,
    pub agent_tasks: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FailureModeRecord {
    pub pattern_id: String,
    pub description: String,
    pub mode: String,
    pub intervention: String,
    pub occurrence_count: u64,
    pub last_seen_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MctsPathResult {
    pub recommended_path: Vec<String>,
    pub path_score: f64,
    pub iterations_run: usize,
    pub exploration_constant: f64,
}

const SCAFFOLD_TAGS: &[&str] = &[
    "expanded",
    "skeleton",
    "scaffold",
    "heuristic",
    "template",
    "stage:",
    "algorithm-template",
];

pub fn is_agent_authored(node: &NodeView) -> bool {
    node.tags.iter().any(|t| t == "agent-authored")
}

pub fn is_scaffold_node(node: &NodeView) -> bool {
    if is_agent_authored(node) {
        return false;
    }
    if node.tags.iter().any(|t| t == "agent-authored") {
        return false;
    }
    if matches!(
        node.node_type,
        ThoughtNodeType::Action { .. } | ThoughtNodeType::Observation { .. }
    ) {
        return false;
    }
    let lower = node.content.to_lowercase();
    if lower.contains("scaffold") || lower.contains("heuristic branch") {
        return true;
    }
    node.tags.iter().any(|t| {
        SCAFFOLD_TAGS
            .iter()
            .any(|s| t.starts_with(s) || t.contains(s))
    })
}

pub fn graph_authorship_stats(
    nodes: &HashMap<String, NodeView>,
    frontier: &[String],
) -> GraphAuthorshipStats {
    let total = nodes.len();
    let mut agent_authored = 0usize;
    let mut scaffold_nodes = 0usize;
    let mut react_action = 0usize;
    let mut react_observation = 0usize;

    for node in nodes.values() {
        match node.node_type {
            ThoughtNodeType::Action { .. } => react_action += 1,
            ThoughtNodeType::Observation { .. } => react_observation += 1,
            _ => {
                if is_agent_authored(node) {
                    agent_authored += 1;
                } else if is_scaffold_node(node) {
                    scaffold_nodes += 1;
                }
            }
        }
    }

    let frontier_scaffold_only = !frontier.is_empty()
        && frontier.iter().all(|id| {
            nodes
                .get(id)
                .map(|n| is_scaffold_node(n) && !is_agent_authored(n))
                .unwrap_or(true)
        });

    let authorship_ratio = if total == 0 {
        0.0
    } else {
        agent_authored as f64 / total as f64
    };

    GraphAuthorshipStats {
        total_nodes: total,
        agent_authored,
        scaffold_nodes,
        react_action_nodes: react_action,
        react_observation_nodes: react_observation,
        frontier_scaffold_only,
        authorship_ratio,
    }
}

pub fn compute_next_action(
    stats: &GraphAuthorshipStats,
    frontier: &[String],
    unresolved_critical: usize,
    blocking_assumptions: &[String],
    last_tool: Option<&str>,
) -> NextAction {
    if unresolved_critical > 0 {
        return NextAction {
            action: "verify_thoughts".to_string(),
            reason: format!("{unresolved_critical} critical verification claim(s) need evidence"),
            prompt_pack: Some("verification-pack".to_string()),
            blocking: true,
            recommended_tools: vec![
                "verify_thoughts".to_string(),
                "record_assumption".to_string(),
            ],
            required_tags: vec![],
        };
    }
    if !blocking_assumptions.is_empty() {
        return NextAction {
            action: "set_assumption_status".to_string(),
            reason: format!(
                "{} blocking assumption(s) must be resolved",
                blocking_assumptions.len()
            ),
            prompt_pack: Some("verification-pack".to_string()),
            blocking: true,
            recommended_tools: vec![
                "set_assumption_status".to_string(),
                "verify_thoughts".to_string(),
            ],
            required_tags: vec![],
        };
    }
    if stats.frontier_scaffold_only || (stats.scaffold_nodes > 0 && stats.agent_authored == 0) {
        return NextAction {
            action: "add_thought_node".to_string(),
            reason: "Frontier contains only scaffold/template nodes; host agent must author real reasoning"
                .to_string(),
            prompt_pack: Some("tot-planner-guidance".to_string()),
            blocking: true,
            recommended_tools: vec!["add_thought_node".to_string()],
            required_tags: vec!["agent-authored".to_string()],
        };
    }
    if stats.authorship_ratio < 0.35 && stats.scaffold_nodes >= 2 {
        return NextAction {
            action: "add_thought_node".to_string(),
            reason: format!(
                "Low agent authorship ratio ({:.0}%); replace scaffolds with substantive thoughts",
                stats.authorship_ratio * 100.0
            ),
            prompt_pack: Some("hypothesis-rivalry-pack".to_string()),
            blocking: false,
            recommended_tools: vec!["add_thought_node".to_string(), "score_thoughts".to_string()],
            required_tags: vec!["agent-authored".to_string(), "hypothesis".to_string()],
        };
    }
    if frontier.is_empty() {
        return NextAction {
            action: "expand_thoughts".to_string(),
            reason: "Frontier is empty; expand or add nodes before scoring/convergence".to_string(),
            prompt_pack: Some("tot-planner-guidance".to_string()),
            blocking: false,
            recommended_tools: vec![
                "expand_thoughts".to_string(),
                "add_thought_node".to_string(),
            ],
            required_tags: vec![],
        };
    }
    if last_tool == Some("expand_thoughts") {
        return NextAction {
            action: "add_thought_node".to_string(),
            reason: "After expansion, author one node per branch before scoring".to_string(),
            prompt_pack: Some("tot-planner-guidance".to_string()),
            blocking: true,
            recommended_tools: vec!["add_thought_node".to_string(), "score_thoughts".to_string()],
            required_tags: vec!["agent-authored".to_string()],
        };
    }
    NextAction {
        action: "evaluate_reasoning_quality".to_string(),
        reason: "Structural graph is populated; run quality gate before consensus".to_string(),
        prompt_pack: Some("verification-pack".to_string()),
        blocking: false,
        recommended_tools: vec![
            "evaluate_reasoning_quality".to_string(),
            "verify_thoughts".to_string(),
            "converge_reasoning".to_string(),
        ],
        required_tags: vec![],
    }
}

pub fn hypothesis_template(branch_index: usize, parent_snippet: &str) -> String {
    let topic = parent_snippet.chars().take(80).collect::<String>();
    match branch_index % 4 {
        0 => format!(
            "Hypothesis: The primary bottleneck is [component] — because [mechanism]. Test: [observation]. Context: {topic}"
        ),
        1 => format!(
            "Hypothesis: A different approach [Y] solves the goal without violating [constraint]. Falsify if: [counterexample]. Context: {topic}"
        ),
        2 => format!(
            "Hypothesis: The stated problem is a symptom of [root cause]. Evidence needed: [tier-1 source]. Context: {topic}"
        ),
        _ => format!(
            "Hypothesis: Tradeoff between [A] and [B]; recommend [choice] when [condition]. Context: {topic}"
        ),
    }
}

pub fn build_expansion_contract(
    created: &[(String, String, String)],
) -> Vec<ExpansionContractItem> {
    created
        .iter()
        .enumerate()
        .map(|(idx, (node_id, branch_id, parent_content))| ExpansionContractItem {
            branch_id: branch_id.clone(),
            scaffold_node_id: node_id.clone(),
            hypothesis_template: hypothesis_template(idx, parent_content),
            required_tags: vec![
                "agent-authored".to_string(),
                "hypothesis".to_string(),
                branch_id.clone(),
            ],
            prompt_hint: "Call add_thought_node with substantive content; do not treat scaffold text as final reasoning.".to_string(),
        })
        .collect()
}

pub struct PipelineContext<'a> {
    pub goal: &'a str,
    pub constraints: &'a [String],
    pub nodes: &'a HashMap<String, NodeView>,
    #[expect(dead_code)]
    pub frontier: &'a [String],
    pub authorship: &'a GraphAuthorshipStats,
    pub verification_unresolved: usize,
    pub blocking_assumptions: &'a [String],
}

pub fn run_pipeline_stage(stage: &str, ctx: &PipelineContext<'_>) -> PipelineStageArtifact {
    match stage {
        "constraint-mapping" => stage_constraint_mapping(ctx),
        "diverse-thinking" => stage_diverse_thinking(ctx),
        "first-principles" => stage_first_principles(ctx),
        "hypothesis-rivalry" | "hypothesis-generation" => stage_hypothesis_rivalry(ctx),
        "causal-modeling" => stage_causal_modeling(ctx),
        "tradeoff-analysis" => stage_tradeoff_analysis(ctx),
        "fallacy-detection" => stage_fallacy_detection(ctx),
        "triangulation" => stage_triangulation(ctx),
        "brutal-honesty" => stage_brutal_honesty(ctx),
        "calibration-routing" => stage_calibration_routing(ctx),
        _ => stage_generic(stage, ctx),
    }
}

fn stage_constraint_mapping(ctx: &PipelineContext<'_>) -> PipelineStageArtifact {
    let mut hard = Vec::new();
    let mut soft = Vec::new();
    let mut open = Vec::new();

    for c in ctx.constraints {
        let lower = c.to_lowercase();
        if lower.contains("must") || lower.contains("never") || lower.contains("required") {
            hard.push(c.clone());
        } else {
            soft.push(c.clone());
        }
    }
    if hard.is_empty() && !ctx.constraints.is_empty() {
        hard.push(ctx.constraints[0].clone());
    }
    if ctx.goal.contains('?') {
        open.push("Clarify success criteria for the stated goal".to_string());
    }

    let blockers = if hard.is_empty() && ctx.constraints.is_empty() {
        vec!["No explicit constraints recorded; add constraints or assumption nodes".to_string()]
    } else {
        Vec::new()
    };

    let gate = StageGate {
        stage: "constraint-mapping".to_string(),
        passed: blockers.is_empty(),
        blockers: blockers.clone(),
        recommended_tools: vec![
            "record_assumption".to_string(),
            "add_thought_node".to_string(),
        ],
    };

    PipelineStageArtifact {
        stage: "constraint-mapping".to_string(),
        finding: format!(
            "Mapped {} hard, {} soft constraints; {} open questions",
            hard.len(),
            soft.len(),
            open.len()
        ),
        confidence: if blockers.is_empty() { 0.85 } else { 0.45 },
        confidence_basis: "Rule-based parse of session constraints and goal text; no LLM invoked"
            .to_string(),
        structured: json!({
            "hard_constraints": hard,
            "soft_constraints": soft,
            "open_questions": open,
            "goal": ctx.goal,
        }),
        gate,
        agent_tasks: vec![
            "Add agent-authored nodes tagged constraint:hard or constraint:soft for each boundary"
                .to_string(),
        ],
    }
}

fn stage_diverse_thinking(ctx: &PipelineContext<'_>) -> PipelineStageArtifact {
    let branch_count = ctx
        .nodes
        .values()
        .filter_map(|n| n.branch_id.as_ref())
        .collect::<HashSet<_>>()
        .len();
    let blockers = if branch_count < 2 && ctx.authorship.scaffold_nodes >= 2 {
        vec!["Fewer than 2 distinct branches with agent content".to_string()]
    } else {
        Vec::new()
    };
    let gate = StageGate {
        stage: "diverse-thinking".to_string(),
        passed: blockers.is_empty(),
        blockers: blockers.clone(),
        recommended_tools: vec![
            "expand_thoughts".to_string(),
            "add_thought_node".to_string(),
        ],
    };
    PipelineStageArtifact {
        stage: "diverse-thinking".to_string(),
        finding: format!("Detected {branch_count} branch groups in graph"),
        confidence: 0.75,
        confidence_basis: "Branch index diversity; agent must supply competing frames".to_string(),
        structured: json!({ "branch_count": branch_count, "authorship": ctx.authorship }),
        gate,
        agent_tasks: vec![
            "Use diverse-lens-pack; one add_thought_node per lens with tag frame:*".to_string(),
        ],
    }
}

fn stage_first_principles(ctx: &PipelineContext<'_>) -> PipelineStageArtifact {
    PipelineStageArtifact {
        stage: "first-principles".to_string(),
        finding: "Decompose goal into primitives (facts, definitions, mechanisms)".to_string(),
        confidence: 0.7,
        confidence_basis: "Structural checklist; agent authors primitive nodes".to_string(),
        structured: json!({
            "checklist": ["What is known?", "What is assumed?", "What must be true for any solution?"],
            "goal": ctx.goal,
        }),
        gate: StageGate {
            stage: "first-principles".to_string(),
            passed: ctx.authorship.agent_authored > 0,
            blockers: if ctx.authorship.agent_authored == 0 {
                vec!["No agent-authored nodes yet".to_string()]
            } else {
                Vec::new()
            },
            recommended_tools: vec!["add_thought_node".to_string()],
        },
        agent_tasks: vec!["Tag nodes first-principle with supporting/refuting edges".to_string()],
    }
}

fn stage_hypothesis_rivalry(ctx: &PipelineContext<'_>) -> PipelineStageArtifact {
    let hypotheses = ctx
        .nodes
        .values()
        .filter(|n| n.tags.iter().any(|t| t == "hypothesis"))
        .count();
    let blockers = if hypotheses < 2 {
        vec!["Need at least 2 competing hypotheses (tag: hypothesis)".to_string()]
    } else {
        Vec::new()
    };
    PipelineStageArtifact {
        stage: "hypothesis-rivalry".to_string(),
        finding: format!("{hypotheses} hypothesis-tagged nodes in graph"),
        confidence: if hypotheses >= 2 { 0.8 } else { 0.4 },
        confidence_basis: "Tag-based rivalry count; not semantic equivalence".to_string(),
        structured: json!({ "hypothesis_node_count": hypotheses }),
        gate: StageGate {
            stage: "hypothesis-rivalry".to_string(),
            passed: blockers.is_empty(),
            blockers: blockers.clone(),
            recommended_tools: vec!["add_thought_node".to_string(), "link_thoughts".to_string()],
        },
        agent_tasks: vec![
            "Add mutually exclusive hypotheses; link with conflicts where appropriate".to_string(),
        ],
    }
}

fn stage_causal_modeling(_ctx: &PipelineContext<'_>) -> PipelineStageArtifact {
    PipelineStageArtifact {
        stage: "causal-modeling".to_string(),
        finding: "Map upstream causes, downstream effects, and confounders".to_string(),
        confidence: 0.72,
        confidence_basis: "Prompt-driven; use causal-modeling-pack".to_string(),
        structured: json!({
            "suggested_edges": ["depends_on", "supports", "contextualizes"],
            "prompt_pack": "causal-modeling-pack",
        }),
        gate: StageGate {
            stage: "causal-modeling".to_string(),
            passed: true,
            blockers: Vec::new(),
            recommended_tools: vec!["link_thoughts".to_string()],
        },
        agent_tasks: vec!["Add causal edges with rationale on fatal/grounding edges".to_string()],
    }
}

fn stage_tradeoff_analysis(ctx: &PipelineContext<'_>) -> PipelineStageArtifact {
    PipelineStageArtifact {
        stage: "tradeoff-analysis".to_string(),
        finding: "Score options on explicit criteria (cost, risk, time, correctness)".to_string(),
        confidence: 0.74,
        confidence_basis: "Use score_thoughts weights + tradeoff-analysis-pack".to_string(),
        structured: json!({
            "default_criteria": ["correctness", "risk", "cost", "evidence_quality", "novelty"],
        }),
        gate: StageGate {
            stage: "tradeoff-analysis".to_string(),
            passed: ctx.nodes.values().any(|n| n.score.is_some()),
            blockers: if ctx.nodes.values().any(|n| n.score.is_some()) {
                Vec::new()
            } else {
                vec!["Run score_thoughts before tradeoff synthesis".to_string()]
            },
            recommended_tools: vec![
                "score_thoughts".to_string(),
                "set_scoring_rubric".to_string(),
            ],
        },
        agent_tasks: vec!["Document tradeoff matrix in an agent-authored summary node".to_string()],
    }
}

fn stage_fallacy_detection(ctx: &PipelineContext<'_>) -> PipelineStageArtifact {
    let shallow = ctx.authorship.authorship_ratio < 0.25 && ctx.authorship.scaffold_nodes > 3;
    PipelineStageArtifact {
        stage: "fallacy-detection".to_string(),
        finding: if shallow {
            "Risk: shallow template-heavy reasoning (availability/confirmation)".to_string()
        } else {
            "No dominant structural fallacy pattern detected".to_string()
        },
        confidence: 0.68,
        confidence_basis: "Topology heuristics only".to_string(),
        structured: json!({ "shallow_graph_risk": shallow }),
        gate: StageGate {
            stage: "fallacy-detection".to_string(),
            passed: !shallow,
            blockers: if shallow {
                vec!["Replace scaffolds with evidence-backed agent nodes".to_string()]
            } else {
                Vec::new()
            },
            recommended_tools: vec!["evaluate_reasoning_quality".to_string()],
        },
        agent_tasks: vec!["Add counterexample nodes for top hypothesis".to_string()],
    }
}

fn stage_triangulation(ctx: &PipelineContext<'_>) -> PipelineStageArtifact {
    let blockers = if ctx.verification_unresolved > 0 {
        vec![format!(
            "{} unresolved verification entries",
            ctx.verification_unresolved
        )]
    } else {
        Vec::new()
    };
    PipelineStageArtifact {
        stage: "triangulation".to_string(),
        finding: "Require ≥3 independent evidence groups for critical claims".to_string(),
        confidence: if blockers.is_empty() { 0.82 } else { 0.35 },
        confidence_basis: "Verification matrix status counts".to_string(),
        structured: json!({
            "unresolved_verification": ctx.verification_unresolved,
            "prompt_pack": "triangulation-pack",
        }),
        gate: StageGate {
            stage: "triangulation".to_string(),
            passed: blockers.is_empty(),
            blockers: blockers.clone(),
            recommended_tools: vec![
                "verify_thoughts".to_string(),
                "web_research_triangulate".to_string(),
            ],
        },
        agent_tasks: vec![
            "Attach EvidenceItem with distinct independence_group per source".to_string(),
        ],
    }
}

fn stage_brutal_honesty(ctx: &PipelineContext<'_>) -> PipelineStageArtifact {
    PipelineStageArtifact {
        stage: "brutal-honesty".to_string(),
        finding: "List strongest objections and what would falsify the recommendation".to_string(),
        confidence: 0.76,
        confidence_basis: "Agent-authored critique nodes required".to_string(),
        structured: json!({ "blocking_assumptions": ctx.blocking_assumptions }),
        gate: StageGate {
            stage: "brutal-honesty".to_string(),
            passed: ctx.blocking_assumptions.is_empty(),
            blockers: ctx
                .blocking_assumptions
                .iter()
                .map(|a| format!("Blocking assumption: {a}"))
                .collect(),
            recommended_tools: vec!["record_assumption".to_string()],
        },
        agent_tasks: vec![
            "Add node tagged objection with conflicts edge to top candidate".to_string(),
        ],
    }
}

fn stage_calibration_routing(ctx: &PipelineContext<'_>) -> PipelineStageArtifact {
    let route = if ctx.verification_unresolved > 0
        || !ctx.blocking_assumptions.is_empty()
        || ctx.authorship.frontier_scaffold_only
    {
        "gather_more_evidence"
    } else {
        "proceed_with_caveats"
    };
    PipelineStageArtifact {
        stage: "calibration-routing".to_string(),
        finding: format!("Recommended route: {route}"),
        confidence: 0.78,
        confidence_basis: "Verification + assumption + authorship gates".to_string(),
        structured: json!({
            "route": route,
            "semantic_confidence": null,
            "authorship_ratio": ctx.authorship.authorship_ratio,
        }),
        gate: StageGate {
            stage: "calibration-routing".to_string(),
            passed: route != "gather_more_evidence",
            blockers: if route == "gather_more_evidence" {
                vec!["Evidence or agent authorship gaps remain".to_string()]
            } else {
                Vec::new()
            },
            recommended_tools: vec![
                "consensus_answer".to_string(),
                "converge_reasoning".to_string(),
            ],
        },
        agent_tasks: vec!["Do not claim verified success without matrix status".to_string()],
    }
}

fn stage_generic(stage: &str, ctx: &PipelineContext<'_>) -> PipelineStageArtifact {
    PipelineStageArtifact {
        stage: stage.to_string(),
        finding: format!("Stage `{stage}` completed (generic protocol marker)"),
        confidence: 0.6,
        confidence_basis: "Unknown stage id; minimal structural pass".to_string(),
        structured: json!({ "goal": ctx.goal }),
        gate: StageGate {
            stage: stage.to_string(),
            passed: true,
            blockers: Vec::new(),
            recommended_tools: vec!["add_thought_node".to_string()],
        },
        agent_tasks: Vec::new(),
    }
}

/// Structural MCTS over existing scored nodes (no LLM rollouts).
pub fn mcts_recommend_path(
    nodes: &HashMap<String, NodeView>,
    children_by_parent: &HashMap<String, Vec<String>>,
    root_ids: &[String],
    iterations: usize,
    exploration_c: f64,
) -> MctsPathResult {
    #[derive(Clone)]
    struct Stats {
        visits: u64,
        total_value: f64,
    }

    let mut stats: HashMap<String, Stats> = HashMap::new();
    for id in nodes.keys() {
        stats.insert(
            id.clone(),
            Stats {
                visits: 0,
                total_value: 0.0,
            },
        );
    }

    fn node_value(n: &NodeView) -> f64 {
        n.score.unwrap_or(0.45)
    }

    fn select_child(
        parent: &str,
        children_by_parent: &HashMap<String, Vec<String>>,
        _nodes: &HashMap<String, NodeView>,
        stats: &HashMap<String, Stats>,
        total_visits: u64,
        exploration_c: f64,
    ) -> Option<String> {
        let children = children_by_parent.get(parent)?;
        let mut best: Option<(String, f64)> = None;
        for child in children {
            let st = stats.get(child)?;
            let exploit = if st.visits == 0 {
                f64::INFINITY
            } else {
                st.total_value / st.visits as f64
            };
            let explore = if st.visits == 0 {
                f64::INFINITY
            } else {
                exploration_c * ((total_visits as f64).ln() / st.visits as f64).sqrt()
            };
            let ucb = exploit + explore;
            if best.as_ref().is_none_or(|(_, b)| ucb > *b) {
                best = Some((child.clone(), ucb));
            }
        }
        best.map(|(id, _)| id)
    }

    let mut total_visits: u64 = 0;
    for _ in 0..iterations.max(1) {
        let mut path = Vec::new();
        let mut current = root_ids.first().cloned();
        while let Some(id) = current {
            path.push(id.clone());
            let child = select_child(
                &id,
                children_by_parent,
                nodes,
                &stats,
                total_visits,
                exploration_c,
            );
            current = child;
        }
        if let Some(leaf) = path.last()
            && let Some(n) = nodes.get(leaf)
        {
            let reward = node_value(n);
            for pid in &path {
                if let Some(st) = stats.get_mut(pid) {
                    st.visits += 1;
                    st.total_value += reward;
                    total_visits += 1;
                }
            }
        }
    }

    let mut recommended_path = Vec::new();
    let mut current = root_ids.first().cloned();
    while let Some(id) = current {
        recommended_path.push(id.clone());
        let children = children_by_parent
            .get(&id)
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        let mut best_child: Option<String> = None;
        let mut best_rate = f64::NEG_INFINITY;
        for child in children {
            if let Some(st) = stats.get(child) {
                if st.visits == 0 {
                    continue;
                }
                let rate = st.total_value / st.visits as f64;
                if rate > best_rate {
                    best_rate = rate;
                    best_child = Some(child.clone());
                }
            }
        }
        current = best_child;
    }

    let path_score = recommended_path
        .iter()
        .filter_map(|id| nodes.get(id))
        .map(node_value)
        .sum::<f64>()
        / recommended_path.len().max(1) as f64;

    MctsPathResult {
        recommended_path,
        path_score,
        iterations_run: iterations,
        exploration_constant: exploration_c,
    }
}

pub fn detect_failure_patterns(
    mode: &str,
    stats: &GraphAuthorshipStats,
    quality_score: f64,
    unresolved_critical: usize,
) -> Vec<FailureModeRecord> {
    let now = chrono::Utc::now().to_rfc3339();
    let mut out = Vec::new();

    if stats.frontier_scaffold_only {
        out.push(FailureModeRecord {
            pattern_id: "scaffold_without_authorship".to_string(),
            description: "Session ended with scaffold-only frontier".to_string(),
            mode: mode.to_string(),
            intervention:
                "After expand_thoughts, call add_thought_node per branch before score/prune"
                    .to_string(),
            occurrence_count: 1,
            last_seen_at: now.clone(),
        });
    }
    if quality_score < 0.45 {
        out.push(FailureModeRecord {
            pattern_id: "low_structural_quality".to_string(),
            description: format!(
                "Quality score {:.2} below adequate threshold",
                quality_score
            ),
            mode: mode.to_string(),
            intervention: "Run evaluate_reasoning_quality; add conflict/counterexample nodes"
                .to_string(),
            occurrence_count: 1,
            last_seen_at: now.clone(),
        });
    }
    if unresolved_critical > 0 {
        out.push(FailureModeRecord {
            pattern_id: "unresolved_critical_claims".to_string(),
            description: format!("{unresolved_critical} critical claims lack evidence"),
            mode: mode.to_string(),
            intervention: "verify_thoughts with tier-1 EvidenceItem from host tools".to_string(),
            occurrence_count: 1,
            last_seen_at: now,
        });
    }
    out
}

pub fn merge_failure_memory(
    store: &mut HashMap<String, FailureModeRecord>,
    detected: Vec<FailureModeRecord>,
) {
    for rec in detected {
        if let Some(existing) = store.get_mut(&rec.pattern_id) {
            existing.occurrence_count += 1;
            existing.last_seen_at = rec.last_seen_at;
            existing.mode = rec.mode;
        } else {
            store.insert(rec.pattern_id.clone(), rec);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaffold_detection() {
        let n = NodeView {
            node_id: "n1".into(),
            content: "heuristic branch: requirements-fit".into(),
            tags: vec!["expanded".into()],
            parent_ids: vec![],
            score: None,
            branch_id: Some("b1".into()),
            node_type: ThoughtNodeType::Thought,
        };
        assert!(is_scaffold_node(&n));
        assert!(!is_agent_authored(&n));
    }

    #[test]
    fn next_action_blocks_scaffold_frontier() {
        let stats = GraphAuthorshipStats {
            total_nodes: 3,
            agent_authored: 0,
            scaffold_nodes: 3,
            react_action_nodes: 0,
            react_observation_nodes: 0,
            frontier_scaffold_only: true,
            authorship_ratio: 0.0,
        };
        let next = compute_next_action(&stats, &["n1".into()], 0, &[], None);
        assert_eq!(next.action, "add_thought_node");
        assert!(next.blocking);
    }
}
