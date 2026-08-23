//! ReasonKit Think MCP — stdio server (`rmcp` official Rust SDK).
//!
//! Logging must use **stderr** only; stdout carries MCP JSON-RPC.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rmcp::handler::server::{
    router::{prompt::PromptRouter, tool::ToolRouter},
    wrapper::Parameters,
};
use rmcp::{
    ErrorData as McpError, RoleServer,
    model::*,
    service::{MaybeSendFuture, RequestContext},
};
use rmcp::{
    ServerHandler, ServiceExt, prompt, prompt_handler, prompt_router, schemars::JsonSchema, tool,
    tool_handler, tool_router, transport::stdio,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

mod agent_protocol;
use agent_protocol::{
    ActionStatus, FailureModeRecord, GraphAuthorshipStats, NextAction, NodeView, PipelineContext,
    PipelineStageArtifact, ThoughtNodeType, build_expansion_contract, compute_next_action,
    detect_failure_patterns, graph_authorship_stats, hypothesis_template, is_agent_authored,
    is_scaffold_node, mcts_recommend_path, merge_failure_memory, run_pipeline_stage,
};

use opentelemetry::metrics::{Counter, Histogram};
use opentelemetry::{KeyValue, global};

const DEFAULT_SESSION: &str = "default";
const DEFAULT_MAX_HISTORY_SIZE: usize = 1000;
const DEFAULT_HISTORY_LIMIT: usize = 50;
const MAX_HISTORY_LIMIT: usize = 500;
const REDACTION: &str = "[redacted: possible prompt-injection text]";

static ID_SEQ: AtomicU64 = AtomicU64::new(1);

const CORE_TOOL_NAMES: &[&str] = &[
    "add_thought_node",
    "consensus_answer",
    "export_reasoning_audit",
    "get_reasoning_coaching",
    "reasoning_intent_router",
    "record_assumption",
    "run_reasoning_checkpoint",
    "run_reasonkit_pipeline",
    "run_thinking_mode",
    "set_assumption_status",
    "set_verification_policy",
    "start_deliberation",
    "verify_thoughts",
];

const STANDARD_TOOL_NAMES: &[&str] = &[
    "add_thought_node",
    "apply_reasoning_pattern",
    "consensus_answer",
    "converge_reasoning",
    "distill_thought_cluster",
    "evaluate_reasoning_quality",
    "expand_thoughts",
    "export_memory_snapshot",
    "export_reasoning_audit",
    "get_reasoning_coaching",
    "get_thinking_history",
    "link_thoughts",
    "list_reasoning_resources",
    "merge_thought_branches",
    "plan_tool_sequence",
    "prune_thoughts",
    "read_reasoning_resource",
    "reasoning_intent_router",
    "record_assumption",
    "refine_thoughts",
    "replay_reasoning_session",
    "run_reasoning_checkpoint",
    "run_reasonkit_pipeline",
    "run_skeleton_elaboration",
    "run_thinking_mode",
    "score_thoughts",
    "set_assumption_status",
    "set_reasoning_aliases",
    "set_scoring_rubric",
    "set_verification_policy",
    "start_deliberation",
    "start_skeleton_of_thought",
    "verify_thoughts",
];

const FULL_TOOL_NAMES: &[&str] = &[
    "add_thought_node",
    "apply_algorithm_template",
    "apply_reasoning_pattern",
    "clear_thinking_history",
    "consensus_answer",
    "converge_reasoning",
    "distill_thought_cluster",
    "evaluate_reasoning_quality",
    "expand_thoughts",
    "export_memory_snapshot",
    "export_reasoning_audit",
    "get_reasoning_coaching",
    "get_thinking_history",
    "link_thoughts",
    "list_reasoning_resources",
    "mcts_select_path",
    "merge_thought_branches",
    "plan_tool_sequence",
    "prune_thoughts",
    "query_failure_memory",
    "read_reasoning_resource",
    "reasoning_autopilot",
    "reasoning_intent_router",
    "record_assumption",
    "record_reasoning_action",
    "record_reasoning_observation",
    "refine_thoughts",
    "replay_reasoning_session",
    "run_reasoning_checkpoint",
    "run_reasonkit_pipeline",
    "run_skeleton_elaboration",
    "run_thinking_mode",
    "score_thoughts",
    "sequentialthinking_tools",
    "set_assumption_status",
    "set_reasoning_aliases",
    "set_scoring_rubric",
    "set_verification_policy",
    "start_deliberation",
    "start_skeleton_of_thought",
    "think_query",
    "verify_thoughts",
    "web_research_enqueue",
    "web_research_fetch",
    "web_research_task_status",
    "web_research_triangulate",
    "web_research_verify",
];

const INVALID_TOOL_PACK_WARNING: &str =
    "invalid REASONKIT_TOOL_PACK; expected core, standard, or full; using safe core fallback";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ToolPack {
    Core,
    Standard,
    Full,
}

impl ToolPack {
    fn as_str(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Standard => "standard",
            Self::Full => "full",
        }
    }

    fn members(self) -> &'static [&'static str] {
        match self {
            Self::Core => CORE_TOOL_NAMES,
            Self::Standard => STANDARD_TOOL_NAMES,
            Self::Full => FULL_TOOL_NAMES,
        }
    }

    fn contains(self, tool_name: &str) -> bool {
        self.members().binary_search(&tool_name).is_ok()
    }

    fn minimum_for(tool_name: &str) -> Option<Self> {
        if Self::Core.contains(tool_name) {
            Some(Self::Core)
        } else if Self::Standard.contains(tool_name) {
            Some(Self::Standard)
        } else if Self::Full.contains(tool_name) {
            Some(Self::Full)
        } else {
            None
        }
    }

    fn resolve(raw: Option<&str>) -> (Self, Option<&'static str>) {
        match raw.map(str::trim) {
            None | Some("") | Some("core") => (Self::Core, None),
            Some("standard") => (Self::Standard, None),
            Some("full") => (Self::Full, None),
            Some(_) => (Self::Core, Some(INVALID_TOOL_PACK_WARNING)),
        }
    }

    fn from_env() -> Self {
        let (pack, warning) = match std::env::var("REASONKIT_TOOL_PACK") {
            Ok(value) => Self::resolve(Some(&value)),
            Err(std::env::VarError::NotPresent) => Self::resolve(None),
            Err(std::env::VarError::NotUnicode(_)) => (Self::Core, Some(INVALID_TOOL_PACK_WARNING)),
        };
        if let Some(message) = warning {
            tracing::warn!("{message}");
        }
        pack
    }
}

macro_rules! lock_or_return {
    ($lock:expr, $store_name:literal) => {
        match $lock.lock() {
            Ok(guard) => guard,
            Err(_) => return json_tool_error(&ErrorEnvelope::store_unavailable($store_name)),
        }
    };
}

const INVALID_BACKEND_MODE_WARNING: &str =
    "invalid BACKEND_MODE; expected agent or external; using safe agent fallback";
const EXTERNAL_BACKEND_UNAVAILABLE_WARNING: &str = "BACKEND_MODE=external is unavailable because no external provider is bound; using safe agent fallback";

/// Effective backend mode for reasoning and evaluation.
/// The host agent is the only bound backend; reserved external configuration falls back here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
enum BackendMode {
    #[serde(rename = "agent")]
    #[default]
    Agent,
}

impl BackendMode {
    fn resolve(raw: Option<&str>) -> (Self, Option<&'static str>) {
        match raw.map(str::trim) {
            None | Some("agent") => (Self::Agent, None),
            Some("external") => (Self::Agent, Some(EXTERNAL_BACKEND_UNAVAILABLE_WARNING)),
            Some(_) => (Self::Agent, Some(INVALID_BACKEND_MODE_WARNING)),
        }
    }

    fn resolve_env() -> (Self, Option<&'static str>) {
        match std::env::var("BACKEND_MODE") {
            Ok(value) => Self::resolve(Some(&value)),
            Err(std::env::VarError::NotPresent) => Self::resolve(None),
            Err(std::env::VarError::NotUnicode(_)) => {
                (Self::Agent, Some(INVALID_BACKEND_MODE_WARNING))
            }
        }
    }

    fn from_env() -> Self {
        let (mode, warning) = Self::resolve_env();
        if let Some(message) = warning {
            tracing::warn!("{message}");
        }
        mode
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CliAction {
    ServeStdio,
    Version,
    Help,
    DoctorJson,
}

const CLI_HELP: &str = "ReasonKit Think MCP — governed reasoning protocols for AI agents

Usage:
  reasonkit-think-mcp                 Start the MCP stdio server
  reasonkit-think-mcp doctor --json   Print a machine-readable installation report
  reasonkit-think-mcp --version       Print the installed version
  reasonkit-think-mcp --help          Print this help

Environment:
  REASONKIT_TOOL_PACK=core|standard|full  Advertised tool surface (default: core)
  BACKEND_MODE=agent|external             Reasoning backend; external currently warns and falls back to agent";

fn parse_cli_action(args: &[String]) -> Result<CliAction, String> {
    match args {
        [] => Ok(CliAction::ServeStdio),
        [arg] if arg == "--version" || arg == "-V" => Ok(CliAction::Version),
        [arg] if arg == "--help" || arg == "-h" => Ok(CliAction::Help),
        [command] if command == "doctor" => Ok(CliAction::DoctorJson),
        [command, format] if command == "doctor" && format == "--json" => Ok(CliAction::DoctorJson),
        _ => Err(format!(
            "unsupported arguments: {}\n\n{CLI_HELP}",
            args.join(" ")
        )),
    }
}

fn doctor_report(
    raw_tool_pack: Option<&str>,
    backend_resolution: (BackendMode, Option<&'static str>),
) -> Value {
    let (tool_pack, tool_pack_warning) = ToolPack::resolve(raw_tool_pack);
    let (backend_mode, backend_warning) = backend_resolution;
    let warnings = [tool_pack_warning, backend_warning]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();

    json!({
        "schema_version": 1,
        "status": if warnings.is_empty() { "ok" } else { "warning" },
        "version": env!("CARGO_PKG_VERSION"),
        "transport": "stdio",
        "active_tool_pack": tool_pack.as_str(),
        "tool_count": tool_pack.members().len(),
        "semantic_engine": "host_agent",
        "backend_mode": backend_mode.as_str(),
        "external_provider_bound": false,
        "retrieval_provider_bound": false,
        "structured_content": true,
        "warnings": warnings,
    })
}

#[derive(Debug, Serialize, Deserialize)]
struct AppState {
    thoughts: ThinkingStore,
    deliberations: DeliberationStore,
    #[serde(default)]
    failure_memory: HashMap<String, FailureModeRecord>,
    #[serde(default)]
    session_pattern_notes: Vec<String>,
}

#[derive(Clone, Debug)]
struct Observability {
    verify_outcomes: Counter<u64>,
    tool_latency: Histogram<f64>,
    graph_depth: Histogram<u64>,
    pruned_nodes: Counter<u64>,
    sot_suitability: Counter<u64>,
    sot_skeletons_created: Counter<u64>,
    sot_elaborations_created: Counter<u64>,
    sot_blocked: Counter<u64>,
    sot_phase_latency: Histogram<f64>,
    sot_parallelism_requested: Histogram<u64>,
    summary: Arc<Mutex<TelemetrySummary>>,
}

#[derive(Debug, Clone, Default, Serialize)]
struct TelemetrySummary {
    tool_calls: HashMap<String, u64>,
    tool_latency_ms_total: HashMap<String, f64>,
    verification_outcomes: HashMap<String, u64>,
    pruned_nodes_total: u64,
    graph_depth_latest: HashMap<String, u64>,
    graph_depth_max: u64,
    sot_suitability: HashMap<String, u64>,
    sot_skeletons_created_total: u64,
    sot_elaborations_created_total: u64,
    sot_blocked: HashMap<String, u64>,
    sot_phase_latency_ms_total: HashMap<String, f64>,
    sot_parallelism_requested_latest: u64,
}

impl Observability {
    fn new() -> Self {
        let meter = global::meter("reasonkit-think");
        Self {
            verify_outcomes: meter
                .u64_counter("reasonkit.think.verify.outcomes")
                .with_description("Outcomes of verification claims")
                .build(),
            tool_latency: meter
                .f64_histogram("reasonkit.think.tool.latency")
                .with_description("Tool execution latency in seconds")
                .build(),
            graph_depth: meter
                .u64_histogram("reasonkit.think.graph.depth")
                .with_description("Depth of reasoning graph")
                .build(),
            pruned_nodes: meter
                .u64_counter("reasonkit.think.nodes.pruned")
                .with_description("Number of nodes pruned")
                .build(),
            sot_suitability: meter
                .u64_counter("reasonkit.think.sot.suitability")
                .with_description("Skeleton-of-Thought suitability decisions")
                .build(),
            sot_skeletons_created: meter
                .u64_counter("reasonkit.think.sot.skeletons_created")
                .with_description("Skeleton-of-Thought skeleton nodes created")
                .build(),
            sot_elaborations_created: meter
                .u64_counter("reasonkit.think.sot.elaborations_created")
                .with_description("Skeleton-of-Thought elaboration nodes created")
                .build(),
            sot_blocked: meter
                .u64_counter("reasonkit.think.sot.blocked")
                .with_description("Skeleton-of-Thought calls blocked by suitability or policy")
                .build(),
            sot_phase_latency: meter
                .f64_histogram("reasonkit.think.sot.phase_latency")
                .with_description("Skeleton-of-Thought phase latency in seconds")
                .build(),
            sot_parallelism_requested: meter
                .u64_histogram("reasonkit.think.sot.parallelism_requested")
                .with_description("Requested Skeleton-of-Thought parallelism")
                .build(),
            summary: Arc::new(Mutex::new(TelemetrySummary::default())),
        }
    }

    fn record_tool_latency(&self, tool: &str, elapsed: Duration) {
        self.tool_latency.record(
            elapsed.as_secs_f64(),
            &[KeyValue::new("tool", tool.to_string())],
        );
        if let Ok(mut summary) = self.summary.lock() {
            *summary.tool_calls.entry(tool.to_string()).or_default() += 1;
            *summary
                .tool_latency_ms_total
                .entry(tool.to_string())
                .or_default() += elapsed.as_secs_f64() * 1000.0;
        }
    }

    fn record_verification_outcome(&self, status: &str) {
        self.verify_outcomes
            .add(1, &[KeyValue::new("status", status.to_string())]);
        if let Ok(mut summary) = self.summary.lock() {
            *summary
                .verification_outcomes
                .entry(status.to_string())
                .or_default() += 1;
        }
    }

    fn record_graph_depth(&self, tool: &str, depth: usize) {
        let depth = depth as u64;
        self.graph_depth
            .record(depth, &[KeyValue::new("tool", tool.to_string())]);
        if let Ok(mut summary) = self.summary.lock() {
            summary.graph_depth_latest.insert(tool.to_string(), depth);
            summary.graph_depth_max = summary.graph_depth_max.max(depth);
        }
    }

    fn record_pruned_nodes(&self, tool: &str, count: usize) {
        self.pruned_nodes
            .add(count as u64, &[KeyValue::new("tool", tool.to_string())]);
        if let Ok(mut summary) = self.summary.lock() {
            summary.pruned_nodes_total += count as u64;
        }
    }

    fn record_sot_suitability(&self, decision: SotSuitabilityDecision, blocked: bool) {
        let decision_label = format!("{decision:?}").to_lowercase();
        self.sot_suitability
            .add(1, &[KeyValue::new("decision", decision_label.clone())]);
        if blocked {
            self.sot_blocked
                .add(1, &[KeyValue::new("decision", decision_label.clone())]);
        }
        if let Ok(mut summary) = self.summary.lock() {
            *summary
                .sot_suitability
                .entry(decision_label.clone())
                .or_default() += 1;
            if blocked {
                *summary.sot_blocked.entry(decision_label).or_default() += 1;
            }
        }
    }

    fn record_sot_skeletons_created(&self, count: usize) {
        self.sot_skeletons_created.add(count as u64, &[]);
        if let Ok(mut summary) = self.summary.lock() {
            summary.sot_skeletons_created_total += count as u64;
        }
    }

    fn record_sot_elaborations_created(&self, count: usize) {
        self.sot_elaborations_created.add(count as u64, &[]);
        if let Ok(mut summary) = self.summary.lock() {
            summary.sot_elaborations_created_total += count as u64;
        }
    }

    fn record_sot_phase_latency(&self, phase: &str, elapsed: Duration) {
        self.sot_phase_latency.record(
            elapsed.as_secs_f64(),
            &[KeyValue::new("phase", phase.to_string())],
        );
        if let Ok(mut summary) = self.summary.lock() {
            *summary
                .sot_phase_latency_ms_total
                .entry(phase.to_string())
                .or_default() += elapsed.as_secs_f64() * 1000.0;
        }
    }

    fn record_sot_parallelism_requested(&self, requested: usize) {
        self.sot_parallelism_requested.record(requested as u64, &[]);
        if let Ok(mut summary) = self.summary.lock() {
            summary.sot_parallelism_requested_latest = requested as u64;
        }
    }

    fn snapshot(&self) -> Value {
        match self.summary.lock() {
            Ok(summary) => {
                let mut payload = json!(&*summary);
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert(
                        "otel_meter".to_string(),
                        Value::String("reasonkit-think".to_string()),
                    );
                    obj.insert(
                        "otel_instruments".to_string(),
                        json!([
                            "reasonkit.think.verify.outcomes",
                            "reasonkit.think.tool.latency",
                            "reasonkit.think.nodes.pruned",
                            "reasonkit.think.graph.depth",
                            "reasonkit.think.sot.suitability",
                            "reasonkit.think.sot.skeletons_created",
                            "reasonkit.think.sot.elaborations_created",
                            "reasonkit.think.sot.blocked",
                            "reasonkit.think.sot.phase_latency",
                            "reasonkit.think.sot.parallelism_requested"
                        ]),
                    );
                    obj.insert("summary".to_string(), json!(&*summary));
                }
                payload
            }
            Err(_) => json!({
                "otel_meter": "reasonkit-think",
                "error": "telemetry summary lock unavailable"
            }),
        }
    }
}

#[derive(Clone)]
struct ThinkServer {
    thoughts: Arc<Mutex<ThinkingStore>>,
    deliberations: Arc<Mutex<DeliberationStore>>,
    failure_memory: Arc<Mutex<HashMap<String, FailureModeRecord>>>,
    session_pattern_notes: Arc<Mutex<Vec<String>>>,
    #[allow(dead_code)]
    backend_mode: BackendMode,
    tool_router: ToolRouter<Self>,
    tool_pack: ToolPack,
    #[allow(dead_code)]
    prompt_router: PromptRouter<Self>,
    obs: Observability,
}

impl ThinkServer {
    fn state_path() -> Result<std::path::PathBuf, String> {
        let proj_dirs = directories::ProjectDirs::from("sh", "reasonkit", "think")
            .ok_or_else(|| "no valid home directory found for persisted state".to_string())?;
        let dir = proj_dirs.data_dir();
        std::fs::create_dir_all(dir).map_err(|err| {
            format!(
                "failed to create state directory `{}`: {err}",
                dir.display()
            )
        })?;
        Ok(dir.join("state.json"))
    }

    fn save_state(&self) -> Result<(), String> {
        let thoughts = if let Ok(guard) = self.thoughts.lock() {
            guard.clone()
        } else {
            return Err("thinking store lock unavailable during persistence".to_string());
        };
        let deliberations = if let Ok(guard) = self.deliberations.lock() {
            guard.clone()
        } else {
            return Err("deliberation store lock unavailable during persistence".to_string());
        };
        let failure_memory = if let Ok(guard) = self.failure_memory.lock() {
            guard.clone()
        } else {
            return Err("failure memory lock unavailable during persistence".to_string());
        };
        let session_pattern_notes = if let Ok(guard) = self.session_pattern_notes.lock() {
            guard.clone()
        } else {
            return Err("session pattern notes lock unavailable during persistence".to_string());
        };
        let state = AppState {
            thoughts,
            deliberations,
            failure_memory,
            session_pattern_notes,
        };
        let path = Self::state_path()?;
        let tmp_path = path.with_extension("json.tmp");
        let json = serde_json::to_string(&state)
            .map_err(|err| format!("failed to serialize persisted state: {err}"))?;
        std::fs::write(&tmp_path, json).map_err(|err| {
            format!(
                "failed to write state snapshot `{}`: {err}",
                tmp_path.display()
            )
        })?;
        std::fs::rename(&tmp_path, &path).map_err(|err| {
            format!(
                "failed to publish state snapshot `{}`: {err}",
                path.display()
            )
        })?;
        Ok(())
    }

    fn persisted_success<T: Serialize>(&self, data: &T) -> CallToolResult {
        match self.save_state() {
            Ok(()) => json_tool_success(data),
            Err(err) => json_tool_error(&ErrorEnvelope::new("persistence_error", err, true)),
        }
    }

    fn web_research_base_url() -> String {
        std::env::var("REASONKIT_WEB_BASE_URL")
            .ok()
            .map(|value| value.trim().trim_end_matches('/').to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "http://127.0.0.1:3001".to_string())
    }

    fn web_research_timeout_secs() -> u64 {
        std::env::var("REASONKIT_WEB_TIMEOUT_SECS")
            .ok()
            .and_then(|raw| raw.trim().parse::<u64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(20)
    }

    fn web_research_retry_attempts() -> usize {
        std::env::var("REASONKIT_WEB_RETRY_ATTEMPTS")
            .ok()
            .and_then(|raw| raw.trim().parse::<usize>().ok())
            .map(|value| value.clamp(1, 10))
            .unwrap_or(3)
    }

    fn web_research_backoff_ms() -> u64 {
        std::env::var("REASONKIT_WEB_RETRY_BACKOFF_MS")
            .ok()
            .and_then(|raw| raw.trim().parse::<u64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(200)
    }

    fn web_research_client() -> Result<reqwest::blocking::Client, String> {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(Self::web_research_timeout_secs()))
            .build()
            .map_err(|err| format!("failed to create reasonkit-web client: {err}"))
    }

    fn web_research_post(path: &str, payload: &Value) -> Result<Value, String> {
        Self::web_research_request("POST", path, Some(payload))
    }

    fn web_research_get(path: &str) -> Result<Value, String> {
        Self::web_research_request("GET", path, None)
    }

    fn web_research_request(
        method: &str,
        path: &str,
        payload: Option<&Value>,
    ) -> Result<Value, String> {
        let base = Self::web_research_base_url();
        let url = format!("{base}{path}");
        let client = Self::web_research_client()?;
        let attempts = Self::web_research_retry_attempts();
        let initial_backoff = Self::web_research_backoff_ms();
        let token = std::env::var("REASONKIT_WEB_BEARER_TOKEN")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let mut last_error = String::new();

        for attempt in 1..=attempts {
            let mut request = match method {
                "GET" => client.get(&url),
                _ => client.post(&url),
            };
            if let Some(value) = payload {
                request = request.json(value);
            }
            if let Some(token) = &token {
                request = request.bearer_auth(token);
            }

            match request.send() {
                Ok(response) => {
                    let status = response.status();
                    let body: Value = response.json().map_err(|err| {
                        format!("invalid JSON response from reasonkit-web `{url}`: {err}")
                    })?;
                    if status.is_success() {
                        return Ok(body);
                    }

                    let retryable = status.as_u16() == 429 || status.is_server_error();
                    last_error = format!(
                        "reasonkit-web returned HTTP {} for `{url}` (attempt {attempt}/{attempts}): {}",
                        status, body
                    );
                    if !retryable || attempt == attempts {
                        return Err(last_error);
                    }
                }
                Err(err) => {
                    last_error = format!(
                        "request to reasonkit-web failed for `{url}` (attempt {attempt}/{attempts}): {err}"
                    );
                    if attempt == attempts {
                        return Err(last_error);
                    }
                }
            }

            let backoff = initial_backoff.saturating_mul(1_u64 << ((attempt - 1).min(8)));
            std::thread::sleep(Duration::from_millis(backoff));
        }
        Err(last_error)
    }

    fn web_research_extract_data(response: Value) -> Value {
        match response {
            Value::Object(mut object) => object.remove("data").unwrap_or(Value::Object(object)),
            other => other,
        }
    }

    fn map_source_tier(raw: Option<&str>) -> EvidenceTier {
        match raw
            .map(canonical_token)
            .as_deref()
            .unwrap_or("tier3")
            .trim()
        {
            "tier1" | "t1" => EvidenceTier::Tier1,
            "tier2" | "t2" => EvidenceTier::Tier2,
            _ => EvidenceTier::Tier3,
        }
    }

    fn infer_independence_group(source_url: &str) -> String {
        if let Ok(parsed) = reqwest::Url::parse(source_url)
            && let Some(host) = parsed.host_str()
        {
            return host.to_string();
        }
        source_url.to_string()
    }

    fn new(max_history_size: usize) -> Self {
        Self::new_with_tool_pack(max_history_size, ToolPack::from_env())
    }

    fn new_with_tool_pack(max_history_size: usize, tool_pack: ToolPack) -> Self {
        let path = Self::state_path().ok();
        let mut thoughts_init = ThinkingStore::new(max_history_size);
        let mut deliberations_init = DeliberationStore::new(max_history_size);
        let mut failure_memory_init: HashMap<String, FailureModeRecord> = HashMap::new();
        let mut session_pattern_notes_init: Vec<String> = Vec::new();

        if let Some(path) = path
            && let Ok(content) = std::fs::read_to_string(&path)
            && let Ok(state) = serde_json::from_str::<AppState>(&content)
        {
            thoughts_init = state.thoughts;
            deliberations_init = state.deliberations;
            failure_memory_init = state.failure_memory;
            session_pattern_notes_init = state.session_pattern_notes;

            // Enforce max_history_size just in case it changed via env.
            thoughts_init.max_history_size = max_history_size;
            deliberations_init.max_history_size = max_history_size;
        }

        let backend_mode = BackendMode::from_env();
        tracing::info!(
            ?backend_mode,
            semantic_engine = "host_agent",
            "ReasonKit-think protocol mode (no server-side LLM reasoning)"
        );

        let mut tool_router = Self::tool_router();
        for tool in tool_router.list_all() {
            if !tool_pack.contains(tool.name.as_ref()) {
                let disabled = tool_router.disable_route(tool.name);
                debug_assert!(disabled, "generated tool route must exist");
            }
        }
        assert_eq!(
            tool_router.list_all().len(),
            tool_pack.members().len(),
            "tool-pack contract drift: configured names must match generated routes"
        );
        tracing::info!(
            tool_pack = tool_pack.as_str(),
            tool_count = tool_pack.members().len(),
            "ReasonKit-think tool pack selected"
        );

        Self {
            thoughts: Arc::new(Mutex::new(thoughts_init)),
            deliberations: Arc::new(Mutex::new(deliberations_init)),
            failure_memory: Arc::new(Mutex::new(failure_memory_init)),
            session_pattern_notes: Arc::new(Mutex::new(session_pattern_notes_init)),
            backend_mode,
            tool_router,
            tool_pack,
            prompt_router: Self::prompt_router(),
            obs: Observability::new(),
        }
    }

    fn with_tool_pack_guidance(&self, text: String, tools: &[&str]) -> String {
        let unavailable = tools
            .iter()
            .filter(|tool| !self.tool_pack.contains(tool))
            .filter_map(|tool| {
                ToolPack::minimum_for(tool)
                    .map(|pack| format!("{tool} requires the {} tool pack", pack.as_str()))
            })
            .collect::<Vec<_>>();
        let guidance = if unavailable.is_empty() {
            format!(
                "Active tool pack: {}. All tools named by this prompt are available.",
                self.tool_pack.as_str()
            )
        } else {
            format!(
                "Active tool pack: {}. {}. Use run_thinking_mode for the core workflow or restart with the required REASONKIT_TOOL_PACK value.",
                self.tool_pack.as_str(),
                unavailable.join("; ")
            )
        };
        format!("{text}\n\nTool-pack guidance: {guidance}")
    }

    fn run_thinking_mode_inner(
        &self,
        input: RunThinkingModeInput,
    ) -> Result<RunThinkingModeResult, String> {
        let mut store = self
            .deliberations
            .lock()
            .map_err(|_| "deliberation store lock unavailable".to_string())?;
        let routed = route_intent(&input.intent, &store.aliases);
        let explicit_mode = input.mode.is_some();
        let requested_mode = input.mode.unwrap_or(ThinkingMode::Auto);
        let executed_mode = if matches!(requested_mode, ThinkingMode::Auto) {
            auto_executed_mode(&routed)
        } else {
            requested_mode
        };
        let selection = selected_mode_contract(requested_mode, &store.aliases, explicit_mode);
        let executed_mode_contract = thinking_mode_contract(executed_mode, &store.aliases);
        let profile = input
            .profile
            .unwrap_or_else(|| default_profile_for_thinking_mode(executed_mode));
        let goal = input.goal.clone().unwrap_or_else(|| input.intent.clone());

        let started = store.start(StartDeliberationInput {
            session_id: input.session_id.clone(),
            mode: Some(reasoning_mode_for_thinking_mode(executed_mode)),
            goal,
            constraints: input.constraints.clone(),
            profile: Some(profile),
            limits: None,
            verification_policy: input.policy_override.clone(),
        });
        let deliberation_id = started.deliberation_id.clone();
        let root_node_ids = store
            .deliberations
            .get(&deliberation_id)
            .map(|session| session.frontier.clone())
            .unwrap_or_default();

        let mut executed_tools = vec![
            "reasoning_intent_router".to_string(),
            "start_deliberation".to_string(),
        ];
        let mut verify_node_ids = root_node_ids.clone();
        let mut explore_result = None;
        let mut map_result = None;
        let mut sketch_result = None;

        if matches!(executed_mode, ThinkingMode::Explore | ThinkingMode::Map) {
            let expanded = store.expand(ExpandThoughtsInput {
                deliberation_id: deliberation_id.clone(),
                from_node_ids: root_node_ids.clone(),
                strategy: Some(ExpandStrategy::Diverse),
                count: Some(input.expand_count.unwrap_or({
                    if matches!(executed_mode, ThinkingMode::Map) {
                        5
                    } else {
                        4
                    }
                })),
            })?;
            executed_tools.push("expand_thoughts".to_string());
            let branch_node_ids = expanded
                .created_nodes
                .iter()
                .map(|node| node.node_id.clone())
                .collect::<Vec<_>>();

            let scored = store.score(ScoreThoughtsInput {
                deliberation_id: deliberation_id.clone(),
                node_ids: branch_node_ids.clone(),
                weights: None,
            })?;
            executed_tools.push("score_thoughts".to_string());

            let pruned = store.prune(PruneThoughtsInput {
                deliberation_id: deliberation_id.clone(),
                strategy: Some(PruneStrategy::Hybrid),
                beam_width: Some(input.beam_width.unwrap_or(2)),
                diversity_floor: Some(0.3),
            })?;
            executed_tools.push("prune_thoughts".to_string());
            verify_node_ids = pruned.kept_node_ids.clone();

            explore_result = Some(ExploreModeResult {
                branch_node_ids: branch_node_ids.clone(),
                scored_node_count: scored.scores.len(),
                kept_node_ids: pruned.kept_node_ids.clone(),
                pruned_node_ids: pruned.pruned_node_ids.clone(),
                pruning_rationale: pruned.prune_report.clone(),
            });

            if matches!(executed_mode, ThinkingMode::Map) {
                let link_specs = map_link_specs(&root_node_ids, &pruned.kept_node_ids);
                let mut linked_edge_ids = Vec::new();
                if !link_specs.is_empty() {
                    let linked = store.link_thoughts(LinkThoughtsInput {
                        deliberation_id: deliberation_id.clone(),
                        links: link_specs,
                    })?;
                    executed_tools.push("link_thoughts".to_string());
                    linked_edge_ids = linked
                        .created_edges
                        .iter()
                        .map(|edge| edge.edge_id.clone())
                        .collect();
                }

                let mut merge_node_ids = Vec::new();
                let mut synthesis_node_ids = Vec::new();
                if pruned.kept_node_ids.len() >= 2 {
                    let merged = store.merge_thought_branches(MergeThoughtBranchesInput {
                        deliberation_id: deliberation_id.clone(),
                        source_node_ids: pruned.kept_node_ids.clone(),
                        synthesis_hint: Some("map-mode-dependency-synthesis".to_string()),
                    })?;
                    executed_tools.push("merge_thought_branches".to_string());
                    merge_node_ids.push(merged.merged_node_id.clone());
                    verify_node_ids = merged.frontier_nodes.clone();
                }
                if !verify_node_ids.is_empty() {
                    let distilled = store.distill_thought_cluster(DistillThoughtClusterInput {
                        deliberation_id: deliberation_id.clone(),
                        source_node_ids: verify_node_ids.clone(),
                        max_bullets: Some(6),
                    })?;
                    executed_tools.push("distill_thought_cluster".to_string());
                    synthesis_node_ids.push(distilled.distilled_node_id.clone());
                    verify_node_ids = distilled.frontier_nodes.clone();
                }

                let (graph_node_ids, edge_count) = store
                    .deliberations
                    .get(&deliberation_id)
                    .map(|session| {
                        (
                            session.nodes.keys().cloned().collect::<Vec<_>>(),
                            session.edges.len(),
                        )
                    })
                    .unwrap_or_default();

                map_result = Some(MapModeResult {
                    graph_node_ids,
                    edge_count,
                    linked_edge_ids,
                    merge_node_ids,
                    synthesis_node_ids,
                });
            }
        }

        if matches!(executed_mode, ThinkingMode::Sketch) {
            let started_sot = store.start_skeleton_of_thought(StartSkeletonOfThoughtInput {
                deliberation_id: deliberation_id.clone(),
                source_node_id: root_node_ids.first().cloned(),
                num_skeletons: Some(input.expand_count.unwrap_or(4)),
                skeleton_style: Some(SkeletonStyle::MultiLens),
                suitability_policy: Some(SotSuitabilityPolicy::Conservative),
                force: input.force,
                branch_labels: None,
                auto_elaborate: Some(false),
            })?;
            executed_tools.push("start_skeleton_of_thought".to_string());
            verify_node_ids = if started_sot.skeleton_node_ids.is_empty() {
                root_node_ids.clone()
            } else {
                started_sot.skeleton_node_ids.clone()
            };

            let mut elaboration_node_ids = Vec::new();
            let mut checkpoint_id = None;
            let mut merge_node_id = None;
            if !started_sot.suitability.blocked {
                let elaborated = store.run_skeleton_elaboration(RunSkeletonElaborationInput {
                    deliberation_id: deliberation_id.clone(),
                    phase_id: started_sot.phase_id.clone(),
                    skeleton_node_ids: None,
                    elaboration_depth: Some(3),
                    max_parallel: Some(4),
                    mode: Some(SkeletonElaborationMode::HeuristicScaffold),
                    score_after: Some(true),
                    checkpoint_after: Some(true),
                    merge_after: Some(true),
                })?;
                executed_tools.push("run_skeleton_elaboration".to_string());
                elaboration_node_ids = elaborated
                    .elaboration_node_ids_by_skeleton
                    .values()
                    .flat_map(|ids| ids.iter().cloned())
                    .collect();
                checkpoint_id = elaborated.checkpoint_id.clone();
                merge_node_id = elaborated.merge_node_id.clone();
                verify_node_ids = merge_node_id
                    .clone()
                    .map(|node_id| vec![node_id])
                    .unwrap_or_else(|| {
                        if elaboration_node_ids.is_empty() {
                            started_sot.skeleton_node_ids.clone()
                        } else {
                            elaboration_node_ids.clone()
                        }
                    });
            }

            sketch_result = Some(SketchModeResult {
                phase_id: started_sot.phase_id,
                suitability: started_sot.suitability,
                skeleton_node_ids: started_sot.skeleton_node_ids,
                elaboration_node_ids,
                checkpoint_id,
                merge_node_id,
            });
        }

        if verify_node_ids.is_empty() {
            verify_node_ids = root_node_ids.clone();
        }

        let claims = run_mode_claims(executed_mode, input.claims.clone(), &input.intent);
        let verified = store.verify(VerifyThoughtsInput {
            deliberation_id: deliberation_id.clone(),
            node_ids: verify_node_ids.clone(),
            critical_claims: Vec::new(),
            claims: Some(claims),
            method: Some(VerificationMethod::Hybrid),
            policy_override: input.policy_override.clone(),
        })?;
        executed_tools.push("verify_thoughts".to_string());
        let evidence_gaps = verification_evidence_gaps(&verified.verification_matrix);

        let pipeline = store.run_pipeline(RunReasonKitPipelineInput {
            deliberation_id: deliberation_id.clone(),
            stages: None,
            profile: Some(profile),
            policy_override: input.policy_override.clone(),
        })?;
        executed_tools.push("run_reasonkit_pipeline".to_string());

        if matches!(
            executed_mode,
            ThinkingMode::Map | ThinkingMode::Sketch | ThinkingMode::Test
        ) {
            store.run_reasoning_checkpoint(RunReasoningCheckpointInput {
                deliberation_id: deliberation_id.clone(),
                label: Some(format!("{} mode gate", thinking_mode_id(executed_mode))),
                fail_threshold: Some(0.50),
            })?;
            executed_tools.push("run_reasoning_checkpoint".to_string());
        }

        let consensus = store.consensus(ConsensusAnswerInput {
            deliberation_id: deliberation_id.clone(),
            method: Some(ConsensusMethod::SelfConsistency),
            policy_override: input.policy_override.clone(),
        })?;
        executed_tools.push("consensus_answer".to_string());

        let audit = store.export_audit(ExportReasoningAuditInput {
            deliberation_id: deliberation_id.clone(),
            format: AuditFormat::Json,
            include_raw_thoughts: Some(false),
        })?;
        executed_tools.push("export_reasoning_audit".to_string());

        let quick_result = matches!(executed_mode, ThinkingMode::Quick).then(|| QuickModeResult {
            audit_summary: quick_audit_summary(
                &input.intent,
                consensus.route_decision,
                &verified.claim_status_summary,
            ),
            assumption_count: store
                .deliberations
                .get(&deliberation_id)
                .map(|session| session.assumptions.len())
                .unwrap_or_default(),
            next_evidence_needed: evidence_gaps.clone(),
        });

        let test_result = matches!(executed_mode, ThinkingMode::Test).then(|| TestModeResult {
            claim_status_summary: verified.claim_status_summary.clone(),
            evidence_gaps: evidence_gaps.clone(),
            route_decision: consensus.route_decision,
        });

        let session_snapshot = store
            .deliberations
            .get(&deliberation_id)
            .ok_or_else(|| "deliberation missing after workflow".to_string())?;
        let graph_authorship = session_authorship(session_snapshot);
        let unresolved_critical = session_snapshot
            .verification_matrix
            .iter()
            .filter(|e| {
                e.critical
                    && matches!(
                        e.status,
                        VerificationStatus::SourceConflict | VerificationStatus::DataDeficit
                    )
            })
            .count();
        let blockers = blocking_assumption_ids(session_snapshot);
        let last_tool = executed_tools.last().map(|s| s.as_str());
        let next_action = compute_next_action(
            &graph_authorship,
            &session_snapshot.frontier,
            unresolved_critical,
            &blockers,
            last_tool,
        );
        let quality = quick_quality_score(session_snapshot);
        let mode_label = thinking_mode_id(executed_mode);
        let detected_failures =
            detect_failure_patterns(mode_label, &graph_authorship, quality, unresolved_critical);
        let failure_pattern_warnings: Vec<String> = detected_failures
            .iter()
            .map(|r| format!("{}: {}", r.pattern_id, r.intervention))
            .collect();
        if let Ok(mut mem) = self.failure_memory.lock() {
            merge_failure_memory(&mut mem, detected_failures);
        }

        Ok(RunThinkingModeResult {
            intent: input.intent,
            user_mode: selection.user_mode,
            executed_mode,
            internal_method: selection.internal_method,
            mode_rationale: selection.mode_rationale,
            safety_notes: selection.safety_notes,
            estimated_cost: selection.estimated_cost,
            mode_contract: selection.mode_contract,
            executed_mode_contract,
            deliberation_id: deliberation_id.clone(),
            routed,
            executed_tools,
            verified_summary: verified.claim_status_summary,
            route_decision: consensus.route_decision,
            confidence: consensus.confidence,
            policy_blocked: consensus.policy_blocked,
            pipeline_route: pipeline.route_decision,
            audit_id: audit.audit_id,
            quick: quick_result,
            explore: explore_result,
            map: map_result,
            sketch: sketch_result,
            test: test_result,
            next_action,
            graph_authorship,
            semantic_engine: "host_agent".to_string(),
            failure_pattern_warnings,
            notes: vec![
                "run_thinking_mode orchestrates protocol steps; the host agent authors semantic content via add_thought_node."
                    .to_string(),
                "Provide caller-supplied evidence in claims for stronger Test/verification outcomes."
                    .to_string(),
                "Scaffold nodes from expand_thoughts are prompts, not final reasoning.".to_string(),
            ],
            analysis: heuristic_metadata("run_thinking_mode_heuristic", vec![deliberation_id]),
        })
    }
}

#[tool_router]
impl ThinkServer {
    #[tool(
        description = "Record one step of sequential reasoning. Optionally include available_tools and recommended_tools; recommendations are validated, not generated, by this server."
    )]
    fn sequentialthinking_tools(
        &self,
        Parameters(input): Parameters<ThoughtInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.thoughts, "thinking");
            store.add(input)
        };
        if result.invalid_recommendations.is_some() {
            self.obs
                .record_tool_latency("sequentialthinking_tools", started.elapsed());
            return json_tool_error(&result);
        }
        self.obs
            .record_tool_latency("sequentialthinking_tools", started.elapsed());
        self.persisted_success(&result)
    }

    #[tool(
        description = "Return recorded thoughts for a session. Use this to inspect or resume prior reasoning."
    )]
    fn get_thinking_history(
        &self,
        Parameters(input): Parameters<GetHistoryInput>,
    ) -> CallToolResult {
        if input.deliberation_id.is_some() {
            let store = lock_or_return!(self.deliberations, "deliberation");
            return match store.get_deliberation_history(input) {
                Ok(out) => json_tool_success(&out),
                Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
            };
        }
        let store = lock_or_return!(self.thoughts, "thinking");
        json_tool_success(&store.get_history(input))
    }

    #[tool(
        description = "Clear recorded sequential-thinking history for one session or all sessions."
    )]
    fn clear_thinking_history(
        &self,
        Parameters(input): Parameters<ClearHistoryInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let res = {
            let mut store = lock_or_return!(self.thoughts, "thinking");
            store.clear(input)
        };
        self.obs
            .record_tool_latency("clear_thinking_history", started.elapsed());
        self.persisted_success(&res)
    }

    #[tool(description = "Start a deliberate reasoning session (CoT, ToT, GoT or ReasonKit mode).")]
    fn start_deliberation(
        &self,
        Parameters(input): Parameters<StartDeliberationInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let res = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.start(input)
        };
        self.obs.record_graph_depth("start_deliberation", 1);
        self.obs
            .record_tool_latency("start_deliberation", started.elapsed());
        self.persisted_success(&res)
    }

    #[tool(description = "Set verification policy for an existing deliberation session.")]
    fn set_verification_policy(
        &self,
        Parameters(input): Parameters<SetVerificationPolicyInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.set_policy(input)
        };
        self.obs
            .record_tool_latency("set_verification_policy", started.elapsed());
        match result {
            Ok(out) => self.persisted_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Set natural-language trigger aliases used by reasoning_intent_router/autopilot."
    )]
    fn set_reasoning_aliases(
        &self,
        Parameters(input): Parameters<SetReasoningAliasesInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let res = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.set_aliases(input)
        };
        self.obs
            .record_tool_latency("set_reasoning_aliases", started.elapsed());
        self.persisted_success(&res)
    }

    #[tool(
        description = "Map normal wording (Auto, Quick, Explore, Map, Sketch, Test, verification, audit, governance) to recommended ReasonKit Think tools/prompts/resources. This does not read files; for @paths or TODO directories, gather source excerpts with host tools first."
    )]
    fn reasoning_intent_router(
        &self,
        Parameters(input): Parameters<ReasoningIntentRouterInput>,
    ) -> CallToolResult {
        let store = lock_or_return!(self.deliberations, "deliberation");
        json_tool_success(&route_intent(&input.intent, &store.aliases))
    }

    #[tool(
        description = "Compatibility Auto flow: route intent, run a safe default reasoning sequence, and return auditable outputs. Prefer run_thinking_mode for explicit Auto/Map/Sketch/Test. This tool does not inspect files, directories, URLs, or @mentions; provide source excerpts as input."
    )]
    fn reasoning_autopilot(
        &self,
        Parameters(input): Parameters<ReasoningAutopilotInput>,
    ) -> CallToolResult {
        let started_at = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            (|| -> Result<(ReasoningAutopilotResult, usize, usize), String> {
                let mode_hint = input.mode.as_deref().and_then(thinking_mode_from_text);
                let routing_intent = mode_hint
                    .map(|mode| format!("{} mode: {}", thinking_mode_id(mode), input.intent))
                    .unwrap_or_else(|| input.intent.clone());
                let mut routed = route_intent(&routing_intent, &store.aliases);
                if let Some(hint) = mode_hint {
                    let mode_id = thinking_mode_id(hint);
                    routed.user_mode = hint;
                    if !routed.inferred_modes.iter().any(|m| m == mode_id) {
                        routed.inferred_modes.push(mode_id.to_string());
                    }
                    let contract = thinking_mode_contract(hint, &store.aliases);
                    routed.internal_method = contract.internal_method.clone();
                    routed.mode_rationale = format!(
                        "Explicit mode parameter `{mode_id}` overrides heuristic router selection."
                    );
                    routed.estimated_cost = contract.estimated_cost;
                    routed.mode_contract = contract;
                }
                let quick_session = input
                    .quick_session_id
                    .unwrap_or_else(|| "autopilot-quick".to_string());

                let started = store.start(StartDeliberationInput {
                    session_id: input.session_id.clone(),
                    mode: Some(
                        if routed
                            .inferred_modes
                            .iter()
                            .any(|m| m == "got" || m == "map" || m == "sketch")
                        {
                            ReasoningMode::Got
                        } else if routed
                            .inferred_modes
                            .iter()
                            .any(|m| m == "tot" || m == "explore")
                        {
                            ReasoningMode::Tot
                        } else {
                            ReasoningMode::Reasonkit
                        },
                    ),
                    goal: input.goal.clone().unwrap_or_else(|| input.intent.clone()),
                    constraints: input.constraints.clone(),
                    profile: input.profile,
                    limits: None,
                    verification_policy: input.policy_override.clone(),
                });

                let deliberation_id = started.deliberation_id.clone();
                let mut executed = vec![
                    "reasoning_intent_router".to_string(),
                    "start_deliberation".to_string(),
                ];

                let frontier_before = store
                    .deliberations
                    .get(&deliberation_id)
                    .map(|s| s.frontier.clone())
                    .unwrap_or_default();

                let expanded = store.expand(ExpandThoughtsInput {
                    deliberation_id: deliberation_id.clone(),
                    from_node_ids: frontier_before,
                    strategy: Some(ExpandStrategy::Diverse),
                    count: Some(input.expand_count.unwrap_or(4)),
                })?;
                executed.push("expand_thoughts".to_string());
                let node_ids = expanded
                    .created_nodes
                    .iter()
                    .map(|n| n.node_id.clone())
                    .collect::<Vec<_>>();

                let scored = store.score(ScoreThoughtsInput {
                    deliberation_id: deliberation_id.clone(),
                    node_ids: node_ids.clone(),
                    weights: None,
                })?;
                executed.push("score_thoughts".to_string());

                let pruned = store.prune(PruneThoughtsInput {
                    deliberation_id: deliberation_id.clone(),
                    strategy: None,
                    beam_width: Some(input.beam_width.unwrap_or(2)),
                    diversity_floor: Some(0.3),
                })?;
                executed.push("prune_thoughts".to_string());
                let pruned_count = pruned.pruned_node_ids.len();

                let verify_nodes = if routed
                    .inferred_modes
                    .iter()
                    .any(|m| m == "got" || m == "map" || m == "sketch")
                    && pruned.kept_node_ids.len() >= 2
                {
                    let merged = store.merge_thought_branches(MergeThoughtBranchesInput {
                        deliberation_id: deliberation_id.clone(),
                        source_node_ids: pruned.kept_node_ids.clone(),
                        synthesis_hint: Some("autopilot-got-merge".to_string()),
                    })?;
                    executed.push("merge_thought_branches".to_string());
                    merged.frontier_nodes
                } else {
                    pruned.kept_node_ids.clone()
                };

                let verified = store.verify(VerifyThoughtsInput {
                    deliberation_id: deliberation_id.clone(),
                    node_ids: verify_nodes,
                    critical_claims: Vec::new(),
                    claims: Some(default_autopilot_claims(&input.intent)),
                    method: Some(VerificationMethod::Hybrid),
                    policy_override: input.policy_override.clone(),
                })?;
                executed.push("verify_thoughts".to_string());

                let pipeline = store.run_pipeline(RunReasonKitPipelineInput {
                    deliberation_id: deliberation_id.clone(),
                    stages: None,
                    profile: input.profile,
                    policy_override: input.policy_override.clone(),
                })?;
                executed.push("run_reasonkit_pipeline".to_string());

                let consensus = store.consensus(ConsensusAnswerInput {
                    deliberation_id: deliberation_id.clone(),
                    method: Some(ConsensusMethod::SelfConsistency),
                    policy_override: input.policy_override,
                })?;
                executed.push("consensus_answer".to_string());

                let audit = store.export_audit(ExportReasoningAuditInput {
                    deliberation_id: deliberation_id.clone(),
                    format: AuditFormat::Json,
                    include_raw_thoughts: Some(true),
                })?;
                executed.push("export_reasoning_audit".to_string());

                // Include quick-mode cleanup recommendation in autopilot output.
                executed.push("clear_thinking_history".to_string());

                let graph_depth = store.graph_depth(&deliberation_id).unwrap_or(0);
                Ok((
                    ReasoningAutopilotResult {
                        intent: input.intent.clone(),
                        user_mode: routed.user_mode,
                        internal_method: routed.internal_method.clone(),
                        mode_rationale: routed.mode_rationale.clone(),
                        safety_notes: routed.safety_notes.clone(),
                        estimated_cost: routed.estimated_cost,
                        mode_contract: routed.mode_contract.clone(),
                        quick_session_id: quick_session,
                        deliberation_id: deliberation_id.clone(),
                        routed,
                        executed_tools: executed,
                        score_summary_count: scored.scores.len(),
                        verified_summary: verified.claim_status_summary,
                        route_decision: consensus.route_decision,
                        confidence: consensus.confidence,
                        policy_blocked: consensus.policy_blocked,
                        pipeline_route: pipeline.route_decision,
                        audit_id: audit.audit_id,
                        notes: autopilot_notes(input.mode.as_deref(), mode_hint),
                        analysis: heuristic_metadata(
                            "reasoning_autopilot_heuristic",
                            vec![deliberation_id],
                        ),
                    },
                    graph_depth,
                    pruned_count,
                ))
            })()
        };

        self.obs
            .record_tool_latency("reasoning_autopilot", started_at.elapsed());
        match result {
            Ok((out, graph_depth, pruned_count)) => {
                self.obs
                    .record_graph_depth("reasoning_autopilot", graph_depth);
                self.obs
                    .record_pruned_nodes("reasoning_autopilot", pruned_count);
                self.persisted_success(&out)
            }
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Run one user-facing Thinking Mode (Auto, Quick, Explore, Map, Sketch, Test) as a complete audited workflow. Auto is the default adaptive router; outputs include mode contract, executed tools, verification summary, route decision, and mode-specific result fields. It reasons over supplied input only; read files/URLs with host tools first."
    )]
    fn run_thinking_mode(
        &self,
        Parameters(input): Parameters<RunThinkingModeInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = self.run_thinking_mode_inner(input);
        self.obs
            .record_tool_latency("run_thinking_mode", started.elapsed());
        match result {
            Ok(out) => {
                for _ in 0..out.verified_summary.verified {
                    self.obs.record_verification_outcome("verified");
                }
                for _ in 0..out.verified_summary.source_conflict {
                    self.obs.record_verification_outcome("source_conflict");
                }
                for _ in 0..out.verified_summary.data_deficit {
                    self.obs.record_verification_outcome("data_deficit");
                }
                if let Some(explore) = &out.explore {
                    self.obs
                        .record_pruned_nodes("run_thinking_mode", explore.pruned_node_ids.len());
                }
                if let Some(sketch) = &out.sketch {
                    self.obs.record_sot_suitability(
                        sketch.suitability.decision,
                        sketch.suitability.blocked,
                    );
                    self.obs
                        .record_sot_skeletons_created(sketch.skeleton_node_ids.len());
                    self.obs
                        .record_sot_elaborations_created(sketch.elaboration_node_ids.len());
                }
                self.persisted_success(&out)
            }
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Create heuristic frontier branch candidates and label provenance; no LLM provider is invoked."
    )]
    fn expand_thoughts(
        &self,
        Parameters(input): Parameters<ExpandThoughtsInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            let result = store.expand(input);
            let depth = result
                .as_ref()
                .ok()
                .and_then(|out| store.graph_depth(&out.deliberation_id));
            (result, depth)
        };
        self.obs
            .record_tool_latency("expand_thoughts", started.elapsed());
        match result {
            (Ok(out), depth) => {
                if let Some(depth) = depth {
                    self.obs.record_graph_depth("expand_thoughts", depth);
                }
                self.persisted_success(&out)
            }
            (Err(err), _) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Start a routed Skeleton-of-Thought phase. Runs a conservative suitability gate, creates skeleton scaffold nodes when appropriate, records phase provenance, and never invokes a fake model-backed provider."
    )]
    fn start_skeleton_of_thought(
        &self,
        Parameters(input): Parameters<StartSkeletonOfThoughtInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            let result = store.start_skeleton_of_thought(input);
            let depth = result
                .as_ref()
                .ok()
                .and_then(|out| store.graph_depth(&out.deliberation_id));
            (result, depth)
        };
        self.obs
            .record_tool_latency("start_skeleton_of_thought", started.elapsed());
        self.obs
            .record_sot_phase_latency("start_skeleton_of_thought", started.elapsed());
        match result {
            (Ok(out), depth) => {
                self.obs
                    .record_sot_suitability(out.suitability.decision, out.suitability.blocked);
                self.obs
                    .record_sot_skeletons_created(out.skeleton_node_ids.len());
                if let Some(depth) = depth {
                    self.obs
                        .record_graph_depth("start_skeleton_of_thought", depth);
                }
                self.persisted_success(&out)
            }
            (Err(err), _) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Elaborate Skeleton-of-Thought skeletons into bounded scaffold nodes or prompt packs. Model-backed mode fails closed until a real provider binding exists."
    )]
    fn run_skeleton_elaboration(
        &self,
        Parameters(input): Parameters<RunSkeletonElaborationInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let requested_parallelism = input.max_parallel.unwrap_or(0).max(0) as usize;
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            let result = store.run_skeleton_elaboration(input);
            let depth = result
                .as_ref()
                .ok()
                .and_then(|out| store.graph_depth(&out.deliberation_id));
            (result, depth)
        };
        self.obs
            .record_tool_latency("run_skeleton_elaboration", started.elapsed());
        self.obs
            .record_sot_phase_latency("run_skeleton_elaboration", started.elapsed());
        if requested_parallelism > 0 {
            self.obs
                .record_sot_parallelism_requested(requested_parallelism);
        }
        match result {
            (Ok(out), depth) => {
                let elaboration_count = out
                    .elaboration_node_ids_by_skeleton
                    .values()
                    .map(Vec::len)
                    .sum();
                self.obs.record_sot_elaborations_created(elaboration_count);
                if requested_parallelism == 0 {
                    self.obs
                        .record_sot_parallelism_requested(out.prompt_pack.len().min(4));
                }
                if let Some(depth) = depth {
                    self.obs
                        .record_graph_depth("run_skeleton_elaboration", depth);
                }
                self.persisted_success(&out)
            }
            (Err(err), _) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Compute deterministic heuristic scores across weighted proxy dimensions."
    )]
    fn score_thoughts(&self, Parameters(input): Parameters<ScoreThoughtsInput>) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.score(input)
        };
        self.obs
            .record_tool_latency("score_thoughts", started.elapsed());
        match result {
            Ok(out) => self.persisted_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Configure the scoring rubric for a deliberation session. Set dimension weights \
to prioritize what matters for your problem type. Weights are normalized automatically.\n\
\n\
Preset shortcuts: \"creative\" (novelty-heavy), \"analytical\" (coherence+evidence), \
\"decision\" (evidence+certainty), \"research\" (evidence-heavy), \"balanced\" (default).\n\
\n\
Pass reset=true to revert to global defaults. Returns effective_weights showing \
exactly what weights are active after normalization."
    )]
    fn set_scoring_rubric(
        &self,
        Parameters(input): Parameters<SetScoringRubricInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.set_rubric(input)
        };
        self.obs
            .record_tool_latency("set_scoring_rubric", started.elapsed());
        match result {
            Ok(out) => self.persisted_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(description = "Prune thought frontier with beam and diversity constraints.")]
    fn prune_thoughts(&self, Parameters(input): Parameters<PruneThoughtsInput>) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.prune(input)
        };
        self.obs
            .record_tool_latency("prune_thoughts", started.elapsed());
        match result {
            Ok(out) => {
                self.obs
                    .record_pruned_nodes("prune_thoughts", out.pruned_node_ids.len());
                self.persisted_success(&out)
            }
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Declare typed edges between existing thought nodes (GoT: supports, conflicts, depends_on, refines). Rejects cycles on strict edges."
    )]
    fn link_thoughts(&self, Parameters(input): Parameters<LinkThoughtsInput>) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            let result = store.link_thoughts(input);
            let depth = result
                .as_ref()
                .ok()
                .and_then(|out| store.graph_depth(&out.deliberation_id));
            (result, depth)
        };
        self.obs
            .record_tool_latency("link_thoughts", started.elapsed());
        match result {
            (Ok(out), depth) => {
                if let Some(depth) = depth {
                    self.obs.record_graph_depth("link_thoughts", depth);
                }
                self.persisted_success(&out)
            }
            (Err(err), _) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Merge multiple branch nodes into one synthesized thought; emits supports edges and resets frontier to the merged node."
    )]
    fn merge_thought_branches(
        &self,
        Parameters(input): Parameters<MergeThoughtBranchesInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            let result = store.merge_thought_branches(input);
            let depth = result
                .as_ref()
                .ok()
                .and_then(|out| store.graph_depth(&out.deliberation_id));
            (result, depth)
        };
        self.obs
            .record_tool_latency("merge_thought_branches", started.elapsed());
        match result {
            (Ok(out), depth) => {
                if let Some(depth) = depth {
                    self.obs.record_graph_depth("merge_thought_branches", depth);
                }
                self.persisted_success(&out)
            }
            (Err(err), _) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Distill a cluster of thoughts into a compact bullet summary node with depends_on edges to sources."
    )]
    fn distill_thought_cluster(
        &self,
        Parameters(input): Parameters<DistillThoughtClusterInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            let result = store.distill_thought_cluster(input);
            let depth = result
                .as_ref()
                .ok()
                .and_then(|out| store.graph_depth(&out.deliberation_id));
            (result, depth)
        };
        self.obs
            .record_tool_latency("distill_thought_cluster", started.elapsed());
        match result {
            (Ok(out), depth) => {
                if let Some(depth) = depth {
                    self.obs
                        .record_graph_depth("distill_thought_cluster", depth);
                }
                self.persisted_success(&out)
            }
            (Err(err), _) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Apply a feedback-loop refinement to a specific thought. Generates a new node reflecting the critique, and enforces a `refines` edge."
    )]
    fn refine_thoughts(
        &self,
        Parameters(input): Parameters<RefineThoughtsInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            let result = store.refine_thoughts(input);
            let depth = result
                .as_ref()
                .ok()
                .and_then(|out| store.graph_depth(&out.deliberation_id));
            (result, depth)
        };
        self.obs
            .record_tool_latency("refine_thoughts", started.elapsed());
        match result {
            (Ok(out), depth) => {
                if let Some(depth) = depth {
                    self.obs.record_graph_depth("refine_thoughts", depth);
                }
                self.persisted_success(&out)
            }
            (Err(err), _) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Directly inject an agent-authored thought node into the reasoning graph. Place your own reasoning content into the deliberation DAG, optionally linking it to a parent node with a typed edge (supports, conflicts, depends_on, refines). Returns the new node_id so you can chain further tool calls (score_thoughts, link_thoughts, verify_thoughts, etc.)."
    )]
    fn add_thought_node(
        &self,
        Parameters(input): Parameters<AddThoughtNodeInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            let result = store.add_thought_node(input);
            let depth = result
                .as_ref()
                .ok()
                .and_then(|out| store.graph_depth(&out.deliberation_id));
            (result, depth)
        };
        self.obs
            .record_tool_latency("add_thought_node", started.elapsed());
        match result {
            (Ok(out), depth) => {
                if let Some(depth) = depth {
                    self.obs.record_graph_depth("add_thought_node", depth);
                }
                self.persisted_success(&out)
            }
            (Err(err), _) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Record a ReAct action node (planned tool invocation) in the deliberation graph. Pair with record_reasoning_observation after the host agent executes the tool."
    )]
    fn record_reasoning_action(
        &self,
        Parameters(input): Parameters<RecordReasoningActionInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.record_reasoning_action(input)
        };
        self.obs
            .record_tool_latency("record_reasoning_action", started.elapsed());
        match result {
            Ok(out) => self.persisted_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Record a ReAct observation node linked to a prior action node. Use after executing the action with host tools."
    )]
    fn record_reasoning_observation(
        &self,
        Parameters(input): Parameters<RecordReasoningObservationInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.record_reasoning_observation(input)
        };
        self.obs
            .record_tool_latency("record_reasoning_observation", started.elapsed());
        match result {
            Ok(out) => self.persisted_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Structural MCTS path recommendation over existing scored nodes (no LLM rollouts). Use after score_thoughts to pick a high-UCB branch path."
    )]
    fn mcts_select_path(
        &self,
        Parameters(input): Parameters<MctsSelectPathInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let store = lock_or_return!(self.deliberations, "deliberation");
            store.mcts_select_path(input)
        };
        self.obs
            .record_tool_latency("mcts_select_path", started.elapsed());
        match result {
            Ok(out) => json_tool_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Query cross-session failure-mode memory (scaffold-only frontiers, low quality, unresolved verification). Returns interventions for the host agent."
    )]
    fn query_failure_memory(
        &self,
        Parameters(input): Parameters<QueryFailureMemoryInput>,
    ) -> CallToolResult {
        let mem = lock_or_return!(self.failure_memory, "failure_memory");
        let limit = sanitize_limit(i64::from(input.limit.unwrap_or(20)), 1, 100);
        let mode_filter = input.mode.as_deref();
        let mut patterns: Vec<FailureModeRecord> = mem.values().cloned().collect();
        if let Some(mode) = mode_filter {
            patterns.retain(|p| p.mode.eq_ignore_ascii_case(mode));
        }
        patterns.sort_by_key(|b| std::cmp::Reverse(b.occurrence_count));
        patterns.truncate(limit);
        let coaching: Vec<String> = patterns
            .iter()
            .map(|p| {
                format!(
                    "[{}] {} (×{})",
                    p.pattern_id, p.intervention, p.occurrence_count
                )
            })
            .collect();
        json_tool_success(&QueryFailureMemoryResult {
            patterns,
            coaching,
            semantic_engine: "host_agent".to_string(),
        })
    }

    #[tool(
        description = "Get next_action coaching, graph authorship stats, and failure warnings for an active deliberation without running a full thinking mode."
    )]
    fn get_reasoning_coaching(
        &self,
        Parameters(input): Parameters<GetReasoningCoachingInput>,
    ) -> CallToolResult {
        let result = {
            let store = lock_or_return!(self.deliberations, "deliberation");
            store.session_coaching(&input.deliberation_id, None)
        };
        match result {
            Ok((next_action, authorship, failure_pattern_warnings)) => {
                json_tool_success(&GetReasoningCoachingResult {
                    deliberation_id: input.deliberation_id,
                    next_action,
                    authorship,
                    failure_pattern_warnings,
                    semantic_engine: "host_agent".to_string(),
                })
            }
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Apply an algorithm template (Binary Search, Divide-and-Conquer, Proof by Contradiction, Induction, Means-Ends Analysis, or Dynamic Programming) to structure reasoning within a deliberation. Generates template-specific nodes with ordered execution constraints (depends_on edges) to scaffold rigorous computational thinking.\n\nEach template constrains the deliberation DAG to follow known algorithmic patterns. For example, Binary Search creates nodes for lower_bound, upper_bound, midpoint_probe, and predicate evaluation in strict sequence. Divide-and-Conquer creates subproblem nodes and a final merge node.\n\nUse auto_expand=true to automatically expand the template to generate all template nodes; set to false to generate only the root template node and let the agent expand incrementally via expand_thoughts."
    )]
    fn apply_algorithm_template(
        &self,
        Parameters(input): Parameters<ApplyAlgorithmTemplateInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            let result = store.apply_algorithm_template(input);
            let depth = result
                .as_ref()
                .ok()
                .and_then(|out| store.graph_depth(&out.deliberation_id));
            (result, depth)
        };
        self.obs
            .record_tool_latency("apply_algorithm_template", started.elapsed());
        match result {
            (Ok(out), depth) => {
                if let Some(depth) = depth {
                    self.obs
                        .record_graph_depth("apply_algorithm_template", depth);
                }
                self.persisted_success(&out)
            }
            (Err(err), _) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Record an explicit assumption in the deliberation ledger. Use this for premises, constraints, and hidden dependencies that should gate convergence until verified or resolved."
    )]
    fn record_assumption(
        &self,
        Parameters(input): Parameters<RecordAssumptionInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.record_assumption(input)
        };
        self.obs
            .record_tool_latency("record_assumption", started.elapsed());
        match result {
            Ok(out) => self.persisted_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Update an assumption's status, evidence, or notes. Critical unresolved assumptions block fail-closed consensus and convergence."
    )]
    fn set_assumption_status(
        &self,
        Parameters(input): Parameters<SetAssumptionStatusInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.set_assumption_status(input)
        };
        self.obs
            .record_tool_latency("set_assumption_status", started.elapsed());
        match result {
            Ok(out) => self.persisted_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Replay a deliberation as an ordered trace of nodes, assumptions, verification entries, and route decisions."
    )]
    fn replay_reasoning_session(
        &self,
        Parameters(input): Parameters<ReplayReasoningSessionInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let store = lock_or_return!(self.deliberations, "deliberation");
            store.replay_reasoning_session(input)
        };
        self.obs
            .record_tool_latency("replay_reasoning_session", started.elapsed());
        match result {
            Ok(out) => json_tool_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Run a convergence gate over the graph, assumptions, verification matrix, and quality proxies. Creates a convergence summary node only when blockers are cleared."
    )]
    fn converge_reasoning(
        &self,
        Parameters(input): Parameters<ConvergeReasoningInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            let result = store.converge_reasoning(input);
            let depth = result
                .as_ref()
                .ok()
                .and_then(|out| store.graph_depth(&out.deliberation_id));
            (result, depth)
        };
        self.obs
            .record_tool_latency("converge_reasoning", started.elapsed());
        match result {
            (Ok(out), depth) => {
                if let Some(depth) = depth {
                    self.obs.record_graph_depth("converge_reasoning", depth);
                }
                self.persisted_success(&out)
            }
            (Err(err), _) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Apply a named reasoning pattern (Socratic, scientific method, systems map, debugging, optimization, dialectical, code reasoning) and optionally create pattern prompt nodes."
    )]
    fn apply_reasoning_pattern(
        &self,
        Parameters(input): Parameters<ApplyReasoningPatternInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            let result = store.apply_reasoning_pattern(input);
            let depth = result
                .as_ref()
                .ok()
                .and_then(|out| store.graph_depth(&out.deliberation_id));
            (result, depth)
        };
        self.obs
            .record_tool_latency("apply_reasoning_pattern", started.elapsed());
        match result {
            (Ok(out), depth) => {
                if let Some(depth) = depth {
                    self.obs
                        .record_graph_depth("apply_reasoning_pattern", depth);
                }
                self.persisted_success(&out)
            }
            (Err(err), _) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Classify claims against caller-supplied evidence using CoVe/triangulation-style policy checks."
    )]
    fn verify_thoughts(
        &self,
        Parameters(input): Parameters<VerifyThoughtsInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.verify(input)
        };
        self.obs
            .record_tool_latency("verify_thoughts", started.elapsed());
        match result {
            Ok(out) => {
                for entry in &out.verification_matrix {
                    let status = match entry.status {
                        VerificationStatus::Verified => "verified",
                        VerificationStatus::SourceConflict => "source_conflict",
                        VerificationStatus::DataDeficit => "data_deficit",
                    };
                    self.obs.record_verification_outcome(status);
                }
                self.persisted_success(&out)
            }
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Build heuristic consensus answer with policy-gated route decision and provenance metadata."
    )]
    fn consensus_answer(
        &self,
        Parameters(input): Parameters<ConsensusAnswerInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.consensus(input)
        };
        self.obs
            .record_tool_latency("consensus_answer", started.elapsed());
        match result {
            Ok(out) => {
                let persist_error = self.save_state().err();
                if out.policy_blocked {
                    consensus_blocked_tool_result(&out)
                } else if let Some(err) = persist_error {
                    json_tool_error(&ErrorEnvelope::new("persistence_error", err, true))
                } else {
                    json_tool_success(&out)
                }
            }
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Execute heuristic ReasonKit governance stage markers and route calibration for a deliberation."
    )]
    fn run_reasonkit_pipeline(
        &self,
        Parameters(input): Parameters<RunReasonKitPipelineInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.run_pipeline(input)
        };
        self.obs
            .record_tool_latency("run_reasonkit_pipeline", started.elapsed());
        match result {
            Ok(out) => self.persisted_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Run and persist a reasoning quality checkpoint. Returns route guidance and blockers before consensus or convergence."
    )]
    fn run_reasoning_checkpoint(
        &self,
        Parameters(input): Parameters<RunReasoningCheckpointInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.run_reasoning_checkpoint(input)
        };
        self.obs
            .record_tool_latency("run_reasoning_checkpoint", started.elapsed());
        match result {
            Ok(out) => self.persisted_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Plan a stage-aware sequence of ReasonKit Think tool calls for an objective. This returns templates; it does not execute the tools."
    )]
    fn plan_tool_sequence(
        &self,
        Parameters(input): Parameters<PlanToolSequenceInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let store = lock_or_return!(self.deliberations, "deliberation");
            store.plan_tool_sequence(input)
        };
        self.obs
            .record_tool_latency("plan_tool_sequence", started.elapsed());
        match result {
            Ok(out) => json_tool_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Export a memory-ready reasoning snapshot. Non-local sinks are explicit unavailable boundaries unless a real external memory binding is configured by the caller."
    )]
    fn export_memory_snapshot(
        &self,
        Parameters(input): Parameters<ExportMemorySnapshotInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let store = lock_or_return!(self.deliberations, "deliberation");
            store.export_memory_snapshot(input)
        };
        self.obs
            .record_tool_latency("export_memory_snapshot", started.elapsed());
        match result {
            Ok(out) => json_tool_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Export the canonical reasoning audit payload plus a deterministic JSON or Markdown artifact. Raw thought content is omitted unless explicitly requested."
    )]
    fn export_reasoning_audit(
        &self,
        Parameters(input): Parameters<ExportReasoningAuditInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let store = lock_or_return!(self.deliberations, "deliberation");
            store.export_audit(input)
        };
        self.obs
            .record_tool_latency("export_reasoning_audit", started.elapsed());
        match result {
            Ok(out) => json_tool_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Evaluate the metacognitive quality of a deliberation session. Detects cognitive biases (anchoring, confirmation, availability heuristic, bandwagon, premature closure, false dichotomy, overconfidence), identifies blind spots in reasoning coverage, computes an overall quality score (0–1), assigns a quality tier (Excellent/Good/Adequate/Poor/Inadequate), and returns prioritised recommendations for next steps. Use this after scoring to audit reasoning health before consensus."
    )]
    fn evaluate_reasoning_quality(
        &self,
        Parameters(input): Parameters<EvaluateReasoningQualityInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let result = {
            let store = lock_or_return!(self.deliberations, "deliberation");
            store.evaluate_reasoning_quality(input)
        };
        self.obs
            .record_tool_latency("evaluate_reasoning_quality", started.elapsed());
        match result {
            Ok(out) => json_tool_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Fetch and extract one web source through reasonkit-web (HTTP sidecar) with caching and quality metadata."
    )]
    fn web_research_fetch(
        &self,
        Parameters(input): Parameters<WebResearchFetchInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let payload = json!({
            "url": input.url,
            "selector": input.selector,
            "include_links": input.include_links.unwrap_or(false),
            "include_metadata": input.include_metadata.unwrap_or(true),
            "use_cache": input.use_cache.unwrap_or(true),
            "cache_ttl_secs": input.cache_ttl_secs,
            "max_content_chars": input.max_content_chars,
        });
        let result = Self::web_research_post("/api/v1/research/fetch", &payload)
            .map(Self::web_research_extract_data)
            .map(|data| WebResearchFetchResult {
                base_url: Self::web_research_base_url(),
                payload: data,
            });
        self.obs
            .record_tool_latency("web_research_fetch", started.elapsed());
        match result {
            Ok(out) => json_tool_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::new("web_research_error", err, true)),
        }
    }

    #[tool(
        description = "Run triangulated web research through reasonkit-web and return scored/verified source bundles."
    )]
    fn web_research_triangulate(
        &self,
        Parameters(input): Parameters<WebResearchTriangulateInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let payload = json!({
            "query": input.query,
            "urls": input.urls,
            "preset": input.preset,
            "min_sources": input.min_sources,
            "max_sources": input.max_sources,
            "fetch_missing": input.fetch_missing.unwrap_or(true),
            "include_snippets": input.include_snippets,
            "max_snippet_length": input.max_snippet_length,
            "require_https": input.require_https,
            "min_agreement_ratio": input.min_agreement_ratio,
            "sources": input.sources,
        });
        let result = Self::web_research_post("/api/v1/research/triangulate", &payload)
            .map(Self::web_research_extract_data)
            .map(|data| WebResearchTriangulateResult {
                base_url: Self::web_research_base_url(),
                payload: data,
            });
        self.obs
            .record_tool_latency("web_research_triangulate", started.elapsed());
        match result {
            Ok(out) => json_tool_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::new("web_research_error", err, true)),
        }
    }

    #[tool(
        description = "Gather web evidence via reasonkit-web and immediately run verify_thoughts with mapped evidence tiers/groups."
    )]
    fn web_research_verify(
        &self,
        Parameters(input): Parameters<WebResearchVerifyInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let payload = json!({
            "query": input.query,
            "urls": input.urls,
            "preset": input.preset,
            "min_sources": input.min_sources,
            "max_sources": input.max_sources,
            "fetch_missing": true,
            "include_snippets": true,
        });
        let triangulated = match Self::web_research_post("/api/v1/research/triangulate", &payload)
            .map(Self::web_research_extract_data)
        {
            Ok(value) => value,
            Err(err) => {
                self.obs
                    .record_tool_latency("web_research_verify", started.elapsed());
                return json_tool_error(&ErrorEnvelope::new("web_research_error", err, true));
            }
        };

        let evidence = triangulated
            .get("sources")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|source| {
                let url = source.get("url").and_then(Value::as_str)?.to_string();
                let supports_claim = source.get("supports_claim").and_then(Value::as_bool);
                let relevance_score = source
                    .get("relevance_score")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let tier_raw = source
                    .get("quality")
                    .and_then(|quality| quality.get("tier"))
                    .and_then(Value::as_str);
                let supports = supports_claim.unwrap_or(false);
                let contradictory = supports_claim == Some(false);
                Some(EvidenceItem {
                    source: url.clone(),
                    tier: Self::map_source_tier(tier_raw),
                    independence_group: Self::infer_independence_group(&url),
                    supports,
                    contradictory,
                    unambiguous: relevance_score >= 0.7,
                })
            })
            .collect::<Vec<_>>();

        let verification_result = {
            let mut store = lock_or_return!(self.deliberations, "deliberation");
            store.verify(VerifyThoughtsInput {
                deliberation_id: input.deliberation_id.clone(),
                node_ids: input.node_ids.clone(),
                critical_claims: Vec::new(),
                claims: Some(vec![VerifyClaimInput {
                    text: input.query.clone(),
                    critical: input.critical.unwrap_or(true),
                    evidence,
                }]),
                method: Some(VerificationMethod::Hybrid),
                policy_override: input.policy_override.clone(),
            })
        };
        self.obs
            .record_tool_latency("web_research_verify", started.elapsed());
        match verification_result {
            Ok(verification) => {
                let out = WebResearchVerifyResult {
                    base_url: Self::web_research_base_url(),
                    triangulation: triangulated,
                    verification,
                };
                self.persisted_success(&out)
            }
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Enqueue asynchronous web triangulation in reasonkit-web and return a task id for polling."
    )]
    fn web_research_enqueue(
        &self,
        Parameters(input): Parameters<WebResearchTriangulateInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let payload = json!({
            "query": input.query,
            "urls": input.urls,
            "preset": input.preset,
            "min_sources": input.min_sources,
            "max_sources": input.max_sources,
            "fetch_missing": input.fetch_missing.unwrap_or(true),
            "include_snippets": input.include_snippets,
            "max_snippet_length": input.max_snippet_length,
            "require_https": input.require_https,
            "min_agreement_ratio": input.min_agreement_ratio,
            "sources": input.sources,
        });
        let result = Self::web_research_post("/api/v1/research/tasks", &payload)
            .map(Self::web_research_extract_data)
            .map(|data| WebResearchTaskResult {
                base_url: Self::web_research_base_url(),
                payload: data,
            });
        self.obs
            .record_tool_latency("web_research_enqueue", started.elapsed());
        match result {
            Ok(out) => json_tool_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::new("web_research_error", err, true)),
        }
    }

    #[tool(description = "Read asynchronous web triangulation task status from reasonkit-web.")]
    fn web_research_task_status(
        &self,
        Parameters(input): Parameters<WebResearchTaskStatusInput>,
    ) -> CallToolResult {
        let started = std::time::Instant::now();
        let path = format!("/api/v1/research/tasks/{}", input.task_id);
        let result = Self::web_research_get(&path)
            .map(Self::web_research_extract_data)
            .map(|data| WebResearchTaskResult {
                base_url: Self::web_research_base_url(),
                payload: data,
            });
        self.obs
            .record_tool_latency("web_research_task_status", started.elapsed());
        match result {
            Ok(out) => json_tool_success(&out),
            Err(err) => json_tool_error(&ErrorEnvelope::new("web_research_error", err, true)),
        }
    }

    #[tool(description = "List available reasoning resources exposed by this server.")]
    fn list_reasoning_resources(&self) -> CallToolResult {
        let resources = reasoning_resource_uris();
        json_tool_success(&json!({ "resources": resources }))
    }

    #[tool(description = "Read a reasoning resource payload by URI.")]
    fn read_reasoning_resource(
        &self,
        Parameters(input): Parameters<ReadReasoningResourceInput>,
    ) -> CallToolResult {
        if input.uri == "reasoning://telemetry/summary" {
            return json_tool_success(&self.obs.snapshot());
        }
        if input.uri == "reasoning://config/providers" {
            return json_tool_success(&provider_capabilities());
        }
        if input.uri == "reasoning://config/tool-packs" {
            return json_tool_success(&tool_pack_resource(self.tool_pack));
        }
        if input.uri == "reasoning://config/web-research" {
            return json_tool_success(&json!({
                "base_url": Self::web_research_base_url(),
                "timeout_secs": Self::web_research_timeout_secs(),
                "retry_attempts": Self::web_research_retry_attempts(),
                "retry_backoff_ms": Self::web_research_backoff_ms(),
                "token_configured": std::env::var("REASONKIT_WEB_BEARER_TOKEN")
                    .map(|token| !token.trim().is_empty())
                    .unwrap_or(false),
                "endpoints": [
                    "/api/v1/research/fetch",
                    "/api/v1/research/triangulate",
                    "/api/v1/research/tasks",
                    "/api/v1/research/cache"
                ]
            }));
        }
        if input.uri == "reasoning://config/transports" {
            return json_tool_success(&transport_capabilities());
        }
        if input.uri == "reasoning://patterns" {
            return json_tool_success(&reasoning_patterns_resource());
        }
        if input.uri == "reasoning://memory/sinks" {
            return json_tool_success(&memory_sinks_resource());
        }
        let store = lock_or_return!(self.deliberations, "deliberation");
        match read_reasoning_resource_payload(&store, &input.uri, self.tool_pack) {
            Ok(payload) => json_tool_success(&payload),
            Err(err) => json_tool_error(&ErrorEnvelope::from_store_error(err)),
        }
    }

    #[tool(
        description = "Compatibility-only experimental memory query. No production provider is bound, so this tool fails closed with experimental_memory_unavailable and performs no retrieval."
    )]
    fn think_query(&self, Parameters(_input): Parameters<ThinkQueryInput>) -> CallToolResult {
        let started = std::time::Instant::now();
        self.obs
            .record_tool_latency("think_query", started.elapsed());
        json_tool_error(&ErrorEnvelope::new(
            "experimental_memory_unavailable",
            "think_query has no bound production memory provider; no retrieval was performed",
            false,
        ))
    }
}

#[prompt_router]
impl ThinkServer {
    #[prompt(
        name = "sequential-thinking-guidance",
        description = "Use sequentialthinking_tools as a lightweight scratchpad without pretending it performs reasoning for you."
    )]
    fn sequential_thinking_guidance(
        &self,
        Parameters(input): Parameters<GuidancePromptInput>,
    ) -> GetPromptResult {
        let mut lines = vec![
            "Use sequentialthinking_tools only for problems that genuinely benefit from explicit multi-step reasoning.".to_string(),
            "Keep each thought short. Revise or branch when new evidence changes the plan.".to_string(),
            "If recommending tools, pass available_tools and recommended_tools so the server can validate names.".to_string(),
            "Do not claim the server chose the tools; the model authored the plan and the server tracked it.".to_string(),
        ];
        if let Some(problem) = input.problem {
            lines.push(format!("Problem: {problem}"));
        }
        let text = self.with_tool_pack_guidance(lines.join("\n"), &["sequentialthinking_tools"]);
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
    }

    #[prompt(
        name = "tot-planner-guidance",
        description = "Guide branch/score/prune deliberate ToT planning."
    )]
    fn tot_planner_guidance(
        &self,
        Parameters(input): Parameters<GuidancePromptInput>,
    ) -> GetPromptResult {
        let problem = input
            .problem
            .unwrap_or_else(|| "No problem provided.".to_string());
        let text = format!(
            "Plan with explicit branches.\n1) Create 3-5 candidate branches.\n2) Score each on correctness, risk, and evidence.\n3) Prune weak branches but preserve diversity.\n4) Verify critical claims before final answer.\nProblem: {problem}"
        );
        let text = self.with_tool_pack_guidance(
            text,
            &[
                "expand_thoughts",
                "score_thoughts",
                "prune_thoughts",
                "verify_thoughts",
            ],
        );
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
    }

    #[prompt(
        name = "skeleton-of-thought-pack",
        description = "Use routed Skeleton-of-Thought only for multi-aspect problems with independent elaboration branches."
    )]
    fn skeleton_of_thought_pack(
        &self,
        Parameters(input): Parameters<GuidancePromptInput>,
    ) -> GetPromptResult {
        let problem = input
            .problem
            .unwrap_or_else(|| "Current multi-aspect problem".to_string());
        let text = format!(
            "Use Skeleton-of-Thought only when the answer can be decomposed into independent points or lenses.\n\
1) Call start_skeleton_of_thought first; respect an unsuitable decision unless force is explicit.\n\
2) Keep skeletons short, mutually distinct, and tagged by phase.\n\
3) Elaborate each skeleton without leaking content from other skeletons.\n\
4) Treat heuristic scaffold nodes as prompts, not semantic reasoning.\n\
5) Score, verify critical claims, run a checkpoint, then converge with GoT merge/distill before consensus.\n\
Problem: {problem}"
        );
        let text = self.with_tool_pack_guidance(
            text,
            &[
                "start_skeleton_of_thought",
                "run_skeleton_elaboration",
                "add_thought_node",
                "score_thoughts",
                "verify_thoughts",
                "run_reasoning_checkpoint",
                "converge_reasoning",
                "consensus_answer",
            ],
        );
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
    }

    #[prompt(
        name = "diverse-lens-pack",
        description = "Run diverse-thinking cognitive lenses for robust ideation."
    )]
    fn diverse_lens_pack(
        &self,
        Parameters(input): Parameters<GuidancePromptInput>,
    ) -> GetPromptResult {
        let text = format!(
            "Apply these lenses independently then synthesize: Optimist, Pessimist, Systems Thinker, Empiricist, Contrarian, Security Adversary, Simplifier.\nTopic: {}",
            input.problem.unwrap_or_else(|| "General topic".to_string())
        );
        let text = self.with_tool_pack_guidance(text, &["add_thought_node"]);
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
    }

    #[prompt(
        name = "verification-pack",
        description = "CoVe-style verification sequence prompt."
    )]
    fn verification_pack(
        &self,
        Parameters(input): Parameters<GuidancePromptInput>,
    ) -> GetPromptResult {
        let text = format!(
            "Use Chain-of-Verification: draft -> verification questions -> independent answers -> revised final.\nTarget: {}",
            input.problem.unwrap_or_else(|| "Current draft".to_string())
        );
        let text = self.with_tool_pack_guidance(text, &["verify_thoughts"]);
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
    }

    #[prompt(
        name = "triangulation-pack",
        description = "Triangulate claims and classify verification status."
    )]
    fn triangulation_pack(
        &self,
        Parameters(input): Parameters<GuidancePromptInput>,
    ) -> GetPromptResult {
        let text = format!(
            "For each critical claim: gather independent evidence and classify as verified/source-conflict/data-deficit.\nClaim set: {}",
            input
                .problem
                .unwrap_or_else(|| "Current answer".to_string())
        );
        let text = self.with_tool_pack_guidance(text, &["verify_thoughts"]);
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
    }

    #[prompt(
        name = "decision-routing-pack",
        description = "Final calibrated route decision prompt."
    )]
    fn decision_routing_pack(
        &self,
        Parameters(input): Parameters<GuidancePromptInput>,
    ) -> GetPromptResult {
        let text = format!(
            "Choose exactly one route: PROCEED | PROCEED_WITH_CAVEATS | GATHER_MORE_EVIDENCE | DEFER_TO_HUMAN | REJECT_CURRENT_PLAN. Explain confidence and blocking gaps.\nContext: {}",
            input
                .problem
                .unwrap_or_else(|| "Current deliberation".to_string())
        );
        let text =
            self.with_tool_pack_guidance(text, &["run_reasoning_checkpoint", "consensus_answer"]);
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
    }

    #[prompt(
        name = "hypothesis-rivalry-pack",
        description = "Force competing hypotheses to be compared against discriminating evidence."
    )]
    fn hypothesis_rivalry_pack(
        &self,
        Parameters(input): Parameters<GuidancePromptInput>,
    ) -> GetPromptResult {
        let text = format!(
            "List the strongest competing hypotheses, define what evidence would distinguish them, then mark what remains unresolved.\nTarget: {}",
            input
                .problem
                .unwrap_or_else(|| "Current deliberation".to_string())
        );
        let text = self.with_tool_pack_guidance(text, &["expand_thoughts", "add_thought_node"]);
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
    }

    #[prompt(
        name = "causal-modeling-pack",
        description = "Model upstream causes, downstream effects, confounders, and counterfactuals."
    )]
    fn causal_modeling_pack(
        &self,
        Parameters(input): Parameters<GuidancePromptInput>,
    ) -> GetPromptResult {
        let text = format!(
            "Build a causal map: drivers -> mechanisms -> effects. Identify confounders, counterfactual checks, and where correlation is not enough.\nTarget: {}",
            input
                .problem
                .unwrap_or_else(|| "Current deliberation".to_string())
        );
        let text = self.with_tool_pack_guidance(
            text,
            &["link_thoughts", "record_assumption", "add_thought_node"],
        );
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
    }

    #[prompt(
        name = "tradeoff-analysis-pack",
        description = "Compare real options against explicit weighted decision criteria."
    )]
    fn tradeoff_analysis_pack(
        &self,
        Parameters(input): Parameters<GuidancePromptInput>,
    ) -> GetPromptResult {
        let text = format!(
            "Name the options, define weighted criteria, compare consequences, and state which tradeoffs are being accepted.\nTarget: {}",
            input
                .problem
                .unwrap_or_else(|| "Current deliberation".to_string())
        );
        let text = self.with_tool_pack_guidance(text, &["score_thoughts", "record_assumption"]);
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
    }

    #[prompt(
        name = "feature-triage-workflow",
        description = "Guide agents through host-file evidence gathering followed by ReasonKit Auto and Map mode feature triage."
    )]
    fn feature_triage_workflow(
        &self,
        Parameters(input): Parameters<GuidancePromptInput>,
    ) -> GetPromptResult {
        let target = input
            .problem
            .unwrap_or_else(|| "a features/todo directory".to_string());
        let text = format!(
            "Feature triage workflow for {target}\n\
1) Use host filesystem/search tools first. ReasonKit Think cannot read @paths, directories, repositories, or local files by itself.\n\
2) List candidate TODO files, then read each file before making claims about it.\n\
3) Extract grounded fields: path, title, tier, priority, status, effort, dependencies, problem statement, implementation notes, and direct excerpts.\n\
4) Call run_thinking_mode with mode Auto on the extracted source packet. Ask it to mark missing information as DATA_DEFICIT.\n\
5) Call run_thinking_mode with mode Map on the same grounded packet to map feasibility, impact, dependencies, conflicts, and recommendation.\n\
6) Final answer must name the winning feature, runner-up, rejected alternatives, exact evidence used, uncertainty, and route decision.\n\
Do not fabricate feature names, TODO status, effort, dependencies, or implementation claims."
        );
        let text = self.with_tool_pack_guidance(text, &["run_thinking_mode"]);
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
    }
}

#[tool_handler(router = self.tool_router)]
#[prompt_handler]
impl ServerHandler for ThinkServer {
    fn get_info(&self) -> ServerInfo {
        let server_info = Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
            .with_title("ReasonKit Think MCP")
            .with_description(env!("CARGO_PKG_DESCRIPTION"))
            .with_website_url(env!("CARGO_PKG_HOMEPAGE"));

        ServerInfo::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .enable_resources()
                .build(),
        )
        .with_server_info(server_info)
        .with_instructions(format!(
            "Use ReasonKit Think for auditable reasoning and fail-closed governance over stdio; active tool pack: {} ({} tools). Read reasoning://config/tool-packs for the exact surface. Restart with REASONKIT_TOOL_PACK=full for the 47-tool compatibility surface.",
            self.tool_pack.as_str(),
            self.tool_pack.members().len()
        ))
    }

    fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListResourcesResult, McpError>> + MaybeSendFuture + '_
    {
        std::future::ready(Ok(ListResourcesResult::with_all_items(
            native_reasoning_resources(),
        )))
    }

    fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListResourceTemplatesResult, McpError>>
    + MaybeSendFuture
    + '_ {
        std::future::ready(Ok(ListResourceTemplatesResult::with_all_items(
            native_reasoning_resource_templates(),
        )))
    }

    fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ReadResourceResponse, McpError>> + MaybeSendFuture + '_
    {
        let uri = request.uri;
        let payload = if uri == "reasoning://telemetry/summary" {
            Ok(self.obs.snapshot())
        } else if uri == "reasoning://config/providers" {
            Ok(provider_capabilities())
        } else if uri == "reasoning://config/tool-packs" {
            Ok(tool_pack_resource(self.tool_pack))
        } else if uri == "reasoning://config/web-research" {
            Ok(json!({
                "base_url": Self::web_research_base_url(),
                "timeout_secs": Self::web_research_timeout_secs(),
                "retry_attempts": Self::web_research_retry_attempts(),
                "retry_backoff_ms": Self::web_research_backoff_ms(),
                "token_configured": std::env::var("REASONKIT_WEB_BEARER_TOKEN")
                    .map(|token| !token.trim().is_empty())
                    .unwrap_or(false),
                "endpoints": [
                    "/api/v1/research/fetch",
                    "/api/v1/research/triangulate",
                    "/api/v1/research/tasks",
                    "/api/v1/research/cache"
                ]
            }))
        } else if uri == "reasoning://config/transports" {
            Ok(transport_capabilities())
        } else if uri == "reasoning://workflows/feature-triage" {
            Ok(feature_triage_workflow_resource())
        } else if uri == "reasoning://patterns" {
            Ok(reasoning_patterns_resource())
        } else if uri == "reasoning://memory/sinks" {
            Ok(memory_sinks_resource())
        } else {
            self.deliberations
                .lock()
                .map_err(|_| "deliberation store lock unavailable".to_string())
                .and_then(|store| read_reasoning_resource_payload(&store, &uri, self.tool_pack))
        };
        let result = payload.and_then(|payload| {
            serde_json::to_string_pretty(&payload)
                .map_err(|err| format!("failed to serialize resource payload: {err}"))
        });
        std::future::ready(match result {
            Ok(text) => Ok(ReadResourceResult::new(vec![
                ResourceContents::text(text, uri).with_mime_type("application/json"),
            ])
            .into()),
            Err(err) => Err(McpError::resource_not_found(err, None)),
        })
    }
}

fn vertex_compat_schema(schema: &mut schemars::Schema) {
    let defs = schema_definitions(schema);
    if let Some(root) = schema.as_object_mut() {
        normalize_vertex_object(root, &defs, 0);
    }
}

fn schema_definitions(schema: &schemars::Schema) -> Value {
    let Some(root) = schema.as_object() else {
        return Value::Null;
    };
    if let Some(defs) = root.get("$defs") {
        return defs.clone();
    }
    root.get("components")
        .and_then(|components| components.get("schemas"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn normalize_vertex_value(value: &mut Value, defs: &Value, depth: usize) {
    match value {
        Value::Object(obj) => normalize_vertex_object(obj, defs, depth),
        Value::Array(items) => {
            for item in items {
                normalize_vertex_value(item, defs, depth + 1);
            }
        }
        _ => {}
    }
}

fn normalize_vertex_object(obj: &mut Map<String, Value>, defs: &Value, depth: usize) {
    if depth > 32 {
        return;
    }

    if let Some(mut resolved) = resolved_ref_schema(obj, defs) {
        normalize_vertex_value(&mut resolved, defs, depth + 1);
        if let Value::Object(resolved_obj) = resolved {
            *obj = resolved_obj;
        }
    }

    if let Some(mut nullable) = nullable_anyof_schema(obj, defs) {
        normalize_vertex_value(&mut nullable, defs, depth + 1);
        if let Value::Object(nullable_obj) = nullable {
            *obj = nullable_obj;
        }
    }

    normalize_nullable_type(obj);
    normalize_nullable_enum(obj);
    infer_missing_schema_type(obj);

    for key in ["properties", "$defs", "definitions"] {
        if let Some(Value::Object(children)) = obj.get_mut(key) {
            for child in children.values_mut() {
                normalize_vertex_value(child, defs, depth + 1);
            }
        }
    }

    if let Some(Value::Object(components)) = obj.get_mut("components")
        && let Some(Value::Object(schemas)) = components.get_mut("schemas")
    {
        for child in schemas.values_mut() {
            normalize_vertex_value(child, defs, depth + 1);
        }
    }

    for key in ["items", "additionalProperties"] {
        if let Some(child) = obj.get_mut(key) {
            normalize_vertex_value(child, defs, depth + 1);
        }
    }

    for key in ["allOf", "anyOf", "oneOf", "prefixItems"] {
        if let Some(Value::Array(children)) = obj.get_mut(key) {
            for child in children {
                normalize_vertex_value(child, defs, depth + 1);
            }
        }
    }

    infer_missing_schema_type(obj);
}

fn resolved_ref_schema(obj: &Map<String, Value>, defs: &Value) -> Option<Value> {
    let ref_path = obj.get("$ref")?.as_str()?;
    let mut resolved = resolve_local_ref(ref_path, defs)?;
    merge_schema_metadata(obj, &mut resolved);
    Some(resolved)
}

fn nullable_anyof_schema(obj: &Map<String, Value>, defs: &Value) -> Option<Value> {
    let any_of = obj.get("anyOf")?.as_array()?;
    let mut null_count = 0;
    let mut non_null = Vec::new();

    for item in any_of {
        if is_null_schema_value(item) {
            null_count += 1;
        } else {
            non_null.push(item.clone());
        }
    }

    if null_count != 1 || non_null.len() != 1 {
        return None;
    }

    let mut replacement = match non_null.pop() {
        Some(Value::Object(ref candidate)) => {
            resolved_ref_schema(candidate, defs).unwrap_or_else(|| Value::Object(candidate.clone()))
        }
        Some(candidate) => candidate,
        None => return None,
    };

    merge_schema_metadata(obj, &mut replacement);
    if let Value::Object(replacement_obj) = &mut replacement {
        replacement_obj.insert("nullable".to_string(), Value::Bool(true));
    }

    Some(replacement)
}

fn resolve_local_ref(ref_path: &str, defs: &Value) -> Option<Value> {
    let name = ref_path
        .strip_prefix("#/$defs/")
        .or_else(|| ref_path.strip_prefix("#/definitions/"))
        .or_else(|| ref_path.strip_prefix("#/components/schemas/"))?;
    defs.get(name).cloned()
}

fn merge_schema_metadata(source: &Map<String, Value>, target: &mut Value) {
    let Value::Object(target_obj) = target else {
        return;
    };
    for key in ["title", "description", "default", "examples", "nullable"] {
        if let Some(value) = source.get(key)
            && !target_obj.contains_key(key)
        {
            target_obj.insert(key.to_string(), value.clone());
        }
    }
}

fn is_null_schema_value(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    match obj.get("type") {
        Some(Value::String(ty)) if ty == "null" => return true,
        Some(Value::Array(types)) if types.iter().all(|ty| ty == "null") => return true,
        _ => {}
    }
    obj.get("const").is_some_and(Value::is_null)
}

fn normalize_nullable_type(obj: &mut Map<String, Value>) {
    let Some(Value::Array(types)) = obj.get_mut("type") else {
        return;
    };

    let mut had_null = false;
    let mut non_null = Vec::new();
    for ty in std::mem::take(types) {
        if ty == "null" {
            had_null = true;
        } else {
            non_null.push(ty);
        }
    }

    if !had_null {
        obj.insert("type".to_string(), Value::Array(non_null));
        return;
    }

    obj.insert("nullable".to_string(), Value::Bool(true));
    match non_null.len() {
        0 => {
            obj.remove("type");
        }
        1 => {
            obj.insert("type".to_string(), non_null.remove(0));
        }
        _ => {
            obj.insert("type".to_string(), Value::Array(non_null));
        }
    }
}

fn normalize_nullable_enum(obj: &mut Map<String, Value>) {
    let Some(Value::Array(values)) = obj.get_mut("enum") else {
        return;
    };
    let original_len = values.len();
    values.retain(|value| !value.is_null());
    if values.len() != original_len {
        obj.insert("nullable".to_string(), Value::Bool(true));
    }
}

fn infer_missing_schema_type(obj: &mut Map<String, Value>) {
    if obj.contains_key("type") || obj.contains_key("$ref") {
        return;
    }

    if let Some(composed_type) = infer_composed_schema_type(obj) {
        obj.insert("type".to_string(), Value::String(composed_type));
    } else if obj.contains_key("properties") || obj.contains_key("additionalProperties") {
        obj.insert("type".to_string(), Value::String("object".to_string()));
    } else if obj.contains_key("items") {
        obj.insert("type".to_string(), Value::String("array".to_string()));
    } else if let Some(Value::Array(values)) = obj.get("enum") {
        if values.iter().all(Value::is_string) {
            obj.insert("type".to_string(), Value::String("string".to_string()));
        }
    } else if let Some(const_value) = obj.get("const") {
        if const_value.is_string() {
            obj.insert("type".to_string(), Value::String("string".to_string()));
        } else if const_value.is_boolean() {
            obj.insert("type".to_string(), Value::String("boolean".to_string()));
        } else if const_value.is_i64() || const_value.is_u64() {
            obj.insert("type".to_string(), Value::String("integer".to_string()));
        } else if const_value.is_number() {
            obj.insert("type".to_string(), Value::String("number".to_string()));
        }
    }
}

fn infer_composed_schema_type(obj: &Map<String, Value>) -> Option<String> {
    for key in ["oneOf", "anyOf", "allOf"] {
        let Some(Value::Array(children)) = obj.get(key) else {
            continue;
        };
        let mut inferred = HashSet::new();
        for child in children {
            if is_null_schema_value(child) {
                continue;
            }
            inferred.insert(schema_type_hint(child)?);
        }
        if inferred.len() == 1 {
            return inferred.into_iter().next();
        }
    }
    None
}

fn schema_type_hint(value: &Value) -> Option<String> {
    let obj = value.as_object()?;
    match obj.get("type") {
        Some(Value::String(ty)) if ty != "null" => return Some(ty.clone()),
        Some(Value::Array(types)) => {
            let non_null = types
                .iter()
                .filter_map(Value::as_str)
                .filter(|ty| *ty != "null")
                .collect::<HashSet<_>>();
            if non_null.len() == 1 {
                return non_null.into_iter().next().map(str::to_string);
            }
        }
        _ => {}
    }

    if obj.contains_key("properties") || obj.contains_key("additionalProperties") {
        Some("object".to_string())
    } else if obj.contains_key("items") {
        Some("array".to_string())
    } else if obj
        .get("enum")
        .and_then(Value::as_array)
        .is_some_and(|values| values.iter().all(Value::is_string))
    {
        Some("string".to_string())
    } else {
        obj.get("const").and_then(|const_value| {
            if const_value.is_string() {
                Some("string".to_string())
            } else if const_value.is_boolean() {
                Some("boolean".to_string())
            } else if const_value.is_i64() || const_value.is_u64() {
                Some("integer".to_string())
            } else if const_value.is_number() {
                Some("number".to_string())
            } else {
                None
            }
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ThinkingStore {
    max_history_size: usize,
    sessions: HashMap<String, Vec<ThoughtRecord>>,
}

impl ThinkingStore {
    fn new(max_history_size: usize) -> Self {
        Self {
            max_history_size: sanitize_limit(
                max_history_size as i64,
                DEFAULT_MAX_HISTORY_SIZE,
                usize::MAX,
            ),
            sessions: HashMap::new(),
        }
    }

    fn add(&mut self, input: ThoughtInput) -> ThoughtResult {
        let session_id = normalize_session(input.session_id.as_deref());
        let total_thoughts = input.total_thoughts.max(input.thought_number);

        let raw_record = ThoughtRecord {
            session_id: session_id.clone(),
            thought: input.thought,
            thought_number: input.thought_number,
            total_thoughts,
            next_thought_needed: input.next_thought_needed,
            is_revision: input.is_revision,
            revises_thought: input.revises_thought,
            branch_from_thought: input.branch_from_thought,
            branch_id: input.branch_id,
            needs_more_thoughts: input.needs_more_thoughts,
            available_tools: input.available_tools,
            recommended_tools: input.recommended_tools,
            remaining_steps: input.remaining_steps,
            created_at: chrono::Utc::now().to_rfc3339(),
        };

        let security_warnings = scan_record(&raw_record);
        let record = sanitize_record(raw_record);
        let invalid_recommendations = validate_recommendations(&record);
        if !invalid_recommendations.is_empty() {
            return ThoughtResult {
                session_id: session_id.clone(),
                thought_number: record.thought_number,
                total_thoughts,
                next_thought_needed: record.next_thought_needed,
                needs_more_thoughts: record.needs_more_thoughts,
                branches: self.branches(&session_id),
                history_length: self.history(&session_id).len(),
                invalid_recommendations: Some(invalid_recommendations),
                security_warnings: (!security_warnings.is_empty()).then_some(security_warnings),
                recommended_tools: record.recommended_tools.clone(),
                remaining_steps: record.remaining_steps.clone(),
            };
        }

        let history_length = {
            let history = self.sessions.entry(session_id.clone()).or_default();
            history.push(record.clone());
            if history.len() > self.max_history_size {
                let drain_count = history.len() - self.max_history_size;
                history.drain(0..drain_count);
            }
            history.len()
        };

        ThoughtResult {
            session_id: session_id.clone(),
            thought_number: record.thought_number,
            total_thoughts,
            next_thought_needed: record.next_thought_needed,
            needs_more_thoughts: record.needs_more_thoughts,
            branches: self.branches(&session_id),
            history_length,
            invalid_recommendations: None,
            security_warnings: (!security_warnings.is_empty()).then_some(security_warnings),
            recommended_tools: record.recommended_tools.clone(),
            remaining_steps: record.remaining_steps.clone(),
        }
    }

    fn get_history(&self, input: GetHistoryInput) -> HistoryResult {
        let session_id = normalize_session(input.session_id.as_deref());
        let mut records = self.history(&session_id).to_vec();
        if let Some(branch_id) = input.branch_id {
            records.retain(|r| r.branch_id.as_deref() == Some(branch_id.as_str()));
        }
        let limit = sanitize_limit(
            input.limit.unwrap_or(DEFAULT_HISTORY_LIMIT as i64),
            DEFAULT_HISTORY_LIMIT,
            MAX_HISTORY_LIMIT,
        );
        let take_from = records.len().saturating_sub(limit);
        let thoughts = records.split_off(take_from);

        HistoryResult {
            session_id: session_id.clone(),
            deliberation_id: None,
            branches: self.branches(&session_id),
            history_length: self.history(&session_id).len(),
            thoughts,
            node_count: None,
            frontier: None,
            guidance: None,
        }
    }

    fn clear(&mut self, input: ClearHistoryInput) -> ClearResult {
        if input.all_sessions.unwrap_or(false) {
            let cleared_sessions = self.sessions.len();
            let cleared_thoughts = self.sessions.values().map(Vec::len).sum();
            self.sessions.clear();
            return ClearResult {
                session_id: None,
                cleared_sessions,
                cleared_thoughts,
            };
        }

        let session_id = normalize_session(input.session_id.as_deref());
        let cleared_thoughts = self.history(&session_id).len();
        self.sessions.remove(&session_id);
        ClearResult {
            session_id: Some(session_id),
            cleared_sessions: 1,
            cleared_thoughts,
        }
    }

    fn history(&self, session_id: &str) -> &[ThoughtRecord] {
        self.sessions
            .get(session_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn branches(&self, session_id: &str) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut branches = Vec::new();
        for branch in self
            .history(session_id)
            .iter()
            .filter_map(|record| record.branch_id.clone())
        {
            if seen.insert(branch.clone()) {
                branches.push(branch);
            }
        }
        branches
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DeliberationStore {
    max_history_size: usize,
    deliberations: HashMap<String, DeliberationSession>,
    aliases: ReasoningAliases,
}

impl DeliberationStore {
    fn new(max_history_size: usize) -> Self {
        Self {
            max_history_size,
            deliberations: HashMap::new(),
            aliases: ReasoningAliases::default(),
        }
    }

    fn start(&mut self, input: StartDeliberationInput) -> StartDeliberationResult {
        let limits = Limits::with_defaults(input.limits.unwrap_or_default());
        let mode = input.mode.unwrap_or(ReasoningMode::Tot);
        let profile = input.profile.unwrap_or(ReasoningProfile::Balanced);
        let session_id = normalize_session(input.session_id.as_deref());
        let deliberation_id = make_id("delib");
        let root_id = make_id("node");
        let now = chrono::Utc::now().to_rfc3339();
        let root_provenance = heuristic_metadata("operator_supplied_root", Vec::new());

        let root = DeliberationNode {
            node_id: root_id.clone(),
            parent_ids: Vec::new(),
            content: input.goal.clone(),
            branch_id: Some("root".to_string()),
            created_at: now,
            score: None,
            tags: vec!["root".to_string()],
            provenance: root_provenance.clone(),
            node_type: ThoughtNodeType::default(),
        };

        let mut session = DeliberationSession {
            deliberation_id: deliberation_id.clone(),
            session_id: session_id.clone(),
            mode,
            profile,
            goal: input.goal,
            constraints: input.constraints.unwrap_or_default(),
            limits: limits.clone(),
            verification_policy: input.verification_policy.unwrap_or_default().normalize(),
            nodes: HashMap::new(),
            children_by_parent: HashMap::new(),
            branch_index: HashMap::new(),
            frontier: vec![root_id.clone()],
            verification_matrix: Vec::new(),
            stage_findings: Vec::new(),
            route_decision: None,
            edges: Vec::new(),
            strict_adjacency: HashMap::new(),
            analysis_runs: vec![root_provenance],
            session_weights: None,
            assumptions: HashMap::new(),
            assumptions_by_node: HashMap::new(),
            checkpoints: Vec::new(),
            skeleton_phases: HashMap::new(),
        };
        session.insert_node(root);

        self.deliberations.insert(deliberation_id.clone(), session);

        StartDeliberationResult {
            deliberation_id,
            session_id,
            mode,
            profile,
            limits_applied: limits,
            status: "started".to_string(),
        }
    }

    fn set_policy(
        &mut self,
        input: SetVerificationPolicyInput,
    ) -> Result<SetVerificationPolicyResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;
        session.verification_policy = input.verification_policy.normalize();
        Ok(SetVerificationPolicyResult {
            deliberation_id: session.deliberation_id.clone(),
            verification_policy: session.verification_policy.clone(),
            status: "updated".to_string(),
        })
    }

    fn set_aliases(&mut self, input: SetReasoningAliasesInput) -> SetReasoningAliasesResult {
        if input.merge.unwrap_or(true) {
            self.aliases.merge(input.aliases);
        } else {
            self.aliases = input.aliases.normalize();
        }
        SetReasoningAliasesResult {
            aliases: self.aliases.clone(),
            status: "updated".to_string(),
        }
    }

    fn record_assumption(
        &mut self,
        input: RecordAssumptionInput,
    ) -> Result<RecordAssumptionResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;
        let text = input.text.trim().to_string();
        if text.is_empty() {
            return Err("assumption text must not be empty".to_string());
        }

        let mut source_node_ids = input.source_node_ids;
        dedup_in_place(&mut source_node_ids);
        for node_id in &source_node_ids {
            if !session.nodes.contains_key(node_id) {
                return Err(format!("unknown source node: {node_id}"));
            }
        }
        for assumption_id in input.depends_on.iter().chain(input.invalidates.iter()) {
            if !session.assumptions.contains_key(assumption_id) {
                return Err(format!("unknown assumption dependency: {assumption_id}"));
            }
        }

        let criticality = match (input.criticality, input.critical) {
            (_, Some(true)) => AssumptionCriticality::Critical,
            (Some(criticality), _) => criticality,
            (None, critical) => assumption_criticality_from_text(&text, critical),
        };
        let now = chrono::Utc::now().to_rfc3339();
        let policy = session.verification_policy.clone();
        let evaluated_status = evaluate_claim_status(
            &input.evidence,
            &policy,
            matches!(criticality, AssumptionCriticality::Critical),
        );
        let status = match input.status {
            Some(AssumptionStatus::Verified) => {
                if matches!(evaluated_status, VerificationStatus::Verified) {
                    AssumptionStatus::Verified
                } else {
                    AssumptionStatus::Unresolved
                }
            }
            Some(status) => status,
            None if input.evidence.is_empty() => AssumptionStatus::Proposed,
            None => match evaluated_status {
                VerificationStatus::Verified => AssumptionStatus::Verified,
                VerificationStatus::SourceConflict => AssumptionStatus::Falsified,
                VerificationStatus::DataDeficit => AssumptionStatus::Unresolved,
            },
        };
        let assumption_id = make_id("assumption");
        let analysis = heuristic_metadata("assumption_ledger_record", source_node_ids.clone());

        let record = AssumptionRecord {
            assumption_id: assumption_id.clone(),
            text,
            confidence: input.confidence.map(|v| v.clamp(0.0, 1.0)),
            criticality,
            status,
            verifiable: input.verifiable.unwrap_or(true),
            depends_on: input.depends_on,
            invalidates: input.invalidates,
            source_node_ids: source_node_ids.clone(),
            evidence: input.evidence,
            created_at: now.clone(),
            updated_at: now,
            notes: input.notes,
            analysis: analysis.clone(),
        };

        for node_id in &source_node_ids {
            session
                .assumptions_by_node
                .entry(node_id.clone())
                .or_default()
                .push(assumption_id.clone());
        }
        session
            .assumptions
            .insert(assumption_id.clone(), record.clone());
        session.record_analysis(analysis);

        Ok(RecordAssumptionResult {
            deliberation_id: session.deliberation_id.clone(),
            assumption: record,
            blocking_assumption_ids: blocking_assumption_ids(session),
        })
    }

    fn set_assumption_status(
        &mut self,
        input: SetAssumptionStatusInput,
    ) -> Result<SetAssumptionStatusResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;
        let policy = session.verification_policy.clone();
        let analysis = heuristic_metadata(
            "assumption_ledger_status_update",
            vec![input.assumption_id.clone()],
        );
        let assumption = session
            .assumptions
            .get_mut(&input.assumption_id)
            .ok_or_else(|| format!("unknown assumption_id: {}", input.assumption_id))?;

        if let Some(confidence) = input.confidence {
            assumption.confidence = Some(confidence.clamp(0.0, 1.0));
        }
        if let Some(notes) = input.notes {
            assumption.notes = Some(notes);
        }
        if let Some(evidence) = input.evidence {
            assumption.evidence = evidence;
        }
        assumption.status = if matches!(input.status, AssumptionStatus::Verified)
            && !matches!(
                evaluate_claim_status(
                    &assumption.evidence,
                    &policy,
                    matches!(assumption.criticality, AssumptionCriticality::Critical),
                ),
                VerificationStatus::Verified
            ) {
            AssumptionStatus::Unresolved
        } else {
            input.status
        };
        assumption.updated_at = chrono::Utc::now().to_rfc3339();
        assumption.analysis = analysis.clone();
        let updated = assumption.clone();
        session.record_analysis(analysis);

        Ok(SetAssumptionStatusResult {
            deliberation_id: session.deliberation_id.clone(),
            assumption: updated,
            blocking_assumption_ids: blocking_assumption_ids(session),
        })
    }

    fn graph_depth(&self, deliberation_id: &str) -> Option<usize> {
        self.deliberations
            .get(deliberation_id)
            .map(DeliberationSession::graph_depth)
    }

    fn link_thoughts(&mut self, input: LinkThoughtsInput) -> Result<LinkThoughtsResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;
        let max_edges = session.limits.max_edges as usize;
        let mut created_edges = Vec::new();
        let mut skipped_duplicates = 0usize;
        let mut cycle_rejections = 0usize;
        let mut rejections = Vec::new();

        for spec in input.links {
            if session.edges.len() >= max_edges {
                break;
            }
            if spec.from_node_id == spec.to_node_id {
                cycle_rejections += 1;
                rejections.push(MutationRejection {
                    from_node_id: spec.from_node_id,
                    to_node_id: spec.to_node_id,
                    kind: spec.kind,
                    reason: "self-loop would create a strict graph cycle".to_string(),
                });
                continue;
            }
            if !session.nodes.contains_key(&spec.from_node_id)
                || !session.nodes.contains_key(&spec.to_node_id)
            {
                return Err(format!(
                    "unknown node in link: {} -> {}",
                    spec.from_node_id, spec.to_node_id
                ));
            }

            // ── Validate new edge types (T5-5A) ──
            // Check required rationale fields
            if matches!(
                spec.kind,
                GraphEdgeKind::ContradictsFatally | GraphEdgeKind::RequiresGrounding
            ) && spec.rationale.is_none()
            {
                return Err(format!(
                    "edge type {:?} requires a rationale field",
                    spec.kind
                ));
            }
            // Check analogy precision range
            #[allow(clippy::collapsible_if)]
            {
                if matches!(spec.kind, GraphEdgeKind::AnalogousTo) {
                    if let Some(p) = spec.analogy_precision {
                        if !(0.0..=1.0).contains(&p) {
                            return Err("analogy_precision must be in [0.0, 1.0]".to_string());
                        }
                    }
                }
            }

            let dup = session.edges.iter().any(|e| {
                e.from_node_id == spec.from_node_id
                    && e.to_node_id == spec.to_node_id
                    && e.kind == spec.kind
            });
            if dup {
                skipped_duplicates += 1;
                continue;
            }
            if (matches!(spec.kind, GraphEdgeKind::DependsOn | GraphEdgeKind::Refines)
                || matches!(spec.kind, GraphEdgeKind::TemporallyPrecedes if spec.temporal_hard.unwrap_or(true)))
                && session.would_create_strict_cycle(&spec.from_node_id, &spec.to_node_id)
            {
                cycle_rejections += 1;
                rejections.push(MutationRejection {
                    from_node_id: spec.from_node_id,
                    to_node_id: spec.to_node_id,
                    kind: spec.kind,
                    reason: "edge would create a strict graph cycle".to_string(),
                });
                continue;
            }
            let edge = ThoughtEdge {
                edge_id: make_id("edge"),
                from_node_id: spec.from_node_id,
                to_node_id: spec.to_node_id,
                kind: spec.kind,
                note: spec.note,
                created_at: chrono::Utc::now().to_rfc3339(),
                rationale: spec.rationale,
                analogy_precision: spec.analogy_precision,
                temporal_hard: spec.temporal_hard,
                weight: spec.weight.or(Some(0.7)),
            };
            session.insert_edge(edge.clone());
            created_edges.push(edge);
        }

        Ok(LinkThoughtsResult {
            deliberation_id: session.deliberation_id.clone(),
            created_edges,
            skipped_duplicates,
            cycle_rejections,
            rejections,
        })
    }

    fn merge_thought_branches(
        &mut self,
        input: MergeThoughtBranchesInput,
    ) -> Result<MergeThoughtBranchesResult, String> {
        let resolved_sources =
            self.resolve_node_refs(&input.deliberation_id, input.source_node_ids)?;
        let session = self.get_mut(&input.deliberation_id)?;
        if resolved_sources.len() < 2 {
            return Err("merge_thought_branches requires at least two source nodes".to_string());
        }
        if session.nodes.len() >= session.limits.max_nodes as usize {
            return Err("max_nodes reached; cannot merge".to_string());
        }

        let mut sources: Vec<String> = resolved_sources
            .into_iter()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        sources.sort();
        for sid in &sources {
            if !session.nodes.contains_key(sid) {
                return Err(format!("unknown source node: {sid}"));
            }
        }

        let now = chrono::Utc::now().to_rfc3339();
        let merged_id = make_id("node");
        let analysis = heuristic_metadata("got_merge_heuristic", sources.clone());
        let mut parts = Vec::new();
        for sid in &sources {
            if let Some(n) = session.nodes.get(sid) {
                let snippet: String = n.content.chars().take(220).collect();
                parts.push(format!("[{sid}] {snippet}"));
            }
        }
        let joined = parts.join("\n---\n");
        let content = match &input.synthesis_hint {
            Some(h) if !h.is_empty() => format!("GoT merge ({h})\n{joined}"),
            _ => format!("GoT merged synthesis\n{joined}"),
        };

        let merged = DeliberationNode {
            node_id: merged_id.clone(),
            parent_ids: sources.clone(),
            content,
            branch_id: Some("merged".to_string()),
            created_at: now.clone(),
            score: None,
            tags: vec!["got".to_string(), "merged".to_string()],
            provenance: analysis.clone(),
            node_type: ThoughtNodeType::default(),
        };
        session.insert_node(merged);

        let mut supporting_edges = Vec::new();
        for sid in &sources {
            if session.edges.len() >= session.limits.max_edges as usize {
                break;
            }
            let edge = ThoughtEdge {
                edge_id: make_id("edge"),
                from_node_id: sid.clone(),
                to_node_id: merged_id.clone(),
                kind: GraphEdgeKind::Supports,
                note: Some("branch supports merged synthesis".to_string()),
                created_at: now.clone(),
                rationale: None,
                analogy_precision: None,
                temporal_hard: None,
                weight: Some(0.7),
            };
            session.insert_edge(edge.clone());
            supporting_edges.push(edge);
        }

        session.frontier = vec![merged_id.clone()];
        session.record_analysis(analysis.clone());

        Ok(MergeThoughtBranchesResult {
            deliberation_id: session.deliberation_id.clone(),
            merged_node_id: merged_id,
            frontier_nodes: session.frontier.clone(),
            supporting_edges,
            analysis,
        })
    }

    fn distill_thought_cluster(
        &mut self,
        input: DistillThoughtClusterInput,
    ) -> Result<DistillThoughtClusterResult, String> {
        let resolved_sources =
            self.resolve_node_refs(&input.deliberation_id, input.source_node_ids)?;
        let session = self.get_mut(&input.deliberation_id)?;
        if resolved_sources.is_empty() {
            return Err("distill_thought_cluster requires at least one source node".to_string());
        }
        if session.nodes.len() >= session.limits.max_nodes as usize {
            return Err("max_nodes reached; cannot distill".to_string());
        }

        let max_b = sanitize_limit(input.max_bullets.unwrap_or(8), 1, 32);
        let mut uniq: Vec<String> = resolved_sources
            .into_iter()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        uniq.sort();
        for sid in &uniq {
            if !session.nodes.contains_key(sid) {
                return Err(format!("unknown source node: {sid}"));
            }
        }
        if uniq.len() > max_b {
            uniq.truncate(max_b);
        }

        let now = chrono::Utc::now().to_rfc3339();
        let distill_id = make_id("node");
        let analysis = heuristic_metadata("got_distill_heuristic", uniq.clone());
        let mut bullets = Vec::new();
        for sid in &uniq {
            if let Some(n) = session.nodes.get(sid) {
                let first = n
                    .content
                    .split(&['.', '\n'][..])
                    .map(str::trim)
                    .find(|s| !s.is_empty())
                    .unwrap_or("(empty)");
                let line: String = first.chars().take(160).collect();
                bullets.push(format!("- [{sid}] {line}"));
            }
        }
        let content = format!(
            "GoT distilled cluster ({} sources)\n{}",
            uniq.len(),
            bullets.join("\n")
        );

        let node = DeliberationNode {
            node_id: distill_id.clone(),
            parent_ids: uniq.clone(),
            content,
            branch_id: Some("distilled".to_string()),
            created_at: now.clone(),
            score: None,
            tags: vec!["got".to_string(), "distilled".to_string()],
            provenance: analysis.clone(),
            node_type: ThoughtNodeType::default(),
        };
        session.insert_node(node);

        let mut dependency_edges = Vec::new();
        for sid in &uniq {
            if session.edges.len() >= session.limits.max_edges as usize {
                break;
            }
            let edge = ThoughtEdge {
                edge_id: make_id("edge"),
                from_node_id: distill_id.clone(),
                to_node_id: sid.clone(),
                kind: GraphEdgeKind::DependsOn,
                note: Some("distillation depends on source thought".to_string()),
                created_at: now.clone(),
                rationale: None,
                analogy_precision: None,
                temporal_hard: None,
                weight: Some(0.7),
            };
            if session.would_create_strict_cycle(&distill_id, sid) {
                continue;
            }
            session.insert_edge(edge.clone());
            dependency_edges.push(edge);
        }

        session.frontier = vec![distill_id.clone()];
        session.record_analysis(analysis.clone());

        Ok(DistillThoughtClusterResult {
            deliberation_id: session.deliberation_id.clone(),
            distilled_node_id: distill_id,
            frontier_nodes: session.frontier.clone(),
            dependency_edges,
            analysis,
        })
    }

    fn refine_thoughts(
        &mut self,
        input: RefineThoughtsInput,
    ) -> Result<RefineThoughtsResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;
        let critique = input
            .critique
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let verification_failure = input
            .verification_failure
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let refined_content = input
            .refined_content
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty());

        if critique.is_none() && verification_failure.is_none() && refined_content.is_none() {
            return Err(
                "refine_thoughts requires critique, verification_failure, or refined_content"
                    .to_string(),
            );
        }
        if session.nodes.len() >= session.limits.max_nodes as usize {
            return Err("max_nodes reached; cannot refine".to_string());
        }
        if session.edges.len() >= session.limits.max_edges as usize {
            return Err("max_edges reached; cannot add refinement edge".to_string());
        }

        let source_node = session
            .nodes
            .get(&input.source_node_id)
            .cloned()
            .ok_or_else(|| format!("unknown source node: {}", input.source_node_id))?;

        let now = chrono::Utc::now().to_rfc3339();
        let refined_id = make_id("node");

        if session.would_create_strict_cycle(&refined_id, &input.source_node_id) {
            return Err("refines edge would create a strict graph cycle".to_string());
        }

        let analysis =
            heuristic_metadata("got_refine_heuristic", vec![input.source_node_id.clone()]);
        let branch_id = input.branch_id.clone().or(source_node.branch_id.clone());
        let content = refined_content.map_or_else(
            || {
                let mut sections = vec![format!("Refinement of [{}]", input.source_node_id)];
                if let Some(critique) = critique {
                    sections.push(format!("Critique addressed: {critique}"));
                }
                if let Some(verification_failure) = verification_failure {
                    sections.push(format!(
                        "Verification failure addressed: {verification_failure}"
                    ));
                }
                sections.push(format!("Original content:\n{}", source_node.content));
                sections.join("\n\n")
            },
            ToString::to_string,
        );
        let edge_note = [critique, verification_failure]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" | ");

        let node = DeliberationNode {
            node_id: refined_id.clone(),
            parent_ids: vec![input.source_node_id.clone()],
            content,
            branch_id,
            created_at: now.clone(),
            score: None,
            tags: vec![
                "got".to_string(),
                "refined".to_string(),
                "feedback-loop".to_string(),
            ],
            provenance: analysis.clone(),
            node_type: ThoughtNodeType::default(),
        };
        let edge = ThoughtEdge {
            edge_id: make_id("edge"),
            from_node_id: refined_id.clone(),
            to_node_id: input.source_node_id.clone(),
            kind: GraphEdgeKind::Refines,
            note: (!edge_note.is_empty()).then_some(edge_note),
            created_at: now.clone(),
            rationale: None,
            analogy_precision: None,
            temporal_hard: None,
            weight: Some(0.7),
        };

        session.insert_node(node);
        session.insert_edge(edge.clone());
        session.frontier = vec![refined_id.clone()];
        session.record_analysis(analysis.clone());

        Ok(RefineThoughtsResult {
            deliberation_id: session.deliberation_id.clone(),
            refined_node_id: refined_id,
            frontier_nodes: session.frontier.clone(),
            refinement_edge: edge,
            analysis,
        })
    }

    fn start_skeleton_of_thought(
        &mut self,
        input: StartSkeletonOfThoughtInput,
    ) -> Result<StartSkeletonOfThoughtResult, String> {
        let auto_elaborate = input.auto_elaborate.unwrap_or(false);
        let source_node_id_override = input
            .source_node_id
            .clone()
            .map(|source| self.resolve_node_refs(&input.deliberation_id, vec![source]))
            .transpose()?
            .and_then(|refs| refs.into_iter().next());
        let mut result = {
            let session = self.get_mut(&input.deliberation_id)?;
            let style = input.skeleton_style.unwrap_or_default();
            let policy = input.suitability_policy.unwrap_or_default();
            let force = input.force.unwrap_or(false);
            let num_skeletons = input.num_skeletons.unwrap_or(4).clamp(2, 10) as usize;
            let source_node_id =
                choose_sot_source_node(session, source_node_id_override.as_deref())?;
            let source_node = session
                .nodes
                .get(&source_node_id)
                .cloned()
                .ok_or_else(|| format!("unknown source node: {source_node_id}"))?;
            let analysis = heuristic_metadata(
                "sot_suitability_gate_heuristic",
                vec![source_node_id.clone()],
            );
            let suitability =
                assess_sot_suitability(session, &source_node, style, policy, num_skeletons, force);

            if suitability.blocked {
                return Ok(StartSkeletonOfThoughtResult {
                    deliberation_id: session.deliberation_id.clone(),
                    phase_id: None,
                    source_node_id,
                    suitability,
                    skeleton_node_ids: Vec::new(),
                    frontier_nodes: session.frontier.clone(),
                    next_recommended_tools: vec![
                        "expand_thoughts".to_string(),
                        "apply_algorithm_template".to_string(),
                        "reasoning_autopilot".to_string(),
                    ],
                    auto_elaboration_status: None,
                    analysis,
                });
            }

            if session.nodes.len() + num_skeletons > session.limits.max_nodes as usize {
                return Err("max_nodes reached; cannot create SoT skeleton phase".to_string());
            }
            if session.edges.len() + num_skeletons > session.limits.max_edges as usize {
                return Err("max_edges reached; cannot add SoT skeleton edges".to_string());
            }

            let phase_id = make_id("sot");
            let now = chrono::Utc::now().to_rfc3339();
            let mut labels = input
                .branch_labels
                .unwrap_or_else(|| default_skeleton_labels(style, num_skeletons));
            labels.retain(|label| !label.trim().is_empty());
            if labels.len() < num_skeletons {
                let mut fallback = default_skeleton_labels(style, num_skeletons);
                labels.append(&mut fallback);
            }
            labels.truncate(num_skeletons);

            let mut skeleton_node_ids = Vec::with_capacity(num_skeletons);
            for (idx, label) in labels.iter().enumerate() {
                let node_id = make_id("node");
                let branch_id = format!("sot:{phase_id}:skel:{}", idx + 1);
                let node = DeliberationNode {
                    node_id: node_id.clone(),
                    parent_ids: vec![source_node_id.clone()],
                    content: build_skeleton_scaffold(label, style, idx),
                    branch_id: Some(branch_id),
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "sot".to_string(),
                        "skeleton".to_string(),
                        "sot_phase_1".to_string(),
                        format!("sot_phase:{phase_id}"),
                        format!("style:{}", skeleton_style_name(style)),
                    ],
                    provenance: heuristic_metadata(
                        "sot_skeleton_scaffold_heuristic",
                        vec![source_node_id.clone()],
                    ),
                    node_type: ThoughtNodeType::default(),
                };
                session.insert_node(node);
                let edge = ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: node_id.clone(),
                    to_node_id: source_node_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("SoT skeleton depends on source problem".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(0.7),
                };
                if session.would_create_strict_cycle(&node_id, &source_node_id) {
                    return Err("SoT skeleton edge would create a strict graph cycle".to_string());
                }
                session.insert_edge(edge);
                skeleton_node_ids.push(node_id);
            }

            let prompt_pack = build_sot_prompt_pack(session, &skeleton_node_ids, &phase_id);
            let phase = SkeletonPhase {
                phase_id: phase_id.clone(),
                source_node_id: source_node_id.clone(),
                state: SkeletonPhaseState::SkeletonsGenerated,
                style,
                suitability: suitability.clone(),
                skeleton_node_ids: skeleton_node_ids.clone(),
                elaboration_node_ids_by_skeleton: HashMap::new(),
                prompt_pack,
                score_run_ids: Vec::new(),
                checkpoint_ids: Vec::new(),
                merge_node_id: None,
                stale: false,
                created_at: now.clone(),
                updated_at: now,
                analysis: analysis.clone(),
            };
            session.frontier = skeleton_node_ids.clone();
            session.skeleton_phases.insert(phase_id.clone(), phase);
            session.record_analysis(analysis.clone());

            StartSkeletonOfThoughtResult {
                deliberation_id: session.deliberation_id.clone(),
                phase_id: Some(phase_id),
                source_node_id,
                suitability,
                skeleton_node_ids,
                frontier_nodes: session.frontier.clone(),
                next_recommended_tools: vec![
                    "run_skeleton_elaboration".to_string(),
                    "score_thoughts".to_string(),
                    "run_reasoning_checkpoint".to_string(),
                    "converge_reasoning".to_string(),
                ],
                auto_elaboration_status: None,
                analysis,
            }
        };

        if auto_elaborate && let Some(phase_id) = result.phase_id.clone() {
            let elaborated = self.run_skeleton_elaboration(RunSkeletonElaborationInput {
                deliberation_id: result.deliberation_id.clone(),
                phase_id: Some(phase_id),
                skeleton_node_ids: None,
                elaboration_depth: Some(3),
                max_parallel: None,
                mode: Some(SkeletonElaborationMode::HeuristicScaffold),
                score_after: Some(true),
                checkpoint_after: Some(true),
                merge_after: Some(false),
            })?;
            result.auto_elaboration_status = Some(elaborated.status);
            result.frontier_nodes = self
                .deliberations
                .get(&result.deliberation_id)
                .map(|session| session.frontier.clone())
                .unwrap_or_default();
            result.next_recommended_tools = vec![
                "verify_thoughts".to_string(),
                "converge_reasoning".to_string(),
                "consensus_answer".to_string(),
            ];
        }

        Ok(result)
    }

    fn run_skeleton_elaboration(
        &mut self,
        input: RunSkeletonElaborationInput,
    ) -> Result<RunSkeletonElaborationResult, String> {
        let mode = input.mode.unwrap_or_default();
        let depth = input.elaboration_depth.unwrap_or(3).clamp(1, 8) as usize;
        let score_after = input.score_after.unwrap_or(true);
        let checkpoint_after = input.checkpoint_after.unwrap_or(true);
        let merge_after = input.merge_after.unwrap_or(false);
        let resolved_skeleton_node_ids = input
            .skeleton_node_ids
            .clone()
            .map(|ids| self.resolve_node_refs(&input.deliberation_id, ids))
            .transpose()?;
        let mut all_created_node_ids = Vec::new();
        let mut created_by_skeleton: HashMap<String, Vec<String>> = HashMap::new();
        let prompt_pack: Vec<SkeletonElaborationPrompt>;
        let mut scored_node_ids = Vec::new();
        let mut checkpoint_id = None;
        let mut merge_node_id = None;
        let phase_id = {
            let session = self.get_mut(&input.deliberation_id)?;
            let phase_id = input
                .phase_id
                .clone()
                .or_else(|| latest_sot_phase_id(session))
                .ok_or_else(|| {
                    "run_skeleton_elaboration requires phase_id when no SoT phase exists"
                        .to_string()
                })?;
            let phase = session
                .skeleton_phases
                .get(&phase_id)
                .cloned()
                .ok_or_else(|| format!("unknown SoT phase_id: {phase_id}"))?;
            if phase.stale || matches!(phase.state, SkeletonPhaseState::Stale) {
                return Err("SoT phase is stale; start a new skeleton phase".to_string());
            }
            let mut skeleton_node_ids = resolved_skeleton_node_ids
                .clone()
                .unwrap_or_else(|| phase.skeleton_node_ids.clone());
            dedup_in_place(&mut skeleton_node_ids);
            if skeleton_node_ids.is_empty() {
                return Err(
                    "run_skeleton_elaboration requires at least one skeleton node".to_string(),
                );
            }
            for node_id in &skeleton_node_ids {
                if !phase.skeleton_node_ids.contains(node_id) {
                    return Err(format!(
                        "node is not part of SoT phase {phase_id}: {node_id}"
                    ));
                }
                if !session.nodes.contains_key(node_id) {
                    return Err(format!("unknown skeleton node: {node_id}"));
                }
                if phase
                    .elaboration_node_ids_by_skeleton
                    .get(node_id)
                    .is_some_and(|ids| !ids.is_empty())
                {
                    return Err(
                        "SoT phase already has elaboration nodes; rerun=true is not implemented"
                            .to_string(),
                    );
                }
            }

            let max_parallel = input
                .max_parallel
                .unwrap_or_else(|| std::cmp::min(4, skeleton_node_ids.len()) as i64)
                .clamp(1, skeleton_node_ids.len().max(1) as i64)
                as usize;
            let analysis =
                heuristic_metadata("sot_elaboration_boundary", skeleton_node_ids.clone());
            prompt_pack = build_sot_prompt_pack(session, &skeleton_node_ids, &phase_id);

            if matches!(mode, SkeletonElaborationMode::ModelBacked) {
                if let Some(phase) = session.skeleton_phases.get_mut(&phase_id) {
                    phase.prompt_pack = prompt_pack.clone();
                    phase.updated_at = chrono::Utc::now().to_rfc3339();
                }
                return Ok(RunSkeletonElaborationResult {
                    deliberation_id: session.deliberation_id.clone(),
                    phase_id,
                    mode,
                    status: SkeletonElaborationStatus::ModelBackedUnavailable,
                    elaboration_node_ids_by_skeleton: HashMap::new(),
                    prompt_pack,
                    scored_node_ids: Vec::new(),
                    checkpoint_id: None,
                    merge_node_id: None,
                    limitations: vec![
                        "model-backed SoT elaboration is fail-closed in this build".to_string(),
                        "no LLM provider was invoked; use prompt_pack with add_thought_node"
                            .to_string(),
                    ],
                    analysis,
                });
            }

            if matches!(mode, SkeletonElaborationMode::PromptPack) {
                if let Some(phase) = session.skeleton_phases.get_mut(&phase_id) {
                    phase.prompt_pack = prompt_pack.clone();
                    phase.updated_at = chrono::Utc::now().to_rfc3339();
                }
                return Ok(RunSkeletonElaborationResult {
                    deliberation_id: session.deliberation_id.clone(),
                    phase_id,
                    mode,
                    status: SkeletonElaborationStatus::PromptPackReady,
                    elaboration_node_ids_by_skeleton: HashMap::new(),
                    prompt_pack,
                    scored_node_ids: Vec::new(),
                    checkpoint_id: None,
                    merge_node_id: None,
                    limitations: vec![
                        "prompt pack only; caller must add semantic elaboration content"
                            .to_string(),
                        "no LLM provider was invoked".to_string(),
                    ],
                    analysis,
                });
            }

            let needed_nodes = skeleton_node_ids.len() * depth;
            if session.nodes.len() + needed_nodes > session.limits.max_nodes as usize {
                return Err("max_nodes reached; cannot create SoT elaboration nodes".to_string());
            }
            if session.edges.len() + needed_nodes > session.limits.max_edges as usize {
                return Err("max_edges reached; cannot add SoT elaboration edges".to_string());
            }
            if merge_after
                && session.edges.len() + needed_nodes + (needed_nodes * 2)
                    > session.limits.max_edges as usize
            {
                return Err("max_edges reached; cannot safely merge SoT elaborations".to_string());
            }

            let now = chrono::Utc::now().to_rfc3339();
            let mut new_nodes = Vec::with_capacity(needed_nodes);
            let mut new_edges = Vec::with_capacity(needed_nodes);
            let phase_tag = format!("sot_phase:{phase_id}");
            for skeleton_id in &skeleton_node_ids {
                let skeleton = session
                    .nodes
                    .get(skeleton_id)
                    .cloned()
                    .ok_or_else(|| format!("unknown skeleton node: {skeleton_id}"))?;
                let branch_id = skeleton
                    .branch_id
                    .clone()
                    .unwrap_or_else(|| format!("sot:{phase_id}:{skeleton_id}"));
                let mut ids_for_skeleton = Vec::with_capacity(depth);
                for idx in 0..depth {
                    let node_id = make_id("node");
                    let content = build_sot_elaboration_scaffold(&skeleton, idx, depth);
                    let node = DeliberationNode {
                        node_id: node_id.clone(),
                        parent_ids: vec![skeleton_id.clone()],
                        content,
                        branch_id: Some(branch_id.clone()),
                        created_at: now.clone(),
                        score: None,
                        tags: vec![
                            "sot".to_string(),
                            "elaboration".to_string(),
                            "sot_phase_2".to_string(),
                            phase_tag.clone(),
                            format!("skeleton:{skeleton_id}"),
                        ],
                        provenance: heuristic_metadata(
                            "sot_elaboration_scaffold_heuristic",
                            vec![skeleton_id.clone()],
                        ),
                        node_type: ThoughtNodeType::default(),
                    };
                    let edge = ThoughtEdge {
                        edge_id: make_id("edge"),
                        from_node_id: node_id.clone(),
                        to_node_id: skeleton_id.clone(),
                        kind: GraphEdgeKind::DependsOn,
                        note: Some("SoT elaboration depends on its skeleton".to_string()),
                        created_at: now.clone(),
                        rationale: None,
                        analogy_precision: None,
                        temporal_hard: None,
                        weight: Some(0.7),
                    };
                    if session.would_create_strict_cycle(&node_id, skeleton_id) {
                        return Err(
                            "SoT elaboration edge would create a strict graph cycle".to_string()
                        );
                    }
                    ids_for_skeleton.push(node_id.clone());
                    all_created_node_ids.push(node_id);
                    new_nodes.push(node);
                    new_edges.push(edge);
                }
                created_by_skeleton.insert(skeleton_id.clone(), ids_for_skeleton);
            }

            for node in new_nodes {
                session.insert_node(node);
            }
            for edge in new_edges {
                session.insert_edge(edge);
            }
            session.frontier = all_created_node_ids.clone();
            if let Some(phase) = session.skeleton_phases.get_mut(&phase_id) {
                phase.state = SkeletonPhaseState::ElaborationComplete;
                phase.elaboration_node_ids_by_skeleton = created_by_skeleton.clone();
                phase.prompt_pack = prompt_pack.clone();
                phase.updated_at = chrono::Utc::now().to_rfc3339();
                phase.analysis = analysis.clone();
            }
            session.record_analysis(analysis);
            let _ = max_parallel;
            phase_id
        };

        if score_after && !all_created_node_ids.is_empty() {
            let scored = self.score(ScoreThoughtsInput {
                deliberation_id: input.deliberation_id.clone(),
                node_ids: all_created_node_ids.clone(),
                weights: None,
            })?;
            scored_node_ids = scored.ranked_node_ids;
            let score_run_id = make_id("score-run");
            if let Some(session) = self.deliberations.get_mut(&input.deliberation_id)
                && let Some(phase) = session.skeleton_phases.get_mut(&phase_id)
            {
                phase.score_run_ids.push(score_run_id);
                phase.updated_at = chrono::Utc::now().to_rfc3339();
            }
        }

        if merge_after && all_created_node_ids.len() >= 2 {
            let merged = self.merge_thought_branches(MergeThoughtBranchesInput {
                deliberation_id: input.deliberation_id.clone(),
                source_node_ids: all_created_node_ids.clone(),
                synthesis_hint: Some(format!("SoT phase {phase_id} elaboration synthesis")),
            })?;
            merge_node_id = Some(merged.merged_node_id.clone());
            if let Some(session) = self.deliberations.get_mut(&input.deliberation_id) {
                let now = chrono::Utc::now().to_rfc3339();
                for source_id in &all_created_node_ids {
                    if session.edges.len() >= session.limits.max_edges as usize {
                        break;
                    }
                    if session.would_create_strict_cycle(&merged.merged_node_id, source_id) {
                        continue;
                    }
                    session.insert_edge(ThoughtEdge {
                        edge_id: make_id("edge"),
                        from_node_id: merged.merged_node_id.clone(),
                        to_node_id: source_id.clone(),
                        kind: GraphEdgeKind::DependsOn,
                        note: Some("SoT merged synthesis depends on elaboration node".to_string()),
                        created_at: now.clone(),
                        rationale: None,
                        analogy_precision: None,
                        temporal_hard: None,
                        weight: Some(0.7),
                    });
                }
                if let Some(phase) = session.skeleton_phases.get_mut(&phase_id) {
                    phase.state = SkeletonPhaseState::Merged;
                    phase.merge_node_id = merge_node_id.clone();
                    phase.updated_at = chrono::Utc::now().to_rfc3339();
                }
            }
        }

        if checkpoint_after {
            let checkpoint = self.run_reasoning_checkpoint(RunReasoningCheckpointInput {
                deliberation_id: input.deliberation_id.clone(),
                label: Some(format!("SoT phase {phase_id} checkpoint")),
                fail_threshold: Some(0.35),
            })?;
            checkpoint_id = Some(checkpoint.checkpoint.checkpoint_id.clone());
            if let Some(session) = self.deliberations.get_mut(&input.deliberation_id)
                && let Some(phase) = session.skeleton_phases.get_mut(&phase_id)
            {
                phase
                    .checkpoint_ids
                    .push(checkpoint.checkpoint.checkpoint_id);
                phase.updated_at = chrono::Utc::now().to_rfc3339();
            }
        }

        let status = if merge_node_id.is_some() {
            SkeletonElaborationStatus::Complete
        } else {
            SkeletonElaborationStatus::HeuristicNodesCreated
        };

        Ok(RunSkeletonElaborationResult {
            deliberation_id: input.deliberation_id,
            phase_id,
            mode,
            status,
            elaboration_node_ids_by_skeleton: created_by_skeleton,
            prompt_pack,
            scored_node_ids,
            checkpoint_id,
            merge_node_id,
            limitations: vec![
                "deterministic scaffold only; caller must add semantic content for real reasoning"
                    .to_string(),
                "no LLM provider was invoked".to_string(),
                "not a calibrated assessment of solution quality".to_string(),
            ],
            analysis: heuristic_metadata(
                "sot_elaboration_scaffold_heuristic",
                all_created_node_ids,
            ),
        })
    }

    fn expand(&mut self, input: ExpandThoughtsInput) -> Result<ExpandThoughtsResult, String> {
        let max_history_size = self.max_history_size;
        let deliberation_id = input.deliberation_id.clone();
        let strategy = input.strategy.unwrap_or(ExpandStrategy::Diverse);
        let parent_ids = if input.from_node_ids.is_empty() {
            self.deliberations
                .get(&deliberation_id)
                .ok_or_else(|| "unknown deliberation_id".to_string())?
                .frontier
                .clone()
        } else {
            self.resolve_node_refs(&deliberation_id, input.from_node_ids)?
        };

        if matches!(strategy, ExpandStrategy::SkeletonFirst) {
            if parent_ids.len() != 1 {
                return Err(
                    "skeleton_first expand shortcut requires exactly one source node; use start_skeleton_of_thought for advanced control"
                        .to_string(),
                );
            }
            let started = self.start_skeleton_of_thought(StartSkeletonOfThoughtInput {
                deliberation_id: deliberation_id.clone(),
                source_node_id: parent_ids.first().cloned(),
                num_skeletons: input.count,
                skeleton_style: Some(SkeletonStyle::MultiLens),
                suitability_policy: Some(SotSuitabilityPolicy::Conservative),
                force: Some(false),
                branch_labels: None,
                auto_elaborate: Some(false),
            })?;
            if started.suitability.blocked {
                return Err(format!(
                    "skeleton_first suitability blocked with {:?}; recommended fallback: {}",
                    started.suitability.decision,
                    started
                        .suitability
                        .recommended_fallback
                        .unwrap_or_else(|| "tot".to_string())
                ));
            }
            let session = self.get_mut(&deliberation_id)?;
            let created_nodes = started
                .skeleton_node_ids
                .iter()
                .filter_map(|id| session.nodes.get(id).cloned())
                .collect::<Vec<_>>();
            return Ok(ExpandThoughtsResult {
                deliberation_id: started.deliberation_id,
                expansion_summary: format!(
                    "created {} Skeleton-of-Thought skeleton nodes in phase {}",
                    created_nodes.len(),
                    started.phase_id.unwrap_or_else(|| "none".to_string())
                ),
                frontier_nodes: session.frontier.clone(),
                created_nodes,
                expansion_contract: Vec::new(),
                agent_authoring_required: true,
                scaffold_warnings: vec![
                    "SoT skeletons require agent elaboration via add_thought_node or run_skeleton_elaboration prompt_pack"
                        .to_string(),
                ],
                analysis: started.analysis,
            });
        }

        let session = self.get_mut(&deliberation_id)?;
        let count = sanitize_limit(input.count.unwrap_or(3), 3, 16);
        let analysis = heuristic_metadata("tot_expand_heuristic", parent_ids.clone());
        let mut created = Vec::new();
        let mut contract_inputs: Vec<(String, String, String)> = Vec::new();

        for parent in &parent_ids {
            let parent_node = session
                .nodes
                .get(parent)
                .cloned()
                .ok_or_else(|| format!("unknown parent node: {parent}"))?;

            for idx in 0..count {
                if session.nodes.len() >= session.limits.max_nodes as usize {
                    break;
                }
                let node_id = make_id("node");
                let branch_id = format!("b{}", idx + 1);
                let template_hint = hypothesis_template(idx, &parent_node.content);
                let content = format!(
                    "[SCAFFOLD — host agent must replace via add_thought_node]\n{}\n\nTemplate: {}",
                    build_branch_content(&parent_node.content, strategy, idx),
                    template_hint
                );
                let node = DeliberationNode {
                    node_id: node_id.clone(),
                    parent_ids: vec![parent.clone()],
                    content,
                    branch_id: Some(branch_id.clone()),
                    created_at: chrono::Utc::now().to_rfc3339(),
                    score: None,
                    tags: vec![
                        "expanded".to_string(),
                        "scaffold".to_string(),
                        "protocol:expand".to_string(),
                    ],
                    provenance: analysis.clone(),
                    node_type: ThoughtNodeType::Thought,
                };
                contract_inputs.push((node_id.clone(), branch_id, parent_node.content.clone()));
                session.insert_node(node.clone());
                created.push(node);
                session.frontier.push(node_id);
            }
        }

        if session.nodes.len() > max_history_size {
            session
                .frontier
                .truncate(session.limits.max_branches_per_expand as usize);
        }

        let created_count = created.len();
        let expansion_contract = build_expansion_contract(&contract_inputs);
        let scaffold_warnings = vec![
            "Frontier scaffolds are not agent reasoning; call add_thought_node per expansion_contract entry."
                .to_string(),
        ];
        session.record_analysis(analysis.clone());
        Ok(ExpandThoughtsResult {
            deliberation_id: session.deliberation_id.clone(),
            created_nodes: created,
            frontier_nodes: session.frontier.clone(),
            expansion_summary: format!(
                "expanded {created_count} scaffold nodes; agent authoring required before score_thoughts"
            ),
            expansion_contract,
            agent_authoring_required: true,
            scaffold_warnings,
            analysis,
        })
    }

    fn score(&mut self, input: ScoreThoughtsInput) -> Result<ScoreThoughtsResult, String> {
        let node_ids = self.resolve_node_refs(&input.deliberation_id, input.node_ids)?;
        let session = self.get_mut(&input.deliberation_id)?;
        let w = input
            .weights
            .or_else(|| session.session_weights.clone())
            .unwrap_or_default()
            .normalize();
        let analysis = heuristic_metadata("weighted_score_heuristic", node_ids.clone());

        // ── Pass 1: snapshot all node data (owned types; no borrow escapes) ──────────
        let all_node_content: HashMap<String, (String, Vec<String>)> = session
            .nodes
            .iter()
            .map(|(id, n)| (id.clone(), (n.content.clone(), n.parent_ids.clone())))
            .collect();
        let session_goal = session.goal.clone();

        // Validate all targets exist atomically before any mutation
        for node_id in &node_ids {
            if !all_node_content.contains_key(node_id.as_str()) {
                return Err(format!("unknown node: {node_id}"));
            }
        }

        // ── Pass 2: compute scores (pure functions, no mutation) ──────────────────────
        let mut raw: Vec<(String, f64, f64, f64, f64, f64, f64)> = Vec::new();
        for node_id in &node_ids {
            let (content, parent_ids) = &all_node_content[node_id.as_str()];

            // Collect ALL parent contents (multi-parent: merge/distill nodes)
            let parent_contents: Vec<&str> = parent_ids
                .iter()
                .filter_map(|pid| all_node_content.get(pid.as_str()))
                .map(|(c, _)| c.as_str())
                .collect();

            // Peer pool = all other nodes (intra-batch + prior session nodes).
            // Intra-batch peers are included so duplicate branches compete on novelty.
            let peer_pool: Vec<&str> = all_node_content
                .iter()
                .filter(|(id, _)| *id != node_id)
                .map(|(_, (c, _))| c.as_str())
                .collect();

            let cp = compute_correctness_proxy(content, &parent_contents, &session_goal);
            let eq = compute_evidence_quality(content);
            let nov = compute_novelty(content, &peer_pool);
            let unc = compute_uncertainty_level(content);
            let vb = compute_verbosity_penalty(content);

            let total = cp * w.correctness_proxy
                + eq * w.evidence_quality
                + (1.0 - unc) * w.risk
                + (1.0 - vb) * w.cost
                + nov * w.novelty;

            raw.push((node_id.clone(), total, cp, eq, unc, vb, nov));
        }

        // ── Pass 3: apply scores back to nodes (mutation) ────────────────────────────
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
                    "heuristic".to_string(),
                    "structural-proxy".to_string(),
                ],
                analysis: analysis.clone(),
            });
        }

        scores.sort_by(|a, b| {
            b.total
                .partial_cmp(&a.total)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let ranked_node_ids = scores.iter().map(|s| s.node_id.clone()).collect();
        session.record_analysis(analysis.clone());

        Ok(ScoreThoughtsResult {
            deliberation_id: session.deliberation_id.clone(),
            scores,
            ranked_node_ids,
            analysis,
        })
    }

    /// Compute Jaccard similarity between two text strings (word-set overlap).
    /// Returns a value in [0.0, 1.0] where 1.0 = identical words, 0.0 = no overlap.
    fn jaccard_similarity(a: &str, b: &str) -> f64 {
        let words_a: std::collections::HashSet<&str> = a.split_whitespace().collect();
        let words_b: std::collections::HashSet<&str> = b.split_whitespace().collect();

        if words_a.is_empty() && words_b.is_empty() {
            return 1.0;
        }
        if words_a.is_empty() || words_b.is_empty() {
            return 0.0;
        }

        let intersection = words_a.intersection(&words_b).count();
        let union = words_a.union(&words_b).count();

        intersection as f64 / union.max(1) as f64
    }

    /// Compute pairwise Jaccard similarity matrix for a set of nodes.
    /// Returns Vec<Vec<f64>> where [i][j] is similarity between node i and node j.
    fn compute_similarities(nodes: &[(String, &DeliberationNode)]) -> Vec<Vec<f64>> {
        let n = nodes.len();
        let mut matrix = vec![vec![0.0; n]; n];

        for i in 0..n {
            for j in i..n {
                let sim = if i == j {
                    1.0
                } else {
                    Self::jaccard_similarity(&nodes[i].1.content, &nodes[j].1.content)
                };
                matrix[i][j] = sim;
                matrix[j][i] = sim;
            }
        }
        matrix
    }

    /// MMR (Minimum Marginal Relevance) pruning: balance quality (score) vs novelty (distance).
    /// Algorithm:
    ///   1. Select highest-scoring node (most relevant)
    ///   2. For remaining nodes, compute MMR = λ * score - (1-λ) * max_sim(to_selected)
    ///   3. Repeatedly select node with highest MMR until beam_width nodes selected
    ///
    /// Lambda (λ) controls trade-off: 0.7 = 70% quality, 30% diversity (balanced).
    fn mmr_prune(
        nodes: &[(String, f64, &DeliberationNode)],
        similarities: &[Vec<f64>],
        beam_width: usize,
        lambda: f64,
    ) -> Vec<usize> {
        if nodes.is_empty() {
            return Vec::new();
        }

        let lambda = lambda.clamp(0.0, 1.0);
        let mut selected: Vec<usize> = Vec::new();
        let mut candidates: std::collections::HashSet<usize> = (0..nodes.len()).collect();

        // Step 1: Select highest-scoring node
        let best_idx = nodes
            .iter()
            .enumerate()
            .max_by(|a, b| {
                a.1.1
                    .partial_cmp(&b.1.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i)
            .unwrap_or(0);

        selected.push(best_idx);
        candidates.remove(&best_idx);

        // Step 2: Iteratively select nodes with highest MMR
        while selected.len() < beam_width && !candidates.is_empty() {
            let mut best_mmr_score = f64::NEG_INFINITY;
            let mut best_candidate_idx = None;

            for &candidate_idx in &candidates {
                let relevance = nodes[candidate_idx].1; // score

                // Compute max similarity to any already-selected node
                let max_sim_to_selected = selected
                    .iter()
                    .map(|&sel_idx| similarities[candidate_idx][sel_idx])
                    .max_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                    .unwrap_or(0.0);

                let mmr = lambda * relevance - (1.0 - lambda) * max_sim_to_selected;

                if mmr > best_mmr_score {
                    best_mmr_score = mmr;
                    best_candidate_idx = Some(candidate_idx);
                }
            }

            if let Some(idx) = best_candidate_idx {
                selected.push(idx);
                candidates.remove(&idx);
            } else {
                break;
            }
        }

        selected
    }

    fn prune(&mut self, input: PruneThoughtsInput) -> Result<PruneThoughtsResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;
        let width = sanitize_limit(input.beam_width.unwrap_or(4), 4, 32);
        let _diversity_floor = input.diversity_floor.unwrap_or(0.3).clamp(0.0, 1.0);
        let analysis = heuristic_metadata("frontier_prune_heuristic", session.frontier.clone());

        // Collect frontier nodes with their indices, IDs, and scores
        let frontier_nodes: Vec<(usize, String, f64, &DeliberationNode)> = session
            .frontier
            .iter()
            .filter_map(|id| {
                session.nodes.get(id).map(|n| {
                    (
                        session.frontier.iter().position(|x| x == id).unwrap_or(0),
                        id.clone(),
                        n.score.unwrap_or(0.0),
                        n,
                    )
                })
            })
            .collect();

        if frontier_nodes.is_empty() {
            let keep_set: HashSet<String> = HashSet::new();
            let pruned = session
                .frontier
                .iter()
                .filter(|id| !keep_set.contains(*id))
                .cloned()
                .collect::<Vec<_>>();
            session.frontier = Vec::new();
            session.record_analysis(analysis.clone());

            return Ok(PruneThoughtsResult {
                deliberation_id: session.deliberation_id.clone(),
                kept_node_ids: Vec::new(),
                pruned_node_ids: pruned,
                prune_report: "no frontier nodes to prune".to_string(),
                analysis,
            });
        }

        // Prepare data for similarity computation: collect (id, node_ref) tuples
        let node_pairs: Vec<(String, &DeliberationNode)> = frontier_nodes
            .iter()
            .map(|(_, id, _, node)| (id.clone(), *node))
            .collect();

        // Compute pairwise Jaccard similarities between all frontier nodes
        let similarities = Self::compute_similarities(&node_pairs);

        // Prepare node data for MMR: (id, score, node_ref)
        let mmr_nodes: Vec<(String, f64, &DeliberationNode)> = frontier_nodes
            .iter()
            .map(|(_, id, score, node)| (id.clone(), *score, *node))
            .collect();

        // Apply MMR pruning with lambda=0.7 (70% quality, 30% diversity)
        let selected_indices = Self::mmr_prune(&mmr_nodes, &similarities, width, 0.7);

        // Map selected indices back to node IDs and sort by score (descending)
        let mut kept: Vec<(String, f64)> = selected_indices
            .iter()
            .map(|&idx| (mmr_nodes[idx].0.clone(), mmr_nodes[idx].1))
            .collect();
        kept.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let kept_ids: Vec<String> = kept.iter().map(|(id, _)| id.clone()).collect();

        let keep_set: HashSet<String> = kept_ids.iter().cloned().collect();
        let pruned = session
            .frontier
            .iter()
            .filter(|id| !keep_set.contains(*id))
            .cloned()
            .collect::<Vec<_>>();
        session.frontier = kept_ids.clone();
        session.record_analysis(analysis.clone());

        Ok(PruneThoughtsResult {
            deliberation_id: session.deliberation_id.clone(),
            kept_node_ids: kept_ids,
            pruned_node_ids: pruned,
            prune_report: format!(
                "MMR-pruned frontier to {} nodes (diversity-aware)",
                session.frontier.len()
            ),
            analysis,
        })
    }

    fn verify(&mut self, input: VerifyThoughtsInput) -> Result<VerifyThoughtsResult, String> {
        let node_ids = self.resolve_node_refs(&input.deliberation_id, input.node_ids)?;
        let session = self.get_mut(&input.deliberation_id)?;
        let method = input.method.unwrap_or(VerificationMethod::Hybrid);
        let analysis = heuristic_metadata("claim_verification_heuristic", node_ids.clone());
        let policy = input
            .policy_override
            .unwrap_or_else(|| session.verification_policy.clone())
            .normalize();
        session.verification_policy = policy.clone();
        let mut updates = Vec::new();

        let explicit_claims = input.claims.unwrap_or_default();
        let fallback_claims = if explicit_claims.is_empty() {
            if input.critical_claims.is_empty() {
                node_ids
                    .iter()
                    .filter_map(|id| session.nodes.get(id))
                    .flat_map(|n| n.content.split('.').map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .take(12)
                    .map(|text| VerifyClaimInput {
                        text,
                        critical: false,
                        evidence: Vec::new(),
                    })
                    .collect::<Vec<_>>()
            } else {
                input
                    .critical_claims
                    .into_iter()
                    .map(|text| VerifyClaimInput {
                        text,
                        critical: true,
                        evidence: Vec::new(),
                    })
                    .collect::<Vec<_>>()
            }
        } else {
            explicit_claims
        };

        for claim in fallback_claims {
            let evidence = claim.evidence.clone();
            let status = evaluate_claim_status(&evidence, &policy, claim.critical);
            let evidence_note = if evidence.is_empty() {
                "; no evidence supplied; classified as DATA_DEFICIT"
            } else {
                ""
            };
            updates.push(VerificationEntry {
                claim: normalize_claim_text(&claim.text),
                critical: claim.critical,
                status,
                evidence,
                notes: format!(
                    "method={method:?}; min_independent_groups={}; no external verifier invoked{evidence_note}",
                    policy.min_independent_groups,
                ),
                analysis: analysis.clone(),
            });
        }

        let mut matrix = session.verification_matrix.clone();
        for mut update in updates {
            if let Some(existing) = matrix
                .iter_mut()
                .find(|entry| normalize_claim_text(&entry.claim) == update.claim)
            {
                update.critical = existing.critical || update.critical;
                update.status = evaluate_claim_status(&update.evidence, &policy, update.critical);
                *existing = update;
            } else {
                matrix.push(update);
            }
        }
        session.verification_matrix = matrix.clone();
        session.record_analysis(analysis.clone());
        let summary = VerificationSummary::from_entries(&matrix);
        let revisions = matrix
            .iter()
            .filter(|e| !matches!(e.status, VerificationStatus::Verified))
            .map(|e| format!("Revise claim: {}", e.claim))
            .collect::<Vec<_>>();

        Ok(VerifyThoughtsResult {
            deliberation_id: session.deliberation_id.clone(),
            verification_matrix: matrix,
            claim_status_summary: summary,
            revisions,
            analysis,
        })
    }

    fn consensus(&mut self, input: ConsensusAnswerInput) -> Result<ConsensusAnswerResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;
        let method = input.method.unwrap_or(ConsensusMethod::SelfConsistency);
        let policy = input
            .policy_override
            .unwrap_or_else(|| session.verification_policy.clone())
            .normalize();
        let mut ranked = session
            .frontier
            .iter()
            .filter_map(|id| session.nodes.get(id))
            .cloned()
            .collect::<Vec<_>>();
        let frontier_has_agent_authored = ranked
            .iter()
            .any(|node| is_agent_authored(&deliberation_node_view(node)));
        if frontier_has_agent_authored {
            ranked.retain(|node| is_agent_authored(&deliberation_node_view(node)));
        }
        ranked.sort_by(|a, b| {
            b.score
                .unwrap_or(0.0)
                .partial_cmp(&a.score.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let top = ranked.into_iter().take(3).collect::<Vec<_>>();
        if top.is_empty() {
            return Err("no frontier nodes available for consensus".to_string());
        }
        let analysis = heuristic_metadata(
            "consensus_route_heuristic",
            top.iter().map(|node| node.node_id.clone()).collect(),
        );

        let final_answer = top
            .iter()
            .map(|n| format!("- {}", n.content))
            .collect::<Vec<_>>()
            .join("\n");

        let unresolved = session
            .verification_matrix
            .iter()
            .filter(|e| !matches!(e.status, VerificationStatus::Verified))
            .count();
        let critical_unresolved = session
            .verification_matrix
            .iter()
            .any(|e| e.critical && !matches!(e.status, VerificationStatus::Verified));
        let blocking_assumptions = blocking_assumption_ids(session);
        let assumption_blocked = !blocking_assumptions.is_empty();
        let authorship_blocked = !frontier_has_agent_authored;
        let pipeline_blocked = session
            .stage_findings
            .iter()
            .any(|finding| !finding.gate_passed);
        let checkpoint_blocked = session
            .checkpoints
            .last()
            .is_some_and(|checkpoint| !checkpoint.blocking_gaps.is_empty());
        let governance_blocked = authorship_blocked || pipeline_blocked || checkpoint_blocked;

        let route_decision =
            if critical_unresolved || unresolved > 0 || assumption_blocked || governance_blocked {
                RouteDecision::GatherMoreEvidence
            } else if matches!(session.profile, ReasoningProfile::Paranoid) {
                RouteDecision::ProceedWithCaveats
            } else {
                RouteDecision::Proceed
            };
        session.route_decision = Some(route_decision);

        let confidence =
            (0.85 - unresolved as f64 * 0.1 - blocking_assumptions.len() as f64 * 0.12)
                .clamp(0.1, 0.95);
        let disagreement_report = format!(
            "method={method:?}; candidates_considered={}; unresolved_claims={unresolved}; blocking_assumptions={}; analysis_mode=heuristic",
            top.len(),
            blocking_assumptions.len()
        );

        let policy_blocked = ((critical_unresolved || assumption_blocked)
            && policy.fail_closed_on_critical_unresolved)
            || governance_blocked;
        session.record_analysis(analysis.clone());

        Ok(ConsensusAnswerResult {
            deliberation_id: session.deliberation_id.clone(),
            final_answer,
            confidence,
            semantic_confidence: None,
            confidence_basis:
                "heuristic route confidence derived from verification status, not semantic calibration"
                    .to_string(),
            route_decision,
            disagreement_report,
            policy_blocked,
            analysis,
        })
    }

    fn run_pipeline(
        &mut self,
        input: RunReasonKitPipelineInput,
    ) -> Result<RunReasonKitPipelineResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;
        let analysis = heuristic_metadata("reasonkit_pipeline_heuristic", session.frontier.clone());
        let stages = input.stages.unwrap_or_else(|| {
            vec![
                "constraint-mapping".to_string(),
                "diverse-thinking".to_string(),
                "first-principles".to_string(),
                "hypothesis-rivalry".to_string(),
                "causal-modeling".to_string(),
                "tradeoff-analysis".to_string(),
                "fallacy-detection".to_string(),
                "triangulation".to_string(),
                "brutal-honesty".to_string(),
                "calibration-routing".to_string(),
            ]
        });

        let authorship = session_authorship(session);
        let unresolved = session
            .verification_matrix
            .iter()
            .filter(|e| {
                matches!(
                    e.status,
                    VerificationStatus::SourceConflict | VerificationStatus::DataDeficit
                )
            })
            .count();
        let assumption_blockers = blocking_assumption_ids(session);
        let node_views = session_node_views(session);
        let ctx = PipelineContext {
            goal: &session.goal,
            constraints: &session.constraints,
            nodes: &node_views,
            frontier: &session.frontier,
            authorship: &authorship,
            verification_unresolved: unresolved,
            blocking_assumptions: &assumption_blockers,
        };

        let mut pipeline_blockers = Vec::new();
        let mut findings = Vec::with_capacity(stages.len());
        for stage in &stages {
            let artifact: PipelineStageArtifact = run_pipeline_stage(stage, &ctx)?;
            if !artifact.gate.passed {
                pipeline_blockers.extend(artifact.gate.blockers.clone());
            }
            findings.push(StageFinding {
                stage: artifact.stage,
                finding: artifact.finding,
                confidence: artifact.confidence,
                confidence_basis: artifact.confidence_basis,
                structured: artifact.structured,
                gate_passed: artifact.gate.passed,
                gate_blockers: artifact.gate.blockers,
                agent_tasks: artifact.agent_tasks,
                analysis: analysis.clone(),
            });
        }

        let has_critical_unresolved = session.verification_matrix.iter().any(|e| {
            e.critical
                && matches!(
                    e.status,
                    VerificationStatus::SourceConflict | VerificationStatus::DataDeficit
                )
        });
        let mut evidence_gaps = if session.verification_matrix.iter().any(|e| {
            matches!(
                e.status,
                VerificationStatus::SourceConflict | VerificationStatus::DataDeficit
            )
        }) {
            vec!["Critical claims require stronger verification evidence".to_string()]
        } else {
            Vec::new()
        };
        for assumption_id in &assumption_blockers {
            evidence_gaps.push(format!(
                "Assumption needs verification or resolution: {assumption_id}"
            ));
        }
        let pipeline_has_blockers = !pipeline_blockers.is_empty();
        for b in pipeline_blockers {
            if !evidence_gaps.contains(&b) {
                evidence_gaps.push(b);
            }
        }
        if authorship.frontier_scaffold_only {
            evidence_gaps.push(
                "Pipeline blocked: frontier is scaffold-only; add agent-authored thoughts"
                    .to_string(),
            );
        }

        let route = if has_critical_unresolved
            || !assumption_blockers.is_empty()
            || authorship.frontier_scaffold_only
            || pipeline_has_blockers
        {
            RouteDecision::GatherMoreEvidence
        } else if evidence_gaps.is_empty() {
            RouteDecision::ProceedWithCaveats
        } else {
            RouteDecision::GatherMoreEvidence
        };
        session.stage_findings = findings.clone();
        session.route_decision = Some(route);
        session.record_analysis(analysis.clone());

        Ok(RunReasonKitPipelineResult {
            deliberation_id: session.deliberation_id.clone(),
            stage_findings: findings,
            route_decision: route,
            confidence_rationale:
                "Protocol pipeline stages with per-stage gates + verification/authorship; no server-side LLM calibration"
                    .to_string(),
            evidence_gaps,
            analysis,
        })
    }

    fn export_audit(
        &self,
        input: ExportReasoningAuditInput,
    ) -> Result<ExportReasoningAuditResult, String> {
        let session = self
            .deliberations
            .get(&input.deliberation_id)
            .ok_or_else(|| "unknown deliberation_id".to_string())?;
        let include_raw = input.include_raw_thoughts.unwrap_or(false);
        let audit_id = make_id("audit");

        let mut payload = json!({
            "audit_id": audit_id,
            "deliberation_id": session.deliberation_id,
            "session_id": session.session_id,
            "mode": session.mode,
            "profile": session.profile,
            "goal": session.goal,
            "constraints": session.constraints,
            "verification_policy": session.verification_policy,
            "frontier": session.frontier,
            "node_count": session.nodes.len(),
            "edge_count": session.edges.len(),
            "edges": session.edges,
            "indexes": {
                "children_by_parent": session.children_by_parent,
                "branch_index": session.branch_index,
                "strict_adjacency": session.strict_adjacency,
            },
            "verification_matrix": session.verification_matrix,
            "assumptions": session.assumptions,
            "assumptions_by_node": session.assumptions_by_node,
            "checkpoints": session.checkpoints,
            "skeleton_phases": session.skeleton_phases,
            "stage_findings": session.stage_findings,
            "route_decision": session.route_decision,
            "analysis_runs": session.analysis_runs,
            "provider_capabilities": provider_capabilities(),
        });
        if include_raw {
            payload["nodes"] = json!(session.nodes);
        }

        let artifact = match input.format {
            AuditFormat::Json => render_canonical_json(&payload)?,
            AuditFormat::Markdown => {
                render_audit_markdown(&audit_id, session, include_raw, &payload)
            }
        };

        Ok(ExportReasoningAuditResult {
            deliberation_id: session.deliberation_id.clone(),
            audit_id,
            payload,
            format: input.format,
            content_type: input.format.content_type().to_string(),
            artifact,
        })
    }

    fn evaluate_reasoning_quality(
        &self,
        input: EvaluateReasoningQualityInput,
    ) -> Result<ReasoningQualityReport, String> {
        let session = self
            .deliberations
            .get(&input.deliberation_id)
            .ok_or_else(|| "unknown deliberation_id".to_string())?;

        let n = session.nodes.len();
        let total_assumptions = session.assumptions.len();
        let risky_assumption_ids = blocking_assumption_ids(session);
        let falsified_assumption_ids = session
            .assumptions
            .values()
            .filter(|assumption| matches!(assumption.status, AssumptionStatus::Falsified))
            .map(|assumption| assumption.assumption_id.clone())
            .collect::<Vec<_>>();
        let total_verifications = session.verification_matrix.len();
        let verified_count = session
            .verification_matrix
            .iter()
            .filter(|e| matches!(e.status, VerificationStatus::Verified))
            .count();
        let verification_ratio = if total_verifications > 0 {
            verified_count as f64 / total_verifications as f64
        } else {
            0.0
        };

        let max_depth = session.graph_depth();
        let frontier_nodes = session.frontier.len();
        let avg_branching_factor = if n > 0 {
            session
                .children_by_parent
                .values()
                .map(|v| v.len() as f64)
                .sum::<f64>()
                / n as f64
        } else {
            0.0
        };
        let coverage_score = compute_coverage_score(session);
        let semantic_diversity_score = compute_diversity_score(session);
        let tag_diversity_score = compute_tag_diversity_score(session);
        let unique_branch_count = session.branch_index.len();
        let branch_size_distribution: Vec<BranchSizeEntry> = session
            .branch_index
            .iter()
            .map(|(id, nodes)| BranchSizeEntry {
                branch_id: id.clone(),
                node_count: nodes.len(),
            })
            .collect();

        let scores: Vec<f64> = session.nodes.values().filter_map(|n| n.score).collect();
        let avg_node_score = if scores.is_empty() {
            0.0
        } else {
            scores.iter().sum::<f64>() / scores.len() as f64
        };
        let score_variance = if scores.len() > 1 {
            let mean = avg_node_score;
            scores.iter().map(|s| (s - mean).powi(2)).sum::<f64>() / scores.len() as f64
        } else {
            0.0
        };
        let low_quality_fraction = if !scores.is_empty() {
            scores.iter().filter(|&&s| s < 0.30).count() as f64 / scores.len() as f64
        } else {
            0.0
        };
        let unverified_high_score_nodes: Vec<String> = session
            .nodes
            .values()
            .filter(|node| node.score.unwrap_or(0.0) > 0.65)
            .filter(|node| {
                !session.verification_matrix.iter().any(|e| {
                    matches!(e.status, VerificationStatus::Verified)
                        && node.content.len() > 20
                        && e.claim
                            .contains(&node.content[..node.content.len().min(25)])
                })
            })
            .map(|node| node.node_id.clone())
            .collect();

        let full_detection = input.bias_detection_level.as_deref().unwrap_or("full") != "basic";
        let mut cognitive_bias_flags = Vec::new();
        if let Some(f) = detect_anchoring_bias(session) {
            cognitive_bias_flags.push(f);
        }
        if let Some(f) = detect_confirmation_bias(session) {
            cognitive_bias_flags.push(f);
        }
        if full_detection {
            if let Some(f) = detect_availability_heuristic(session) {
                cognitive_bias_flags.push(f);
            }
            if let Some(f) = detect_bandwagon_effect(session) {
                cognitive_bias_flags.push(f);
            }
            if let Some(f) = detect_premature_closure(session) {
                cognitive_bias_flags.push(f);
            }
            if let Some(f) = detect_false_dichotomy(session) {
                cognitive_bias_flags.push(f);
            }
            if let Some(f) = detect_overconfidence_bias(session) {
                cognitive_bias_flags.push(f);
            }
        }

        let blind_spots = generate_blind_spots(session);

        let bias_penalty: f64 = cognitive_bias_flags
            .iter()
            .map(|f| match f.severity {
                BiasSeverity::High => 0.10,
                BiasSeverity::Medium => 0.05,
                BiasSeverity::Low => 0.02,
            })
            .sum::<f64>()
            .min(0.30);

        let overall_quality_score = (coverage_score * 0.25
            + semantic_diversity_score * 0.20
            + verification_ratio * 0.25
            + avg_node_score * 0.20
            + (1.0 - bias_penalty).max(0.70) * 0.10)
            .clamp(0.0, 1.0);
        let quality_tier = compute_quality_tier(overall_quality_score);

        let source_ids: Vec<String> = session.nodes.keys().cloned().collect();
        let mut report = ReasoningQualityReport {
            report_id: make_id("quality-report"),
            deliberation_id: session.deliberation_id.clone(),
            generated_at: chrono::Utc::now().to_rfc3339(),
            total_nodes: n,
            frontier_nodes,
            max_depth,
            avg_branching_factor,
            coverage_score,
            semantic_diversity_score,
            unique_branch_count,
            branch_size_distribution,
            tag_diversity_score,
            total_verifications,
            verified_count,
            verification_ratio,
            unverified_high_score_nodes,
            avg_node_score,
            score_variance,
            low_quality_fraction,
            total_assumptions,
            risky_assumption_ids,
            falsified_assumption_ids,
            cognitive_bias_flags,
            blind_spots,
            recommended_actions: vec![],
            overall_quality_score,
            quality_tier,
            analysis: heuristic_metadata("evaluate_reasoning_quality", source_ids),
        };

        if input.include_recommendations.unwrap_or(true) {
            report.recommended_actions = generate_recommendations(&report);
        }

        Ok(report)
    }

    fn add_thought_node(
        &mut self,
        input: AddThoughtNodeInput,
    ) -> Result<AddThoughtNodeResult, String> {
        let content = input.content.trim().to_string();
        if content.is_empty() {
            return Err("content must not be empty".to_string());
        }

        // Reject edge-only params without a parent before touching any state.
        let has_edge_params = input.edge_kind.is_some() || input.edge_note.is_some();
        if has_edge_params && input.parent_node_id.is_none() {
            return Err("edge_kind and edge_note require parent_node_id".to_string());
        }

        let session = self.get_mut(&input.deliberation_id)?;

        // Capacity checks atomically before any mutation.
        if session.nodes.len() >= session.limits.max_nodes as usize {
            return Err("capacity limit reached: max_nodes exceeded".to_string());
        }
        let will_create_edge = input.parent_node_id.is_some();
        if will_create_edge && session.edges.len() >= session.limits.max_edges as usize {
            return Err("capacity limit reached: max_edges exceeded".to_string());
        }

        let now = chrono::Utc::now().to_rfc3339();
        let node_id = make_id("node");
        let kind = input.edge_kind.unwrap_or(GraphEdgeKind::DependsOn);

        // Validate parent and cycle before any mutation.
        let parent_ids: Vec<String>;
        let edge_opt: Option<ThoughtEdge>;
        if let Some(ref parent_id) = input.parent_node_id {
            if !session.nodes.contains_key(parent_id.as_str()) {
                return Err(format!("unknown parent node: {parent_id}"));
            }
            if matches!(kind, GraphEdgeKind::DependsOn | GraphEdgeKind::Refines)
                && session.would_create_strict_cycle(&node_id, parent_id)
            {
                return Err("edge would create a strict graph cycle".to_string());
            }
            parent_ids = vec![parent_id.clone()];
            edge_opt = Some(ThoughtEdge {
                edge_id: make_id("edge"),
                from_node_id: node_id.clone(),
                to_node_id: parent_id.clone(),
                kind,
                note: input.edge_note.clone(),
                created_at: now.clone(),
                rationale: None,
                analogy_precision: None,
                temporal_hard: None,
                weight: Some(0.7),
            });
        } else {
            parent_ids = Vec::new();
            edge_opt = None;
        }

        let analysis = agent_authored_metadata("agent_authored_direct", parent_ids.clone());

        let mut node_tags = input.tags.unwrap_or_default();
        if !node_tags.contains(&"agent-authored".to_string()) {
            node_tags.push("agent-authored".to_string());
        }

        let node = DeliberationNode {
            node_id: node_id.clone(),
            parent_ids,
            content,
            branch_id: input.branch_id,
            created_at: now,
            score: None,
            tags: node_tags,
            provenance: analysis.clone(),
            node_type: ThoughtNodeType::Thought,
        };

        session.insert_node(node);
        if let Some(ref edge) = edge_opt {
            session.insert_edge(edge.clone());
        }
        if input.add_to_frontier.unwrap_or(true) {
            session.frontier.push(node_id.clone());
        }
        session.record_analysis(analysis.clone());

        Ok(AddThoughtNodeResult {
            deliberation_id: session.deliberation_id.clone(),
            node_id,
            parent_node_id: input.parent_node_id,
            edge_created: edge_opt,
            frontier_nodes: session.frontier.clone(),
            analysis,
        })
    }

    fn record_reasoning_action(
        &mut self,
        input: RecordReasoningActionInput,
    ) -> Result<RecordReasoningActionResult, String> {
        if input
            .tags
            .as_ref()
            .is_some_and(|tags| tags.iter().any(|tag| tag == "agent-authored"))
        {
            return Err(
                "invalid action tag: `agent-authored` is reserved for add_thought_node".to_string(),
            );
        }
        let session = self.get_mut(&input.deliberation_id)?;
        if session.nodes.len() >= session.limits.max_nodes as usize {
            return Err("capacity limit reached: max_nodes exceeded".to_string());
        }
        let parent_ids = if let Some(ref pid) = input.parent_node_id {
            if !session.nodes.contains_key(pid) {
                return Err(format!("unknown parent node: {pid}"));
            }
            vec![pid.clone()]
        } else {
            Vec::new()
        };
        let now = chrono::Utc::now().to_rfc3339();
        let node_id = make_id("node");
        let status = input
            .status
            .as_deref()
            .map(parse_action_status)
            .unwrap_or(ActionStatus::Planned);
        let content = format!(
            "[ACTION] tool={} status={:?}\nparams={}",
            input.tool_name,
            status,
            input.parameters.clone().unwrap_or_else(|| json!({}))
        );
        let analysis = heuristic_metadata("react_action", parent_ids.clone());
        let mut tags = vec!["react".to_string(), "action".to_string()];
        if let Some(extra) = input.tags {
            tags.extend(extra);
        }
        let node = DeliberationNode {
            node_id: node_id.clone(),
            parent_ids,
            content,
            branch_id: input.branch_id,
            created_at: now,
            score: None,
            tags,
            provenance: analysis.clone(),
            node_type: ThoughtNodeType::Action {
                tool_name: input.tool_name.clone(),
                parameters: input.parameters.clone().unwrap_or_else(|| json!({})),
                status,
            },
        };
        session.insert_node(node);
        if input.add_to_frontier.unwrap_or(false) {
            session.frontier.push(node_id.clone());
        }
        session.record_analysis(analysis.clone());
        Ok(RecordReasoningActionResult {
            deliberation_id: session.deliberation_id.clone(),
            action_node_id: node_id,
            frontier_nodes: session.frontier.clone(),
            analysis,
        })
    }

    fn record_reasoning_observation(
        &mut self,
        input: RecordReasoningObservationInput,
    ) -> Result<RecordReasoningObservationResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;
        match session.nodes.get(&input.action_node_id) {
            None => return Err(format!("unknown action_node_id: {}", input.action_node_id)),
            Some(node) if !matches!(node.node_type, ThoughtNodeType::Action { .. }) => {
                return Err(format!(
                    "invalid action_node_id; must reference an Action node: {}",
                    input.action_node_id
                ));
            }
            Some(_) => {}
        }
        if session.nodes.len() >= session.limits.max_nodes as usize {
            return Err("capacity limit reached: max_nodes exceeded".to_string());
        }
        let now = chrono::Utc::now().to_rfc3339();
        let node_id = make_id("node");
        let result = input.result.clone().unwrap_or_else(|| json!({}));
        let content = format!(
            "[OBSERVATION] action={}\nresult={}",
            input.action_node_id, result
        );
        let analysis = heuristic_metadata("react_observation", vec![input.action_node_id.clone()]);
        let node = DeliberationNode {
            node_id: node_id.clone(),
            parent_ids: vec![input.action_node_id.clone()],
            content,
            branch_id: Some("observation".to_string()),
            created_at: now,
            score: None,
            tags: vec![
                "react".to_string(),
                "observation".to_string(),
                "agent-authored".to_string(),
            ],
            provenance: analysis.clone(),
            node_type: ThoughtNodeType::Observation {
                action_node_id: input.action_node_id.clone(),
                result: result.clone(),
            },
        };
        let action_node = session
            .nodes
            .get_mut(&input.action_node_id)
            .expect("validated action node must remain present");
        if let ThoughtNodeType::Action {
            tool_name,
            parameters,
            status,
        } = &mut action_node.node_type
        {
            *status = ActionStatus::Complete;
            action_node.content = format!(
                "[ACTION] tool={} status={:?}\nparams={}",
                tool_name, status, parameters
            );
        }
        session.insert_node(node);
        session.record_analysis(analysis.clone());
        Ok(RecordReasoningObservationResult {
            deliberation_id: session.deliberation_id.clone(),
            observation_node_id: node_id,
            action_node_id: input.action_node_id,
            result,
            analysis,
        })
    }

    fn mcts_select_path(&self, input: MctsSelectPathInput) -> Result<MctsSelectPathResult, String> {
        let session = self
            .deliberations
            .get(&input.deliberation_id)
            .ok_or_else(|| "unknown deliberation_id".to_string())?;
        let root_ids = if let Some(ids) = input.root_node_ids.clone() {
            ids
        } else {
            session
                .nodes
                .values()
                .filter(|n| n.parent_ids.is_empty())
                .map(|n| n.node_id.clone())
                .collect()
        };
        if root_ids.is_empty() {
            return Err("no root nodes available for MCTS".to_string());
        }
        let views = session_node_views(session);
        let mcts = mcts_recommend_path(
            &views,
            &session.children_by_parent,
            &root_ids,
            sanitize_limit(i64::from(input.iterations.unwrap_or(40)), 5, 500),
            input.exploration_constant.unwrap_or(1.41),
        );
        Ok(MctsSelectPathResult {
            deliberation_id: session.deliberation_id.clone(),
            recommended_path: mcts.recommended_path,
            path_score: mcts.path_score,
            iterations_run: mcts.iterations_run,
            exploration_constant: mcts.exploration_constant,
            analysis: heuristic_metadata("mcts_structural", root_ids),
        })
    }

    fn apply_algorithm_template(
        &mut self,
        input: ApplyAlgorithmTemplateInput,
    ) -> Result<ApplyAlgorithmTemplateResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;

        // Validate root node exists
        if !session.nodes.contains_key(&input.root_node_id) {
            return Err(format!("unknown root_node_id: {}", input.root_node_id));
        }

        let now = chrono::Utc::now().to_rfc3339();
        let mut generated_node_ids = Vec::new();
        let mut template_edges = Vec::new();

        // Generate template-specific nodes and edges based on algorithm type
        match &input.template {
            AlgorithmTemplate::BinarySearch {
                predicate,
                lower_bound,
                upper_bound,
                midpoint_probe,
            } => {
                let lb_id = make_id("node");
                let ub_id = make_id("node");
                let mp_id = make_id("node");
                let pred_id = make_id("node");

                // Lower bound setup
                session.insert_node(DeliberationNode {
                    node_id: lb_id.clone(),
                    parent_ids: vec![input.root_node_id.clone()],
                    content: format!("Lower bound: {}", lower_bound),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "binary_search".to_string(),
                        "lower_bound".to_string(),
                    ],
                    provenance: heuristic_metadata(
                        "algorithm_of_thoughts",
                        vec![input.root_node_id.clone()],
                    ),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(lb_id.clone());

                // Upper bound setup
                session.insert_node(DeliberationNode {
                    node_id: ub_id.clone(),
                    parent_ids: vec![input.root_node_id.clone()],
                    content: format!("Upper bound: {}", upper_bound),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "binary_search".to_string(),
                        "upper_bound".to_string(),
                    ],
                    provenance: heuristic_metadata(
                        "algorithm_of_thoughts",
                        vec![input.root_node_id.clone()],
                    ),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(ub_id.clone());

                // Midpoint probe
                session.insert_node(DeliberationNode {
                    node_id: mp_id.clone(),
                    parent_ids: vec![lb_id.clone(), ub_id.clone()],
                    content: format!("Midpoint probe: {}", midpoint_probe),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "binary_search".to_string(),
                        "midpoint".to_string(),
                    ],
                    provenance: heuristic_metadata(
                        "algorithm_of_thoughts",
                        vec![lb_id.clone(), ub_id.clone()],
                    ),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(mp_id.clone());

                // Predicate evaluation
                session.insert_node(DeliberationNode {
                    node_id: pred_id.clone(),
                    parent_ids: vec![mp_id.clone()],
                    content: format!("Apply predicate: {}", predicate),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "binary_search".to_string(),
                        "predicate".to_string(),
                    ],
                    provenance: heuristic_metadata("algorithm_of_thoughts", vec![mp_id.clone()]),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(pred_id.clone());

                // Create depends_on edges
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: lb_id.clone(),
                    to_node_id: input.root_node_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Binary search: establish lower bound".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: ub_id.clone(),
                    to_node_id: input.root_node_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Binary search: establish upper bound".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: mp_id.clone(),
                    to_node_id: lb_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Binary search: compute midpoint".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: pred_id.clone(),
                    to_node_id: mp_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Binary search: evaluate predicate on midpoint".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
            }

            AlgorithmTemplate::DivideAndConquer {
                subproblems,
                merge_strategy,
                base_case,
            } => {
                let mut subproblem_ids = Vec::new();

                // Create base case node
                let base_id = make_id("node");
                session.insert_node(DeliberationNode {
                    node_id: base_id.clone(),
                    parent_ids: vec![input.root_node_id.clone()],
                    content: format!("Base case: {}", base_case),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "divide_and_conquer".to_string(),
                        "base_case".to_string(),
                    ],
                    provenance: heuristic_metadata(
                        "algorithm_of_thoughts",
                        vec![input.root_node_id.clone()],
                    ),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(base_id.clone());

                // Create subproblem nodes
                for (i, subproblem) in subproblems.iter().enumerate() {
                    let sp_id = make_id("node");
                    session.insert_node(DeliberationNode {
                        node_id: sp_id.clone(),
                        parent_ids: vec![base_id.clone()],
                        content: format!("Subproblem {}: {}", i + 1, subproblem),
                        branch_id: None,
                        created_at: now.clone(),
                        score: None,
                        tags: vec![
                            "algorithm_template".to_string(),
                            "divide_and_conquer".to_string(),
                            format!("subproblem_{}", i + 1),
                        ],
                        provenance: heuristic_metadata(
                            "algorithm_of_thoughts",
                            vec![base_id.clone()],
                        ),
                        node_type: ThoughtNodeType::default(),
                    });
                    generated_node_ids.push(sp_id.clone());
                    subproblem_ids.push(sp_id);
                }

                // Create merge node
                let merge_id = make_id("node");
                session.insert_node(DeliberationNode {
                    node_id: merge_id.clone(),
                    parent_ids: subproblem_ids.clone(),
                    content: format!("Merge solutions: {}", merge_strategy),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "divide_and_conquer".to_string(),
                        "merge".to_string(),
                    ],
                    provenance: heuristic_metadata("algorithm_of_thoughts", subproblem_ids.clone()),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(merge_id.clone());

                // Create edges
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: base_id.clone(),
                    to_node_id: input.root_node_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Divide-and-Conquer: establish base case".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });

                for (i, sp_id) in subproblem_ids.iter().enumerate() {
                    template_edges.push(ThoughtEdge {
                        edge_id: make_id("edge"),
                        from_node_id: sp_id.clone(),
                        to_node_id: base_id.clone(),
                        kind: GraphEdgeKind::DependsOn,
                        note: Some(format!("Divide-and-Conquer: solve subproblem {}", i + 1)),
                        created_at: now.clone(),
                        rationale: None,
                        analogy_precision: None,
                        temporal_hard: None,
                        weight: Some(1.0),
                    });
                }

                for sp_id in subproblem_ids.iter() {
                    template_edges.push(ThoughtEdge {
                        edge_id: make_id("edge"),
                        from_node_id: merge_id.clone(),
                        to_node_id: sp_id.clone(),
                        kind: GraphEdgeKind::DependsOn,
                        note: Some("Divide-and-Conquer: merge into solution".to_string()),
                        created_at: now.clone(),
                        rationale: None,
                        analogy_precision: None,
                        temporal_hard: None,
                        weight: Some(1.0),
                    });
                }
            }

            AlgorithmTemplate::ProofByContradiction {
                hypothesis,
                negated_hypothesis,
                contradiction_target,
            } => {
                let hyp_id = make_id("node");
                let neg_id = make_id("node");
                let contra_id = make_id("node");

                session.insert_node(DeliberationNode {
                    node_id: hyp_id.clone(),
                    parent_ids: vec![input.root_node_id.clone()],
                    content: format!("Hypothesis: {}", hypothesis),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "proof_by_contradiction".to_string(),
                        "hypothesis".to_string(),
                    ],
                    provenance: heuristic_metadata(
                        "algorithm_of_thoughts",
                        vec![input.root_node_id.clone()],
                    ),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(hyp_id.clone());

                session.insert_node(DeliberationNode {
                    node_id: neg_id.clone(),
                    parent_ids: vec![hyp_id.clone()],
                    content: format!("Assume negation: {}", negated_hypothesis),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "proof_by_contradiction".to_string(),
                        "negated".to_string(),
                    ],
                    provenance: heuristic_metadata("algorithm_of_thoughts", vec![hyp_id.clone()]),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(neg_id.clone());

                session.insert_node(DeliberationNode {
                    node_id: contra_id.clone(),
                    parent_ids: vec![neg_id.clone()],
                    content: format!("Derive contradiction: {}", contradiction_target),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "proof_by_contradiction".to_string(),
                        "contradiction".to_string(),
                    ],
                    provenance: heuristic_metadata("algorithm_of_thoughts", vec![neg_id.clone()]),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(contra_id.clone());

                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: hyp_id.clone(),
                    to_node_id: input.root_node_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Proof by contradiction: state hypothesis".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: neg_id.clone(),
                    to_node_id: hyp_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Proof by contradiction: assume negation".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: contra_id.clone(),
                    to_node_id: neg_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Proof by contradiction: derive impossibility".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
            }

            AlgorithmTemplate::Induction {
                base_case,
                inductive_hypothesis,
                inductive_step,
                conclusion,
            } => {
                let base_id = make_id("node");
                let hyp_id = make_id("node");
                let step_id = make_id("node");
                let concl_id = make_id("node");

                session.insert_node(DeliberationNode {
                    node_id: base_id.clone(),
                    parent_ids: vec![input.root_node_id.clone()],
                    content: format!("Base case: {}", base_case),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "induction".to_string(),
                        "base_case".to_string(),
                    ],
                    provenance: heuristic_metadata(
                        "algorithm_of_thoughts",
                        vec![input.root_node_id.clone()],
                    ),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(base_id.clone());

                session.insert_node(DeliberationNode {
                    node_id: hyp_id.clone(),
                    parent_ids: vec![base_id.clone()],
                    content: format!("Inductive hypothesis: {}", inductive_hypothesis),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "induction".to_string(),
                        "hypothesis".to_string(),
                    ],
                    provenance: heuristic_metadata("algorithm_of_thoughts", vec![base_id.clone()]),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(hyp_id.clone());

                session.insert_node(DeliberationNode {
                    node_id: step_id.clone(),
                    parent_ids: vec![hyp_id.clone()],
                    content: format!("Inductive step: {}", inductive_step),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "induction".to_string(),
                        "step".to_string(),
                    ],
                    provenance: heuristic_metadata("algorithm_of_thoughts", vec![hyp_id.clone()]),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(step_id.clone());

                session.insert_node(DeliberationNode {
                    node_id: concl_id.clone(),
                    parent_ids: vec![step_id.clone()],
                    content: format!("Conclusion: {}", conclusion),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "induction".to_string(),
                        "conclusion".to_string(),
                    ],
                    provenance: heuristic_metadata("algorithm_of_thoughts", vec![step_id.clone()]),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(concl_id.clone());

                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: base_id.clone(),
                    to_node_id: input.root_node_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Induction: prove base case".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: hyp_id.clone(),
                    to_node_id: base_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Induction: state inductive hypothesis".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: step_id.clone(),
                    to_node_id: hyp_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Induction: prove inductive step".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: concl_id,
                    to_node_id: step_id,
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Induction: conclude for all cases".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
            }

            AlgorithmTemplate::MeansEndsAnalysis {
                current_state,
                goal_state,
                operators,
                sub_goals,
            } => {
                let curr_id = make_id("node");
                let goal_id = make_id("node");
                let mut op_ids = Vec::new();

                session.insert_node(DeliberationNode {
                    node_id: curr_id.clone(),
                    parent_ids: vec![input.root_node_id.clone()],
                    content: format!("Current state: {}", current_state),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "means_ends".to_string(),
                        "current".to_string(),
                    ],
                    provenance: heuristic_metadata(
                        "algorithm_of_thoughts",
                        vec![input.root_node_id.clone()],
                    ),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(curr_id.clone());

                session.insert_node(DeliberationNode {
                    node_id: goal_id.clone(),
                    parent_ids: vec![input.root_node_id.clone()],
                    content: format!("Goal state: {}", goal_state),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "means_ends".to_string(),
                        "goal".to_string(),
                    ],
                    provenance: heuristic_metadata(
                        "algorithm_of_thoughts",
                        vec![input.root_node_id.clone()],
                    ),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(goal_id.clone());

                for (i, op) in operators.iter().enumerate() {
                    let op_id = make_id("node");
                    session.insert_node(DeliberationNode {
                        node_id: op_id.clone(),
                        parent_ids: vec![curr_id.clone(), goal_id.clone()],
                        content: format!("Operator {}: {}", i + 1, op),
                        branch_id: None,
                        created_at: now.clone(),
                        score: None,
                        tags: vec![
                            "algorithm_template".to_string(),
                            "means_ends".to_string(),
                            format!("operator_{}", i + 1),
                        ],
                        provenance: heuristic_metadata(
                            "algorithm_of_thoughts",
                            vec![curr_id.clone(), goal_id.clone()],
                        ),
                        node_type: ThoughtNodeType::default(),
                    });
                    generated_node_ids.push(op_id.clone());
                    op_ids.push(op_id);
                }

                // Create sub-goal nodes
                for (i, sg) in sub_goals.iter().enumerate() {
                    let sg_id = make_id("node");
                    session.insert_node(DeliberationNode {
                        node_id: sg_id.clone(),
                        parent_ids: op_ids.clone(),
                        content: format!("Sub-goal {}: {}", i + 1, sg),
                        branch_id: None,
                        created_at: now.clone(),
                        score: None,
                        tags: vec![
                            "algorithm_template".to_string(),
                            "means_ends".to_string(),
                            format!("subgoal_{}", i + 1),
                        ],
                        provenance: heuristic_metadata("algorithm_of_thoughts", op_ids.clone()),
                        node_type: ThoughtNodeType::default(),
                    });
                    generated_node_ids.push(sg_id);
                }

                // Create edges
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: curr_id.clone(),
                    to_node_id: input.root_node_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Means-Ends: identify current state".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: goal_id,
                    to_node_id: input.root_node_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Means-Ends: identify goal state".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
            }

            AlgorithmTemplate::DynamicProgramming {
                state_definition,
                recurrence_relation,
                base_cases,
                memoization_key,
            } => {
                let state_id = make_id("node");
                let recur_id = make_id("node");
                let mut base_ids = Vec::new();

                session.insert_node(DeliberationNode {
                    node_id: state_id.clone(),
                    parent_ids: vec![input.root_node_id.clone()],
                    content: format!("State definition: {}", state_definition),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "dynamic_programming".to_string(),
                        "state".to_string(),
                    ],
                    provenance: heuristic_metadata(
                        "algorithm_of_thoughts",
                        vec![input.root_node_id.clone()],
                    ),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(state_id.clone());

                for (i, base) in base_cases.iter().enumerate() {
                    let base_id = make_id("node");
                    session.insert_node(DeliberationNode {
                        node_id: base_id.clone(),
                        parent_ids: vec![state_id.clone()],
                        content: format!("Base case {}: {}", i + 1, base),
                        branch_id: None,
                        created_at: now.clone(),
                        score: None,
                        tags: vec![
                            "algorithm_template".to_string(),
                            "dynamic_programming".to_string(),
                            format!("base_{}", i + 1),
                        ],
                        provenance: heuristic_metadata(
                            "algorithm_of_thoughts",
                            vec![state_id.clone()],
                        ),
                        node_type: ThoughtNodeType::default(),
                    });
                    generated_node_ids.push(base_id.clone());
                    base_ids.push(base_id);
                }

                session.insert_node(DeliberationNode {
                    node_id: recur_id.clone(),
                    parent_ids: base_ids.clone(),
                    content: format!(
                        "Recurrence: {} (memoize by {})",
                        recurrence_relation, memoization_key
                    ),
                    branch_id: None,
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "algorithm_template".to_string(),
                        "dynamic_programming".to_string(),
                        "recurrence".to_string(),
                    ],
                    provenance: heuristic_metadata("algorithm_of_thoughts", base_ids.clone()),
                    node_type: ThoughtNodeType::default(),
                });
                generated_node_ids.push(recur_id.clone());

                // Create edges
                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: state_id.clone(),
                    to_node_id: input.root_node_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("Dynamic Programming: define state".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });

                for base_id in base_ids.iter() {
                    template_edges.push(ThoughtEdge {
                        edge_id: make_id("edge"),
                        from_node_id: base_id.clone(),
                        to_node_id: state_id.clone(),
                        kind: GraphEdgeKind::DependsOn,
                        note: Some("Dynamic Programming: establish base cases".to_string()),
                        created_at: now.clone(),
                        rationale: None,
                        analogy_precision: None,
                        temporal_hard: None,
                        weight: Some(1.0),
                    });
                }

                template_edges.push(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: recur_id,
                    to_node_id: state_id,
                    kind: GraphEdgeKind::DependsOn,
                    note: Some(
                        "Dynamic Programming: apply recurrence with memoization".to_string(),
                    ),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(1.0),
                });
            }
        }

        // Insert all template edges
        for edge in template_edges {
            session.insert_edge(edge);
        }

        // Add generated nodes to frontier if auto_expand
        if input.auto_expand {
            for node_id in &generated_node_ids {
                if !session.frontier.contains(node_id) {
                    session.frontier.push(node_id.clone());
                }
            }
        }

        let analysis = heuristic_metadata("algorithm_of_thoughts", generated_node_ids.clone());

        Ok(ApplyAlgorithmTemplateResult {
            deliberation_id: session.deliberation_id.clone(),
            template_type: format!("{:?}", input.template),
            generated_node_ids: generated_node_ids.clone(),
            frontier_nodes: session.frontier.clone(),
            analysis,
        })
    }

    fn replay_reasoning_session(
        &self,
        input: ReplayReasoningSessionInput,
    ) -> Result<ReplayReasoningSessionResult, String> {
        let session = self
            .deliberations
            .get(&input.deliberation_id)
            .ok_or_else(|| "unknown deliberation_id".to_string())?;
        let include_nodes = input.include_nodes.unwrap_or(true);
        let include_assumptions = input.include_assumptions.unwrap_or(true);
        let mut steps = Vec::new();

        if include_nodes {
            let mut nodes = session.nodes.values().collect::<Vec<_>>();
            nodes.sort_by(|a, b| {
                a.created_at
                    .cmp(&b.created_at)
                    .then(a.node_id.cmp(&b.node_id))
            });
            for node in nodes {
                let edge_kinds = session
                    .edges
                    .iter()
                    .filter(|edge| {
                        edge.from_node_id == node.node_id || edge.to_node_id == node.node_id
                    })
                    .map(|edge| format!("{:?}", edge.kind).to_lowercase())
                    .collect::<Vec<_>>();
                steps.push(ReplayStep {
                    sequence: steps.len() + 1,
                    item_type: "node".to_string(),
                    item_id: node.node_id.clone(),
                    summary: node.content.chars().take(220).collect(),
                    parent_ids: node.parent_ids.clone(),
                    edge_kinds,
                    status: node
                        .score
                        .map(|score| format!("score={score:.3}"))
                        .unwrap_or_else(|| "unscored".to_string()),
                    created_at: node.created_at.clone(),
                });
            }
        }

        if include_assumptions {
            let mut assumptions = session.assumptions.values().collect::<Vec<_>>();
            assumptions.sort_by(|a, b| {
                a.created_at
                    .cmp(&b.created_at)
                    .then(a.assumption_id.cmp(&b.assumption_id))
            });
            for assumption in assumptions {
                steps.push(ReplayStep {
                    sequence: steps.len() + 1,
                    item_type: "assumption".to_string(),
                    item_id: assumption.assumption_id.clone(),
                    summary: assumption.text.chars().take(220).collect(),
                    parent_ids: assumption.source_node_ids.clone(),
                    edge_kinds: Vec::new(),
                    status: format!("{:?}", assumption.status).to_lowercase(),
                    created_at: assumption.created_at.clone(),
                });
            }
        }

        for entry in &session.verification_matrix {
            steps.push(ReplayStep {
                sequence: steps.len() + 1,
                item_type: "verification".to_string(),
                item_id: format!("verification-{}", steps.len() + 1),
                summary: entry.claim.chars().take(220).collect(),
                parent_ids: entry.analysis.source_node_ids.clone(),
                edge_kinds: Vec::new(),
                status: format!("{:?}", entry.status).to_lowercase(),
                created_at: entry.analysis.generated_at.clone(),
            });
        }

        for checkpoint in &session.checkpoints {
            steps.push(ReplayStep {
                sequence: steps.len() + 1,
                item_type: "checkpoint".to_string(),
                item_id: checkpoint.checkpoint_id.clone(),
                summary: checkpoint.label.clone(),
                parent_ids: Vec::new(),
                edge_kinds: Vec::new(),
                status: format!("{:?}", checkpoint.route_decision).to_lowercase(),
                created_at: checkpoint.created_at.clone(),
            });
        }

        steps.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then(a.sequence.cmp(&b.sequence))
        });
        for (idx, step) in steps.iter_mut().enumerate() {
            step.sequence = idx + 1;
        }

        let blocking = blocking_assumption_ids(session);
        let unresolved_critical = unresolved_critical_claim_count(session);
        let convergence_recommendation = if !blocking.is_empty() || unresolved_critical > 0 {
            "gather_more_evidence".to_string()
        } else if session.frontier.len() > 1 {
            "converge_or_distill_frontier".to_string()
        } else {
            "ready_for_consensus_with_caveats".to_string()
        };

        Ok(ReplayReasoningSessionResult {
            deliberation_id: session.deliberation_id.clone(),
            steps,
            node_count: session.nodes.len(),
            assumption_count: session.assumptions.len(),
            verification_count: session.verification_matrix.len(),
            convergence_recommendation,
            blocking_assumption_ids: blocking,
        })
    }

    fn converge_reasoning(
        &mut self,
        input: ConvergeReasoningInput,
    ) -> Result<ConvergeReasoningResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;
        let strategy = input.strategy.unwrap_or(ConvergenceStrategy::Balanced);
        let require_verified_assumptions = input.require_verified_assumptions.unwrap_or(true);
        let analysis = heuristic_metadata("convergence_gate_heuristic", session.frontier.clone());

        let mut blocking_gaps = Vec::new();
        let mut blockers = if require_verified_assumptions {
            blocking_assumption_ids(session)
        } else {
            session
                .assumptions
                .values()
                .filter(|a| matches!(a.status, AssumptionStatus::Falsified))
                .map(|a| a.assumption_id.clone())
                .collect::<Vec<_>>()
        };
        blockers.sort();
        for assumption_id in &blockers {
            blocking_gaps.push(format!(
                "blocking assumption unresolved or falsified: {assumption_id}"
            ));
        }
        let unresolved_critical = unresolved_critical_claim_count(session);
        if unresolved_critical > 0 {
            blocking_gaps.push(format!(
                "{unresolved_critical} critical verification claim(s) remain unresolved"
            ));
        }

        let quality_score = quick_quality_score(session);
        let min_quality = match strategy {
            ConvergenceStrategy::Conservative => 0.65,
            ConvergenceStrategy::Balanced => 0.50,
            ConvergenceStrategy::Fast => 0.35,
        };
        if quality_score < min_quality {
            blocking_gaps.push(format!(
                "quality score {:.2} below {:?} convergence threshold {:.2}",
                quality_score, strategy, min_quality
            ));
        }

        let authorship = session_authorship(session);
        if authorship.frontier_scaffold_only {
            blocking_gaps.push(
                "Frontier is scaffold-only; add agent-authored nodes before convergence"
                    .to_string(),
            );
        } else if authorship.agent_authored == 0 && authorship.scaffold_nodes > 0 {
            blocking_gaps.push(
                "No agent-authored nodes in session; replace scaffolds with add_thought_node"
                    .to_string(),
            );
        }

        let ready = blocking_gaps.is_empty() && !session.frontier.is_empty();
        let (route_decision, summary_node_id) = if ready {
            if session.nodes.len() >= session.limits.max_nodes as usize {
                return Err("max_nodes reached; cannot create convergence summary".to_string());
            }
            let source_node_ids = session.frontier.clone();
            let summary_id = make_id("node");
            let now = chrono::Utc::now().to_rfc3339();
            let mut lines = Vec::new();
            for source_id in source_node_ids.iter().take(8) {
                if let Some(node) = session.nodes.get(source_id) {
                    let snippet = node
                        .content
                        .split(&['.', '\n'][..])
                        .map(str::trim)
                        .find(|s| !s.is_empty())
                        .unwrap_or("(empty)");
                    lines.push(format!(
                        "- [{source_id}] {}",
                        snippet.chars().take(160).collect::<String>()
                    ));
                }
            }
            let content = format!(
                "Convergence summary ({strategy:?}, quality={quality_score:.2})\n{}",
                lines.join("\n")
            );
            let node = DeliberationNode {
                node_id: summary_id.clone(),
                parent_ids: source_node_ids.clone(),
                content,
                branch_id: Some("converged".to_string()),
                created_at: now.clone(),
                score: Some(quality_score),
                tags: vec!["converged".to_string(), "checkpointed".to_string()],
                provenance: analysis.clone(),
                node_type: ThoughtNodeType::default(),
            };
            session.insert_node(node);
            for source_id in &source_node_ids {
                if session.edges.len() >= session.limits.max_edges as usize {
                    break;
                }
                if session.would_create_strict_cycle(&summary_id, source_id) {
                    continue;
                }
                session.insert_edge(ThoughtEdge {
                    edge_id: make_id("edge"),
                    from_node_id: summary_id.clone(),
                    to_node_id: source_id.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: Some("convergence summary depends on frontier node".to_string()),
                    created_at: now.clone(),
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: Some(0.7),
                });
            }
            session.frontier = vec![summary_id.clone()];
            (RouteDecision::ProceedWithCaveats, Some(summary_id))
        } else {
            (RouteDecision::GatherMoreEvidence, None)
        };

        session.route_decision = Some(route_decision);
        session.record_analysis(analysis.clone());
        let recommended_next_tools = if ready {
            vec![
                "consensus_answer".to_string(),
                "export_reasoning_audit".to_string(),
            ]
        } else {
            vec![
                "record_assumption".to_string(),
                "set_assumption_status".to_string(),
                "verify_thoughts".to_string(),
                "run_reasoning_checkpoint".to_string(),
            ]
        };

        Ok(ConvergeReasoningResult {
            deliberation_id: session.deliberation_id.clone(),
            ready,
            route_decision,
            blocking_gaps,
            recommended_next_tools,
            summary_node_id,
            frontier_nodes: session.frontier.clone(),
            quality_score,
            analysis,
        })
    }

    fn apply_reasoning_pattern(
        &mut self,
        input: ApplyReasoningPatternInput,
    ) -> Result<ApplyReasoningPatternResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;
        let focus = input.focus.clone().unwrap_or_else(|| session.goal.clone());
        let mut source_node_ids = if input.source_node_ids.is_empty() {
            session.frontier.clone()
        } else {
            input.source_node_ids.clone()
        };
        dedup_in_place(&mut source_node_ids);
        for node_id in &source_node_ids {
            if !session.nodes.contains_key(node_id) {
                return Err(format!("unknown source node: {node_id}"));
            }
        }
        let prompts = pattern_prompts(input.pattern, &focus);
        let create_nodes = input.create_nodes.unwrap_or(true);
        let analysis = heuristic_metadata("reasoning_pattern_registry", source_node_ids.clone());
        let mut created_node_ids = Vec::new();

        if create_nodes {
            for (idx, prompt) in prompts.iter().enumerate() {
                if session.nodes.len() >= session.limits.max_nodes as usize {
                    break;
                }
                let node_id = make_id("node");
                let now = chrono::Utc::now().to_rfc3339();
                let node = DeliberationNode {
                    node_id: node_id.clone(),
                    parent_ids: source_node_ids.clone(),
                    content: format!("{:?} pattern prompt {}: {prompt}", input.pattern, idx + 1),
                    branch_id: Some(format!("pattern-{:?}", input.pattern).to_lowercase()),
                    created_at: now.clone(),
                    score: None,
                    tags: vec![
                        "pattern".to_string(),
                        format!("{:?}", input.pattern).to_lowercase(),
                    ],
                    provenance: analysis.clone(),
                    node_type: ThoughtNodeType::default(),
                };
                session.insert_node(node);
                created_node_ids.push(node_id.clone());
                for source_id in &source_node_ids {
                    if session.edges.len() >= session.limits.max_edges as usize {
                        break;
                    }
                    if session.would_create_strict_cycle(&node_id, source_id) {
                        continue;
                    }
                    session.insert_edge(ThoughtEdge {
                        edge_id: make_id("edge"),
                        from_node_id: node_id.clone(),
                        to_node_id: source_id.clone(),
                        kind: GraphEdgeKind::DependsOn,
                        note: Some("pattern prompt depends on source context".to_string()),
                        created_at: now.clone(),
                        rationale: None,
                        analogy_precision: None,
                        temporal_hard: None,
                        weight: Some(0.7),
                    });
                }
            }
            if !created_node_ids.is_empty() {
                session.frontier = created_node_ids.clone();
            }
        }
        session.record_analysis(analysis.clone());

        Ok(ApplyReasoningPatternResult {
            deliberation_id: session.deliberation_id.clone(),
            pattern: input.pattern,
            focus,
            generated_prompts: prompts,
            created_node_ids,
            recommended_tools: pattern_recommended_tools(input.pattern),
            analysis,
        })
    }

    fn run_reasoning_checkpoint(
        &mut self,
        input: RunReasoningCheckpointInput,
    ) -> Result<RunReasoningCheckpointResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;
        let quality_score = quick_quality_score(session);
        let quality_tier = compute_quality_tier(quality_score);
        let mut blocking_gaps = Vec::new();
        for assumption_id in blocking_assumption_ids(session) {
            blocking_gaps.push(format!("assumption gate unresolved: {assumption_id}"));
        }
        let unresolved_critical = unresolved_critical_claim_count(session);
        if unresolved_critical > 0 {
            blocking_gaps.push(format!(
                "{unresolved_critical} critical verification claim(s) unresolved"
            ));
        }
        let fail_threshold = input.fail_threshold.unwrap_or(0.50).clamp(0.0, 1.0);
        if quality_score < fail_threshold {
            blocking_gaps.push(format!(
                "quality score {:.2} below checkpoint threshold {:.2}",
                quality_score, fail_threshold
            ));
        }
        let route_decision = if blocking_gaps.is_empty() {
            RouteDecision::ProceedWithCaveats
        } else {
            RouteDecision::GatherMoreEvidence
        };
        let checkpoint = QualityCheckpoint {
            checkpoint_id: make_id("checkpoint"),
            label: input
                .label
                .unwrap_or_else(|| "reasoning checkpoint".to_string()),
            created_at: chrono::Utc::now().to_rfc3339(),
            quality_score,
            quality_tier,
            route_decision,
            blocking_gaps: blocking_gaps.clone(),
            recommended_tools: if blocking_gaps.is_empty() {
                vec![
                    "converge_reasoning".to_string(),
                    "consensus_answer".to_string(),
                ]
            } else {
                vec![
                    "apply_reasoning_pattern".to_string(),
                    "record_assumption".to_string(),
                    "verify_thoughts".to_string(),
                ]
            },
        };
        session.route_decision = Some(route_decision);
        session.checkpoints.push(checkpoint.clone());
        Ok(RunReasoningCheckpointResult {
            deliberation_id: session.deliberation_id.clone(),
            checkpoint,
        })
    }

    fn plan_tool_sequence(
        &self,
        input: PlanToolSequenceInput,
    ) -> Result<PlanToolSequenceResult, String> {
        if let Some(deliberation_id) = &input.deliberation_id
            && !self.deliberations.contains_key(deliberation_id)
        {
            return Err("unknown deliberation_id".to_string());
        }
        let mut routed = route_intent(&input.objective, &self.aliases);
        let stage = input.stage.unwrap_or_else(|| {
            if routed.inferred_modes.iter().any(|m| m == "verification") {
                "verification".to_string()
            } else if routed.inferred_modes.iter().any(|m| m == "got") {
                "convergence".to_string()
            } else {
                "exploration".to_string()
            }
        });
        let extra_tools = match canonical_token(&stage).as_str() {
            "assumption" | "assumptions" | "premise" => {
                vec![
                    "record_assumption",
                    "set_assumption_status",
                    "run_reasoning_checkpoint",
                ]
            }
            "convergence" | "consensus" | "decision" => {
                vec![
                    "run_reasoning_checkpoint",
                    "converge_reasoning",
                    "consensus_answer",
                ]
            }
            "replay" | "audit" | "trace" => {
                vec![
                    "replay_reasoning_session",
                    "export_reasoning_audit",
                    "export_memory_snapshot",
                ]
            }
            "pattern" | "exploration" | "expand" => {
                vec![
                    "apply_reasoning_pattern",
                    "expand_thoughts",
                    "score_thoughts",
                    "prune_thoughts",
                ]
            }
            "sot" | "skeleton" | "skeletonofthought" | "outlinefirst" => {
                vec![
                    "start_skeleton_of_thought",
                    "run_skeleton_elaboration",
                    "run_reasoning_checkpoint",
                    "converge_reasoning",
                ]
            }
            _ => vec![
                "plan_tool_sequence",
                "start_deliberation",
                "run_reasonkit_pipeline",
            ],
        };
        routed
            .tool_plan
            .extend(extra_tools.into_iter().map(ToString::to_string));
        dedup_in_place(&mut routed.tool_plan);

        let available = input
            .available_tools
            .as_ref()
            .map(|tools| tools.iter().map(tool_name).collect::<HashSet<String>>());
        let mut omitted_tools = Vec::new();
        let mut steps = Vec::new();
        for tool in routed.tool_plan {
            if let Some(available) = &available
                && !available.contains(&tool)
            {
                omitted_tools.push(tool);
                continue;
            }
            steps.push(ToolPlanStep {
                step: steps.len() + 1,
                tool: tool.clone(),
                why: explain_tool(&tool),
                preconditions: tool_preconditions(&tool),
                expected_evidence: tool_expected_evidence(&tool),
                arguments_template: input
                    .include_argument_templates
                    .unwrap_or(true)
                    .then(|| argument_template(&tool)),
            });
        }

        Ok(PlanToolSequenceResult {
            objective: input.objective,
            stage,
            steps,
            omitted_unavailable_tools: omitted_tools,
            fallback_tools: vec![
                "sequentialthinking_tools".to_string(),
                "add_thought_node".to_string(),
                "export_reasoning_audit".to_string(),
            ],
            analysis: heuristic_metadata("stage_aware_tool_planner", Vec::new()),
        })
    }

    fn export_memory_snapshot(
        &self,
        input: ExportMemorySnapshotInput,
    ) -> Result<ExportMemorySnapshotResult, String> {
        let session = self
            .deliberations
            .get(&input.deliberation_id)
            .ok_or_else(|| "unknown deliberation_id".to_string())?;
        let sink = input.sink.unwrap_or(MemorySinkKind::LocalJson);
        let include_raw = input.include_raw_thoughts.unwrap_or(false);
        let mut payload = json!({
            "snapshot_id": make_id("memory-snapshot"),
            "deliberation_id": session.deliberation_id,
            "session_id": session.session_id,
            "goal": session.goal,
            "frontier": session.frontier,
            "route_decision": session.route_decision,
            "assumptions": session.assumptions,
            "verification_matrix": session.verification_matrix,
            "checkpoints": session.checkpoints,
            "skeleton_phases": session.skeleton_phases,
            "analysis_runs": session.analysis_runs,
            "summary": {
                "node_count": session.nodes.len(),
                "edge_count": session.edges.len(),
                "assumption_count": session.assumptions.len(),
                "skeleton_phase_count": session.skeleton_phases.len(),
                "quality_score": quick_quality_score(session),
            }
        });
        if include_raw {
            payload["nodes"] = json!(session.nodes);
            payload["edges"] = json!(session.edges);
        }
        let status = match sink {
            MemorySinkKind::LocalJson => "payload_ready",
            MemorySinkKind::Recall | MemorySinkKind::MemoryMcp | MemorySinkKind::VectorStore => {
                "boundary_unavailable"
            }
        }
        .to_string();
        let limitations = match sink {
            MemorySinkKind::LocalJson => {
                vec!["snapshot is returned to caller; no external write is performed".to_string()]
            }
            _ => vec![
                "external memory sink integration is a boundary only in this build".to_string(),
                "caller must persist the returned payload through its own memory provider"
                    .to_string(),
            ],
        };

        Ok(ExportMemorySnapshotResult {
            deliberation_id: session.deliberation_id.clone(),
            sink,
            status,
            payload,
            limitations,
            analysis: heuristic_metadata("memory_snapshot_boundary", session.frontier.clone()),
        })
    }

    fn get_deliberation_history(&self, input: GetHistoryInput) -> Result<HistoryResult, String> {
        let deliberation_id = input
            .deliberation_id
            .as_deref()
            .ok_or_else(|| "missing deliberation_id".to_string())?;
        let session = self
            .deliberations
            .get(deliberation_id)
            .ok_or_else(|| "unknown deliberation_id".to_string())?;

        let mut nodes = session.nodes.values().collect::<Vec<_>>();
        nodes.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.node_id.cmp(&b.node_id))
        });
        if let Some(branch_id) = input.branch_id {
            nodes.retain(|node| node.branch_id.as_deref() == Some(branch_id.as_str()));
        }
        let limit = sanitize_limit(
            input.limit.unwrap_or(DEFAULT_HISTORY_LIMIT as i64),
            DEFAULT_HISTORY_LIMIT,
            MAX_HISTORY_LIMIT,
        );
        let take_from = nodes.len().saturating_sub(limit);
        let total = nodes.len();
        let thoughts = nodes
            .into_iter()
            .skip(take_from)
            .enumerate()
            .map(|(idx, node)| ThoughtRecord {
                session_id: session.session_id.clone(),
                thought: format!("[{}] {}", node.node_id, node.content),
                thought_number: (take_from + idx + 1) as i64,
                total_thoughts: total as i64,
                next_thought_needed: false,
                is_revision: None,
                revises_thought: None,
                branch_from_thought: None,
                branch_id: node.branch_id.clone(),
                needs_more_thoughts: None,
                available_tools: None,
                recommended_tools: None,
                remaining_steps: None,
                created_at: node.created_at.clone(),
            })
            .collect::<Vec<_>>();

        let mut branches = session
            .branch_index
            .keys()
            .cloned()
            .collect::<Vec<String>>();
        branches.sort();

        Ok(HistoryResult {
            session_id: session.session_id.clone(),
            deliberation_id: Some(session.deliberation_id.clone()),
            branches,
            history_length: total,
            thoughts,
            node_count: Some(session.nodes.len()),
            frontier: Some(session.frontier.clone()),
            guidance: Some(vec![
                "This is deliberation graph history, not sequential-thinking scratchpad history."
                    .to_string(),
                "For complete graph structure, read reasoning://session/{deliberation_id}/graph."
                    .to_string(),
                "Use node_id values, `frontier`, `root`, or 1-based indexes with graph tools."
                    .to_string(),
            ]),
        })
    }

    fn resolve_node_refs(
        &self,
        deliberation_id: &str,
        refs: Vec<String>,
    ) -> Result<Vec<String>, String> {
        let session = self
            .deliberations
            .get(deliberation_id)
            .ok_or_else(|| "unknown deliberation_id".to_string())?;
        if refs.is_empty() {
            return Ok(Vec::new());
        }

        let mut ordered = session.nodes.values().collect::<Vec<_>>();
        ordered.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.node_id.cmp(&b.node_id))
        });
        let roots = ordered
            .iter()
            .filter(|node| node.parent_ids.is_empty())
            .map(|node| node.node_id.clone())
            .collect::<Vec<_>>();

        let mut resolved = Vec::new();
        for raw in refs {
            let key = raw.trim();
            if key.is_empty() {
                continue;
            }
            let canonical = canonical_token(key);
            let ids = if matches!(
                canonical.as_str(),
                "frontier" | "currentfrontier" | "current" | "latest" | "leaves"
            ) {
                session.frontier.clone()
            } else if matches!(canonical.as_str(), "root" | "roots" | "initial") {
                roots.clone()
            } else if session.nodes.contains_key(key) {
                vec![key.to_string()]
            } else if let Some(index) = canonical
                .strip_prefix("thought")
                .and_then(|suffix| suffix.parse::<usize>().ok())
            {
                match ordered.get(index.saturating_sub(1)) {
                    Some(node) if index > 0 => vec![node.node_id.clone()],
                    _ => {
                        return Err(format!(
                            "unknown thought reference `{key}`; quick-thinking thought numbers are not graph node IDs. Use a real node_id, `frontier`, `root`, or a valid 1-based graph index."
                        ));
                    }
                }
            } else if let Ok(index) = key.parse::<usize>() {
                if index == 0 {
                    return Err(
                        "node reference `0` is invalid; numeric node references are 1-based"
                            .to_string(),
                    );
                }
                match ordered.get(index - 1) {
                    Some(node) => vec![node.node_id.clone()],
                    None => {
                        return Err(format!(
                            "unknown node reference `{key}`; numeric references are 1-based over creation order, and this deliberation has {} node(s)",
                            ordered.len()
                        ));
                    }
                }
            } else {
                return Err(format!(
                    "unknown node reference `{key}`; use a real node_id, `frontier`, `root`, or a 1-based creation-order index"
                ));
            };

            for node_id in ids {
                if !resolved.contains(&node_id) {
                    resolved.push(node_id);
                }
            }
        }

        Ok(resolved)
    }

    fn get_mut(&mut self, deliberation_id: &str) -> Result<&mut DeliberationSession, String> {
        self.deliberations
            .get_mut(deliberation_id)
            .ok_or_else(|| "unknown deliberation_id".to_string())
    }

    fn session_coaching(
        &self,
        deliberation_id: &str,
        last_tool: Option<&str>,
    ) -> Result<(NextAction, GraphAuthorshipStats, Vec<String>), String> {
        let session = self
            .deliberations
            .get(deliberation_id)
            .ok_or_else(|| "unknown deliberation_id".to_string())?;
        let authorship = session_authorship(session);
        let unresolved_critical = session
            .verification_matrix
            .iter()
            .filter(|e| {
                e.critical
                    && matches!(
                        e.status,
                        VerificationStatus::SourceConflict | VerificationStatus::DataDeficit
                    )
            })
            .count();
        let blockers = blocking_assumption_ids(session);
        let next_action = compute_next_action(
            &authorship,
            &session.frontier,
            unresolved_critical,
            &blockers,
            last_tool,
        );
        let quality = quick_quality_score(session);
        let mode_label = format!("{:?}", session.mode).to_ascii_lowercase();
        let warnings: Vec<String> =
            detect_failure_patterns(&mode_label, &authorship, quality, unresolved_critical)
                .into_iter()
                .map(|r| format!("{}: {}", r.pattern_id, r.intervention))
                .collect();
        Ok((next_action, authorship, warnings))
    }

    #[cfg(test)]
    fn get(&self, deliberation_id: &str) -> Option<&DeliberationSession> {
        self.deliberations.get(deliberation_id)
    }

    fn set_rubric(
        &mut self,
        input: SetScoringRubricInput,
    ) -> Result<SetScoringRubricResult, String> {
        let session = self.get_mut(&input.deliberation_id)?;

        if input.reset.unwrap_or(false) {
            session.session_weights = None;
            return Ok(SetScoringRubricResult {
                deliberation_id: input.deliberation_id,
                effective_weights: weights_to_public(&ScoreWeights::default()),
                preset_applied: None,
                reset: true,
            });
        }

        let preset_name = input.preset.as_deref().map(canonical_token);
        let base = match preset_name.as_deref() {
            Some("creative") => ScoreWeights {
                correctness_proxy: 0.15,
                evidence_quality: 0.10,
                risk: 0.15,
                cost: 0.10,
                novelty: 0.50,
            },
            Some("analytical") => ScoreWeights {
                correctness_proxy: 0.40,
                evidence_quality: 0.30,
                risk: 0.15,
                cost: 0.05,
                novelty: 0.10,
            },
            Some("decision") => ScoreWeights {
                correctness_proxy: 0.25,
                evidence_quality: 0.30,
                risk: 0.25,
                cost: 0.10,
                novelty: 0.10,
            },
            Some("research") => ScoreWeights {
                correctness_proxy: 0.25,
                evidence_quality: 0.45,
                risk: 0.15,
                cost: 0.05,
                novelty: 0.10,
            },
            _ => session.session_weights.clone().unwrap_or_default(),
        };

        let merged = ScoreWeights {
            correctness_proxy: input
                .correctness_proxy_weight
                .unwrap_or(base.correctness_proxy),
            evidence_quality: input
                .evidence_quality_weight
                .unwrap_or(base.evidence_quality),
            risk: input.certainty_weight.unwrap_or(base.risk),
            cost: input.conciseness_weight.unwrap_or(base.cost),
            novelty: input.novelty_weight.unwrap_or(base.novelty),
        }
        .normalize();

        session.session_weights = Some(merged.clone());

        Ok(SetScoringRubricResult {
            deliberation_id: input.deliberation_id,
            effective_weights: weights_to_public(&merged),
            preset_applied: preset_name,
            reset: false,
        })
    }
}

fn evaluate_claim_status(
    evidence: &[EvidenceItem],
    policy: &VerificationPolicy,
    critical: bool,
) -> VerificationStatus {
    if evidence.is_empty() {
        return VerificationStatus::DataDeficit;
    }

    let has_tier1_unambiguous = evidence.iter().any(|e| {
        matches!(e.tier, EvidenceTier::Tier1) && e.unambiguous && e.supports && !e.contradictory
    });
    if has_tier1_unambiguous {
        let contradictory = evidence.iter().any(|e| e.contradictory);
        if contradictory {
            return VerificationStatus::SourceConflict;
        }
        return VerificationStatus::Verified;
    }

    if critical && policy.require_tier1_unambiguous_for_critical {
        return VerificationStatus::DataDeficit;
    }

    let supports = evidence
        .iter()
        .filter(|e| {
            e.supports
                && !e.contradictory
                && (policy.allow_tier3_for_independence || !matches!(e.tier, EvidenceTier::Tier3))
        })
        .collect::<Vec<_>>();
    let contradictory = evidence.iter().any(|e| e.contradictory);
    if contradictory {
        return VerificationStatus::SourceConflict;
    }

    let unique_groups = supports
        .iter()
        .map(|e| e.independence_group.as_str())
        .collect::<HashSet<_>>()
        .len();
    if unique_groups >= policy.min_independent_groups as usize {
        VerificationStatus::Verified
    } else {
        VerificationStatus::DataDeficit
    }
}

fn normalize_claim_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn render_canonical_json(payload: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(&canonicalize_json(payload))
        .map_err(|err| format!("audit JSON rendering failed: {err}"))
}

fn canonicalize_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys = map.keys().collect::<Vec<_>>();
            keys.sort();
            let mut sorted = Map::new();
            for key in keys {
                sorted.insert(key.clone(), canonicalize_json(&map[key]));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize_json).collect()),
        _ => value.clone(),
    }
}

fn render_audit_markdown(
    audit_id: &str,
    session: &DeliberationSession,
    include_raw_thoughts: bool,
    payload: &Value,
) -> String {
    let route = session
        .route_decision
        .as_ref()
        .map(audit_label)
        .unwrap_or_else(|| "not_recorded".to_string());
    let active_mode = payload
        .pointer("/provider_capabilities/active_mode")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let semantic_engine = payload
        .pointer("/provider_capabilities/semantic_engine")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let mut providers = Vec::new();
    for analysis in &session.analysis_runs {
        if let Some(provider) = &analysis.provider {
            providers.push(provider.clone());
        }
    }
    for entry in &session.verification_matrix {
        if let Some(provider) = &entry.analysis.provider {
            providers.push(provider.clone());
        }
    }
    for assumption in session.assumptions.values() {
        if let Some(provider) = &assumption.analysis.provider {
            providers.push(provider.clone());
        }
    }
    for stage in &session.stage_findings {
        if let Some(provider) = &stage.analysis.provider {
            providers.push(provider.clone());
        }
    }
    for node in session.nodes.values() {
        if let Some(provider) = &node.provenance.provider {
            providers.push(provider.clone());
        }
    }
    providers.sort();
    providers.dedup();
    let providers = if providers.is_empty() {
        "none recorded".to_string()
    } else {
        providers.join(", ")
    };

    let mut out = String::from("# Reasoning Audit\n\n");
    out.push_str("## Audit metadata\n\n");
    out.push_str("| Field | Value |\n| --- | --- |\n");
    push_markdown_row(&mut out, &["Audit ID", audit_id]);
    push_markdown_row(&mut out, &["Deliberation ID", &session.deliberation_id]);
    push_markdown_row(&mut out, &["Session", &session.session_id]);
    push_markdown_row(&mut out, &["Mode", &audit_label(&session.mode)]);
    push_markdown_row(&mut out, &["Profile", &audit_label(&session.profile)]);
    push_markdown_row(&mut out, &["Goal", &session.goal]);
    push_markdown_row(&mut out, &["Route decision", &route]);

    out.push_str("\n## Provenance and provider boundaries\n\n");
    if active_mode == "heuristic" {
        out.push_str(
            "> **HEURISTIC OUTPUT:** ReasonKit supplied deterministic structural analysis; no model-backed semantic verification is implied.\n\n",
        );
    } else {
        out.push_str("> **PROVIDER-BACKED OUTPUT:** Review the provider metadata below.\n\n");
    }
    out.push_str("| Field | Value |\n| --- | --- |\n");
    push_markdown_row(&mut out, &["Active analysis mode", active_mode]);
    push_markdown_row(&mut out, &["Semantic engine", semantic_engine]);
    push_markdown_row(&mut out, &["Recorded providers", &providers]);
    push_markdown_row(
        &mut out,
        &[
            "Boundary",
            "Model- and retrieval-backed claims remain fail-closed unless a real provider binding is active; canonical provider details remain in payload.provider_capabilities.",
        ],
    );

    out.push_str("\n## Verification matrix\n\n");
    out.push_str("| Claim | Critical | Status | Evidence sources |\n| --- | --- | --- | --- |\n");
    let mut verification = session.verification_matrix.iter().collect::<Vec<_>>();
    verification.sort_by(|left, right| left.claim.cmp(&right.claim));
    if verification.is_empty() {
        push_markdown_row(&mut out, &["none", "no", "not_recorded", "none"]);
    } else {
        for entry in verification {
            let mut sources = entry
                .evidence
                .iter()
                .map(|evidence| format!("{} ({})", evidence.source, audit_label(&evidence.tier)))
                .collect::<Vec<_>>();
            sources.sort();
            sources.dedup();
            let sources = if sources.is_empty() {
                "none".to_string()
            } else {
                sources.join(", ")
            };
            push_markdown_row(
                &mut out,
                &[
                    &entry.claim,
                    if entry.critical { "yes" } else { "no" },
                    &audit_label(&entry.status),
                    &sources,
                ],
            );
        }
    }

    out.push_str("\n## Assumptions\n\n");
    out.push_str("| ID | Assumption | Status | Criticality |\n| --- | --- | --- | --- |\n");
    let mut assumptions = session.assumptions.values().collect::<Vec<_>>();
    assumptions.sort_by(|left, right| left.assumption_id.cmp(&right.assumption_id));
    if assumptions.is_empty() {
        push_markdown_row(&mut out, &["none", "none", "not_recorded", "none"]);
    } else {
        for assumption in assumptions {
            push_markdown_row(
                &mut out,
                &[
                    &assumption.assumption_id,
                    &assumption.text,
                    &audit_label(&assumption.status),
                    &audit_label(&assumption.criticality),
                ],
            );
        }
    }

    out.push_str("\n## Quality checkpoints\n\n");
    out.push_str("| ID | Label | Route | Blocking gaps |\n| --- | --- | --- | --- |\n");
    let mut checkpoints = session.checkpoints.iter().collect::<Vec<_>>();
    checkpoints.sort_by(|left, right| left.checkpoint_id.cmp(&right.checkpoint_id));
    if checkpoints.is_empty() {
        push_markdown_row(&mut out, &["none", "none", "not_recorded", "none"]);
    } else {
        for checkpoint in checkpoints {
            push_markdown_row(
                &mut out,
                &[
                    &checkpoint.checkpoint_id,
                    &checkpoint.label,
                    &audit_label(&checkpoint.route_decision),
                    &sorted_markdown_values(&checkpoint.blocking_gaps),
                ],
            );
        }
    }

    out.push_str("\n## Pipeline gates\n\n");
    out.push_str("| Stage | Gate | Blockers |\n| --- | --- | --- |\n");
    let mut stages = session.stage_findings.iter().collect::<Vec<_>>();
    stages.sort_by(|left, right| left.stage.cmp(&right.stage));
    if stages.is_empty() {
        push_markdown_row(&mut out, &["none", "not_recorded", "none"]);
    } else {
        for stage in stages {
            push_markdown_row(
                &mut out,
                &[
                    &stage.stage,
                    if stage.gate_passed {
                        "passed"
                    } else {
                        "blocked"
                    },
                    &sorted_markdown_values(&stage.gate_blockers),
                ],
            );
        }
    }

    out.push_str("\n## Raw thoughts\n\n");
    if include_raw_thoughts {
        out.push_str("| Node ID | Branch | Provider | Content |\n| --- | --- | --- | --- |\n");
        let mut nodes = session.nodes.values().collect::<Vec<_>>();
        nodes.sort_by(|left, right| left.node_id.cmp(&right.node_id));
        for node in nodes {
            push_markdown_row(
                &mut out,
                &[
                    &node.node_id,
                    node.branch_id.as_deref().unwrap_or("none"),
                    node.provenance.provider.as_deref().unwrap_or("none"),
                    &node.content,
                ],
            );
        }
    } else {
        out.push_str(
            "Raw node content omitted. Re-export with `include_raw_thoughts=true` only when disclosure is appropriate.\n",
        );
    }

    out
}

fn audit_label<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "unknown".to_string())
}

fn sorted_markdown_values(values: &[String]) -> String {
    if values.is_empty() {
        return "none".to_string();
    }
    let mut values = values.to_vec();
    values.sort();
    values.dedup();
    values.join("\n")
}

fn push_markdown_row(out: &mut String, cells: &[&str]) {
    out.push_str("| ");
    out.push_str(
        &cells
            .iter()
            .map(|cell| markdown_table_cell(cell))
            .collect::<Vec<_>>()
            .join(" | "),
    );
    out.push_str(" |\n");
}

fn markdown_table_cell(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\\', "\\\\")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('|', "\\|")
        .replace('!', "&#33;")
        .replace('[', "&#91;")
        .replace(']', "&#93;")
        .replace('(', "&#40;")
        .replace(')', "&#41;")
        .replace('*', "&#42;")
        .replace('_', "&#95;")
        .replace('`', "&#96;")
        .replace('~', "&#126;")
        .replace('\n', "<br>")
}

fn has_any_ci<S: AsRef<str>>(text: &str, needles: &[S]) -> bool {
    needles
        .iter()
        .map(|n| n.as_ref().to_lowercase())
        .any(|n| text.contains(&n))
}

fn has_any_ci_groups(text: &str, groups: &[&[String]]) -> bool {
    groups.iter().any(|group| has_any_ci(text, group))
}

fn dedup_in_place(values: &mut Vec<String>) {
    let mut seen = HashSet::new();
    values.retain(|v| seen.insert(v.clone()));
}

fn normalize_alias_list(values: Vec<String>) -> Vec<String> {
    let mut out = values
        .into_iter()
        .map(|v| v.trim().to_lowercase())
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>();
    dedup_in_place(&mut out);
    out
}

fn extend_unique(dest: &mut Vec<String>, add: &[String]) {
    let mut set = dest.iter().cloned().collect::<HashSet<_>>();
    for value in add {
        let value = value.trim().to_lowercase();
        if !value.is_empty() && set.insert(value.clone()) {
            dest.push(value);
        }
    }
}

fn explain_tool(tool: &str) -> String {
    match tool {
        "reasoning_autopilot" => {
            "Auto mode: route intent and run the default audited reasoning flow.".to_string()
        }
        "run_thinking_mode" => {
            "Execute Auto, Quick, Explore, Map, Sketch, or Test as one audited workflow."
                .to_string()
        }
        "reasoning_intent_router" => {
            "Translate normal wording into Thinking Modes and MCP tool calls.".to_string()
        }
        "sequentialthinking_tools" => "Quick linear thought capture (CoT baseline).".to_string(),
        "get_thinking_history" => "Inspect current quick-thought assumptions.".to_string(),
        "start_deliberation" => "Open structured deep reasoning session.".to_string(),
        "expand_thoughts" => "Create heuristic alternatives/branches from frontier.".to_string(),
        "start_skeleton_of_thought" => {
            "Create a routed Skeleton-of-Thought phase with scaffold skeleton nodes.".to_string()
        }
        "run_skeleton_elaboration" => {
            "Elaborate SoT skeletons into prompt packs or bounded scaffold nodes.".to_string()
        }
        "score_thoughts" => "Rank candidates by weighted heuristic proxies.".to_string(),
        "prune_thoughts" => "Keep best/diverse candidates, remove weak branches.".to_string(),
        "link_thoughts" => "Add typed GoT edges between existing thought nodes.".to_string(),
        "merge_thought_branches" => {
            "Converge multiple branches into one merged synthesis node.".to_string()
        }
        "distill_thought_cluster" => {
            "Compress multiple nodes into a bullet distill with dependency edges.".to_string()
        }
        "refine_thoughts" => {
            "Create an explicit feedback-loop correction node with a refines edge.".to_string()
        }
        "record_assumption" => "Add an explicit premise to the assumption ledger.".to_string(),
        "set_assumption_status" => {
            "Mark an assumption verified, unresolved, or falsified with evidence.".to_string()
        }
        "replay_reasoning_session" => {
            "Replay the deliberation as an ordered audit trace.".to_string()
        }
        "converge_reasoning" => {
            "Gate convergence on assumptions, verification, and quality checks.".to_string()
        }
        "apply_reasoning_pattern" => {
            "Inject a named reasoning pattern as structured prompts/nodes.".to_string()
        }
        "verify_thoughts" => {
            "Evaluate caller-supplied claim evidence and detect deficits/conflicts.".to_string()
        }
        "set_verification_policy" => "Adjust strictness/fail-closed behavior.".to_string(),
        "consensus_answer" => {
            "Produce final routed answer with heuristic route confidence.".to_string()
        }
        "run_reasonkit_pipeline" => {
            "Run heuristic governance stage markers and route calibration.".to_string()
        }
        "export_reasoning_audit" => "Produce full auditable artifact.".to_string(),
        "evaluate_reasoning_quality" => {
            "Detect cognitive biases and assess deliberation completeness/quality.".to_string()
        }
        "run_reasoning_checkpoint" => {
            "Persist a route/quality gate before convergence or consensus.".to_string()
        }
        "plan_tool_sequence" => {
            "Plan stage-aware MCP tool calls without executing them.".to_string()
        }
        "export_memory_snapshot" => {
            "Return a memory-ready snapshot while reporting sink limitations.".to_string()
        }
        "web_research_fetch" => {
            "Fetch one URL through reasonkit-web and return extracted content with source quality metadata.".to_string()
        }
        "web_research_triangulate" => {
            "Run high-throughput web triangulation via reasonkit-web and return scored sources.".to_string()
        }
        "web_research_verify" => {
            "Use reasonkit-web triangulation output as evidence and immediately run verify_thoughts.".to_string()
        }
        "web_research_enqueue" => {
            "Queue async triangulation work in reasonkit-web and return a task id.".to_string()
        }
        "web_research_task_status" => {
            "Poll async triangulation task status/result from reasonkit-web.".to_string()
        }
        "list_reasoning_resources" => "Discover graph/frontier/verification resources.".to_string(),
        "read_reasoning_resource" => "Read specific session resource URI.".to_string(),
        "clear_thinking_history" => "Cleanup quick-thought session state.".to_string(),
        _ => "No description available.".to_string(),
    }
}

fn argument_template(tool: &str) -> Value {
    match tool {
        "reasoning_autopilot" => json!({
            "intent": "Use Auto mode to choose the right reasoning path and return an audit.",
            "mode": "Auto",
            "profile": "balanced"
        }),
        "run_thinking_mode" => json!({
            "intent": "Compare the viable implementation paths, verify risky claims, and return a route decision.",
            "mode": "Auto",
            "profile": "balanced",
            "claims": [
                {
                    "claim": "The chosen path has explicit evidence or is marked as a data deficit.",
                    "critical": true,
                    "evidence": []
                }
            ]
        }),
        "reasoning_intent_router" => json!({
            "intent": "Explore options, verify claims, and produce an auditable decision. If the request mentions local files, read them with host tools first."
        }),
        "sequentialthinking_tools" => json!({
            "session_id": "demo-quick",
            "thought": "Initial linear analysis",
            "thought_number": 1,
            "total_thoughts": 3,
            "next_thought_needed": true,
            "available_tools": ["start_deliberation"],
            "recommended_tools": [{"tool_name": "start_deliberation"}]
        }),
        "get_thinking_history" => json!({ "session_id": "demo-quick" }),
        "start_deliberation" => json!({
            "session_id": "demo-delib",
            "mode": "reasonkit",
            "profile": "balanced",
            "goal": "Solve the target problem with auditable reasoning"
        }),
        "expand_thoughts" => json!({
            "deliberation_id": "<delib-id>",
            "from_node_ids": ["<frontier-node-id>"],
            "strategy": "diverse",
            "count": 4
        }),
        "start_skeleton_of_thought" => json!({
            "deliberation_id": "<delib-id>",
            "source_node_id": "<frontier-node-id>",
            "num_skeletons": 4,
            "skeleton_style": "multi_lens",
            "suitability_policy": "conservative",
            "force": false,
            "auto_elaborate": false
        }),
        "run_skeleton_elaboration" => json!({
            "deliberation_id": "<delib-id>",
            "phase_id": "<sot-phase-id>",
            "elaboration_depth": 3,
            "max_parallel": 4,
            "mode": "heuristic_scaffold",
            "score_after": true,
            "checkpoint_after": true,
            "merge_after": false
        }),
        "score_thoughts" => json!({
            "deliberation_id": "<delib-id>",
            "node_ids": ["<node-id-1>", "<node-id-2>"]
        }),
        "prune_thoughts" => json!({
            "deliberation_id": "<delib-id>",
            "beam_width": 2,
            "diversity_floor": 0.3
        }),
        "link_thoughts" => json!({
            "deliberation_id": "<delib-id>",
            "links": [{
                "from_node_id": "<node-a>",
                "to_node_id": "<node-b>",
                "kind": "supports",
                "note": "optional rationale"
            }]
        }),
        "merge_thought_branches" => json!({
            "deliberation_id": "<delib-id>",
            "source_node_ids": ["<id-1>", "<id-2>"],
            "synthesis_hint": "optional label"
        }),
        "distill_thought_cluster" => json!({
            "deliberation_id": "<delib-id>",
            "source_node_ids": ["<id-1>", "<id-2>"],
            "max_bullets": 8
        }),
        "refine_thoughts" => json!({
            "deliberation_id": "<delib-id>",
            "source_node_id": "<node-id>",
            "critique": "What failed or needs tightening",
            "verification_failure": "optional failed claim/evidence gap",
            "refined_content": "optional corrected replacement content"
        }),
        "record_assumption" => json!({
            "deliberation_id": "<delib-id>",
            "text": "Critical premise that must be true",
            "source_node_ids": ["<node-id>"],
            "criticality": "critical",
            "verifiable": true
        }),
        "set_assumption_status" => json!({
            "deliberation_id": "<delib-id>",
            "assumption_id": "<assumption-id>",
            "status": "verified",
            "confidence": 0.85,
            "notes": "evidence source checked"
        }),
        "replay_reasoning_session" => json!({
            "deliberation_id": "<delib-id>",
            "include_nodes": true,
            "include_assumptions": true
        }),
        "converge_reasoning" => json!({
            "deliberation_id": "<delib-id>",
            "strategy": "balanced",
            "require_verified_assumptions": true
        }),
        "apply_reasoning_pattern" => json!({
            "deliberation_id": "<delib-id>",
            "pattern": "debugging",
            "focus": "isolate root cause",
            "source_node_ids": ["<node-id>"],
            "create_nodes": true
        }),
        "verify_thoughts" => json!({
            "deliberation_id": "<delib-id>",
            "node_ids": ["<node-id-1>"],
            "claims": [{
                "text": "Critical claim",
                "critical": true,
                "evidence": [{
                    "source": "gateway_logs",
                    "tier": "tier1",
                    "independence_group": "logs",
                    "supports": true,
                    "contradictory": false,
                    "unambiguous": true
                }]
            }]
        }),
        "set_verification_policy" => json!({
            "deliberation_id": "<delib-id>",
            "verification_policy": {
                "min_independent_groups": 3,
                "allow_tier3_for_independence": false,
                "require_tier1_unambiguous_for_critical": true,
                "fail_closed_on_critical_unresolved": true
            }
        }),
        "consensus_answer" => json!({ "deliberation_id": "<delib-id>" }),
        "run_reasonkit_pipeline" => json!({ "deliberation_id": "<delib-id>" }),
        "run_reasoning_checkpoint" => json!({
            "deliberation_id": "<delib-id>",
            "label": "pre-consensus gate",
            "fail_threshold": 0.55
        }),
        "plan_tool_sequence" => json!({
            "objective": "verify and converge on the best fix",
            "stage": "convergence",
            "include_argument_templates": true
        }),
        "export_memory_snapshot" => json!({
            "deliberation_id": "<delib-id>",
            "sink": "local_json",
            "include_raw_thoughts": false
        }),
        "export_reasoning_audit" => json!({ "deliberation_id": "<delib-id>" }),
        "web_research_fetch" => json!({
            "url": "https://docs.rs/tokio/latest/tokio/",
            "include_metadata": true,
            "include_links": false,
            "use_cache": true
        }),
        "web_research_triangulate" => json!({
            "query": "Is Tokio an async runtime for Rust?",
            "urls": [
                "https://docs.rs/tokio/latest/tokio/",
                "https://tokio.rs/"
            ],
            "preset": "balanced",
            "fetch_missing": true
        }),
        "web_research_verify" => json!({
            "deliberation_id": "<delib-id>",
            "node_ids": ["<node-id>"],
            "query": "Tokio is an async runtime for Rust",
            "urls": [
                "https://docs.rs/tokio/latest/tokio/",
                "https://tokio.rs/"
            ],
            "critical": true
        }),
        "web_research_enqueue" => json!({
            "query": "Is Tokio an async runtime for Rust?",
            "urls": [
                "https://docs.rs/tokio/latest/tokio/",
                "https://tokio.rs/"
            ],
            "preset": "balanced"
        }),
        "web_research_task_status" => json!({
            "task_id": "<task-uuid>"
        }),
        "list_reasoning_resources" => json!({}),
        "read_reasoning_resource" => json!({ "uri": "reasoning://session/<id>/frontier" }),
        "clear_thinking_history" => json!({ "session_id": "demo-quick" }),
        _ => json!({}),
    }
}

fn all_thinking_modes() -> [ThinkingMode; 6] {
    [
        ThinkingMode::Auto,
        ThinkingMode::Quick,
        ThinkingMode::Explore,
        ThinkingMode::Map,
        ThinkingMode::Sketch,
        ThinkingMode::Test,
    ]
}

fn thinking_mode_from_text(raw: &str) -> Option<ThinkingMode> {
    let key = canonical_token(raw);
    let mode = match key.as_str() {
        "auto" | "autopilot" | "guided" | "smart" | "adaptive" | "flow" | "default" => {
            ThinkingMode::Auto
        }
        "quick" | "sprint" | "simple" | "linear" | "firstpass" | "baseline" | "trace" | "cot"
        | "chainofthought" => ThinkingMode::Quick,
        "explore" | "branch" | "diverse" | "brainstorm" | "compare" | "scenario" | "fork"
        | "tot" | "treeofthought" | "treeofthoughts" => ThinkingMode::Explore,
        "map" | "architect" | "synthesis" | "weave" | "network" | "merge" | "system" | "got"
        | "graph" | "graphofthought" | "graphofthoughts" => ThinkingMode::Map,
        "sketch" | "outline" | "blueprint" | "scaffold" | "skeleton" | "draft" | "frame"
        | "sot" | "skeletonofthought" => ThinkingMode::Sketch,
        "test" | "verify" | "verification" | "audit" | "proof" | "guard" | "redteam" | "check"
        | "validation" | "evidence" | "reasonkit" | "cove" => ThinkingMode::Test,
        _ => return None,
    };
    Some(mode)
}

fn thinking_mode_id(mode: ThinkingMode) -> &'static str {
    match mode {
        ThinkingMode::Auto => "auto",
        ThinkingMode::Quick => "quick",
        ThinkingMode::Explore => "explore",
        ThinkingMode::Map => "map",
        ThinkingMode::Sketch => "sketch",
        ThinkingMode::Test => "test",
    }
}

fn thinking_mode_aliases(mode: ThinkingMode, aliases: &ReasoningAliases) -> Vec<String> {
    let mut values = match mode {
        ThinkingMode::Auto => aliases.auto.clone(),
        ThinkingMode::Quick => aliases.quick.clone(),
        ThinkingMode::Explore => aliases.explore.clone(),
        ThinkingMode::Map => aliases.map.clone(),
        ThinkingMode::Sketch => aliases.sketch.clone(),
        ThinkingMode::Test => aliases.test.clone(),
    };
    dedup_in_place(&mut values);
    values
}

fn thinking_mode_contract(mode: ThinkingMode, aliases: &ReasoningAliases) -> ThinkingModeContract {
    let aliases = thinking_mode_aliases(mode, aliases);
    match mode {
        ThinkingMode::Auto => ThinkingModeContract {
            mode,
            display_name: "Auto".to_string(),
            internal_method: "hybrid_router_adaptive_selector".to_string(),
            compatible_internal_values: vec!["reasoning_autopilot".to_string()],
            purpose: "Default entry point for most users and most tasks.".to_string(),
            user_promise:
                "Tell ReasonKit what you need; it chooses the right reasoning path.".to_string(),
            aliases,
            estimated_cost: ThinkingCost::Medium,
            default_profile: "balanced".to_string(),
            primary_tools: vec![
                "run_thinking_mode".to_string(),
                "reasoning_autopilot".to_string(),
                "reasoning_intent_router".to_string(),
            ],
            prompt_packs: vec![],
            resources: vec![
                "reasoning://thinking-modes".to_string(),
                "reasoning://config/aliases".to_string(),
            ],
            required_behavior: vec![
                "Route normal-language intent into a concrete mode/tool plan.".to_string(),
                "Execute a safe default audited workflow when autopilot is called.".to_string(),
                "Return executed tools, policy status, route decision, and audit id.".to_string(),
            ],
            safety_rules: vec![
                "Expose routing as heuristic, not infallible.".to_string(),
                "Fail closed on unresolved critical verification blockers.".to_string(),
                "Label heuristic output and provider limitations.".to_string(),
            ],
            output_expectations: vec![
                "user_mode, internal_method, mode_rationale, safety_notes, estimated_cost"
                    .to_string(),
                "routed plan, executed_tools, verified_summary, route_decision, audit_id"
                    .to_string(),
            ],
        },
        ThinkingMode::Quick => ThinkingModeContract {
            mode,
            display_name: "Quick".to_string(),
            internal_method: "cot_style_concise_reasoning_audit".to_string(),
            compatible_internal_values: vec!["cot".to_string()],
            purpose: "Fast first-pass reasoning, simple debugging, and concise review.".to_string(),
            user_promise: "Get a short reasoning audit without raw hidden chain-of-thought."
                .to_string(),
            aliases,
            estimated_cost: ThinkingCost::Low,
            default_profile: "quick".to_string(),
            primary_tools: vec![
                "run_thinking_mode".to_string(),
                "sequentialthinking_tools".to_string(),
                "get_thinking_history".to_string(),
                "clear_thinking_history".to_string(),
            ],
            prompt_packs: vec!["sequential-thinking-guidance".to_string()],
            resources: vec!["reasoning://thinking-modes".to_string()],
            required_behavior: vec![
                "Capture a concise linear audit record.".to_string(),
                "Summarize assumptions, checks, conclusion, confidence, and next evidence."
                    .to_string(),
            ],
            safety_rules: vec![
                "Do not expose raw hidden chain-of-thought.".to_string(),
                "Use concise reasoning audits instead of private reasoning transcripts.".to_string(),
            ],
            output_expectations: vec![
                "Concise audit summary.".to_string(),
                "Assumptions and next evidence needed.".to_string(),
            ],
        },
        ThinkingMode::Explore => ThinkingModeContract {
            mode,
            display_name: "Explore".to_string(),
            internal_method: "tree_of_thoughts_branch_score_prune".to_string(),
            compatible_internal_values: vec!["tot".to_string()],
            purpose: "Compare options, generate hypotheses, and evaluate tradeoffs.".to_string(),
            user_promise: "Generate competing branches, score them, prune weak paths, and explain why."
                .to_string(),
            aliases,
            estimated_cost: ThinkingCost::High,
            default_profile: "balanced".to_string(),
            primary_tools: vec![
                "run_thinking_mode".to_string(),
                "start_deliberation".to_string(),
                "expand_thoughts".to_string(),
                "score_thoughts".to_string(),
                "prune_thoughts".to_string(),
                "verify_thoughts".to_string(),
                "export_reasoning_audit".to_string(),
            ],
            prompt_packs: vec![
                "tot-planner-guidance".to_string(),
                "diverse-lens-pack".to_string(),
            ],
            resources: vec![
                "reasoning://session/{id}/frontier".to_string(),
                "reasoning://session/{id}/verification-matrix".to_string(),
            ],
            required_behavior: vec![
                "Generate materially distinct branches.".to_string(),
                "Score branches with explicit dimensions.".to_string(),
                "Prune weak branches and explain pruning rationale.".to_string(),
            ],
            safety_rules: vec![
                "Treat branch scores as heuristic unless backed by evidence.".to_string(),
                "Verify critical factual or architectural claims before consensus.".to_string(),
            ],
            output_expectations: vec![
                "Branches created, scores, pruned branches, kept branches, evidence gaps."
                    .to_string(),
            ],
        },
        ThinkingMode::Map => ThinkingModeContract {
            mode,
            display_name: "Map".to_string(),
            internal_method: "graph_of_thoughts_dependency_synthesis".to_string(),
            compatible_internal_values: vec!["got".to_string()],
            purpose: "Synthesize dependencies, conflicts, refinements, and merged plans."
                .to_string(),
            user_promise: "Map relationships between ideas and merge compatible pieces into a coherent synthesis."
                .to_string(),
            aliases,
            estimated_cost: ThinkingCost::High,
            default_profile: "deep".to_string(),
            primary_tools: vec![
                "run_thinking_mode".to_string(),
                "start_deliberation".to_string(),
                "expand_thoughts".to_string(),
                "link_thoughts".to_string(),
                "merge_thought_branches".to_string(),
                "distill_thought_cluster".to_string(),
                "run_reasoning_checkpoint".to_string(),
                "converge_reasoning".to_string(),
            ],
            prompt_packs: vec!["tot-planner-guidance".to_string()],
            resources: vec![
                "reasoning://session/{id}/graph".to_string(),
                "reasoning://session/{id}/route-decision".to_string(),
            ],
            required_behavior: vec![
                "Represent dependencies, conflicts, supports, and refinements as graph edges."
                    .to_string(),
                "Merge compatible branches and identify rejected or subsumed ideas.".to_string(),
                "Return a final synthesis anchored in graph structure.".to_string(),
            ],
            safety_rules: vec![
                "Reject strict dependency/refinement cycles.".to_string(),
                "Do not treat merged synthesis as verified without evidence checks.".to_string(),
            ],
            output_expectations: vec![
                "Graph links, conflicts, merges, distillation, route decision.".to_string(),
            ],
        },
        ThinkingMode::Sketch => ThinkingModeContract {
            mode,
            display_name: "Sketch".to_string(),
            internal_method: "skeleton_of_thought_outline_then_expand".to_string(),
            compatible_internal_values: vec![
                "got".to_string(),
                "start_skeleton_of_thought".to_string(),
            ],
            purpose: "Create structure first, then expand sections under control.".to_string(),
            user_promise: "Build the outline before expanding the answer.".to_string(),
            aliases,
            estimated_cost: ThinkingCost::Medium,
            default_profile: "balanced".to_string(),
            primary_tools: vec![
                "run_thinking_mode".to_string(),
                "start_deliberation".to_string(),
                "start_skeleton_of_thought".to_string(),
                "run_skeleton_elaboration".to_string(),
                "run_reasoning_checkpoint".to_string(),
                "converge_reasoning".to_string(),
                "consensus_answer".to_string(),
            ],
            prompt_packs: vec!["skeleton-of-thought-pack".to_string()],
            resources: vec![
                "reasoning://session/{id}/skeleton-phases".to_string(),
                "reasoning://session/{id}/graph".to_string(),
            ],
            required_behavior: vec![
                "Run a suitability gate before mutating the graph.".to_string(),
                "Create skeleton nodes before elaboration nodes.".to_string(),
                "Expand sections in bounded, auditable phases.".to_string(),
            ],
            safety_rules: vec![
                "Block poor-fit tasks unless force is explicit.".to_string(),
                "Treat heuristic scaffolds as prompts, not semantic model output.".to_string(),
            ],
            output_expectations: vec![
                "Suitability decision, skeleton nodes, elaboration nodes, checkpoint, convergence."
                    .to_string(),
            ],
        },
        ThinkingMode::Test => ThinkingModeContract {
            mode,
            display_name: "Test".to_string(),
            internal_method: "cove_reasonkit_validation_pipeline".to_string(),
            compatible_internal_values: vec!["reasonkit".to_string()],
            purpose: "Verify claims, detect hallucination risk, and route decisions safely."
                .to_string(),
            user_promise:
                "Unsupported critical claims become explicit blockers instead of confident guesses."
                    .to_string(),
            aliases,
            estimated_cost: ThinkingCost::MediumHigh,
            default_profile: "paranoid".to_string(),
            primary_tools: vec![
                "run_thinking_mode".to_string(),
                "set_verification_policy".to_string(),
                "verify_thoughts".to_string(),
                "run_reasonkit_pipeline".to_string(),
                "run_reasoning_checkpoint".to_string(),
                "consensus_answer".to_string(),
                "export_reasoning_audit".to_string(),
            ],
            prompt_packs: vec![
                "verification-pack".to_string(),
                "triangulation-pack".to_string(),
                "decision-routing-pack".to_string(),
            ],
            resources: vec![
                "reasoning://session/{id}/verification-matrix".to_string(),
                "reasoning://session/{id}/route-decision".to_string(),
            ],
            required_behavior: vec![
                "Extract or accept critical claims.".to_string(),
                "Classify evidence tier and independence group.".to_string(),
                "Mark DATA_DEFICIT or SOURCE_CONFLICT where evidence is missing or contradictory."
                    .to_string(),
                "Return a governance route.".to_string(),
            ],
            safety_rules: vec![
                "Test mode is claim verification, not runtime unit/integration test execution."
                    .to_string(),
                "Do not fabricate evidence or source quality.".to_string(),
                "Fail closed on unresolved critical claims under strict policy.".to_string(),
            ],
            output_expectations: vec![
                "Claim statuses, evidence gaps, confidence rationale, route decision.".to_string(),
            ],
        },
    }
}

fn select_thinking_mode(inferred_modes: &[String], aliases: &ReasoningAliases) -> ModeSelection {
    let has = |mode: &str| inferred_modes.iter().any(|m| m == mode);
    let mode = if has("auto") {
        ThinkingMode::Auto
    } else if has("sketch") {
        ThinkingMode::Sketch
    } else if has("map") || has("got") {
        ThinkingMode::Map
    } else if has("explore") || has("tot") {
        ThinkingMode::Explore
    } else if has("test") || has("verification") || has("governance") {
        ThinkingMode::Test
    } else {
        ThinkingMode::Quick
    };
    let contract = thinking_mode_contract(mode, aliases);
    let mode_rationale = match mode {
        ThinkingMode::Auto => "Auto was explicitly requested or selected as the default router."
            .to_string(),
        ThinkingMode::Quick => "No deeper branching, graph, sketch, or verification mode was requested; Quick is the low-overhead fallback."
            .to_string(),
        ThinkingMode::Explore => {
            "Branching, alternatives, comparison, or scenario wording selected Explore."
                .to_string()
        }
        ThinkingMode::Map => {
            "Graph, synthesis, dependency, merge, or system wording selected Map.".to_string()
        }
        ThinkingMode::Sketch => {
            "Outline-first, skeleton, blueprint, or scaffold wording selected Sketch.".to_string()
        }
        ThinkingMode::Test => {
            "Verification, evidence, proof, audit, guard, governance, or route-gate wording selected Test."
                .to_string()
        }
    };

    ModeSelection {
        user_mode: mode,
        internal_method: contract.internal_method.clone(),
        mode_rationale,
        safety_notes: contract.safety_rules.clone(),
        estimated_cost: contract.estimated_cost,
        mode_contract: contract,
    }
}

fn thinking_modes_resource(aliases: &ReasoningAliases, tool_pack: ToolPack) -> Value {
    let modes = all_thinking_modes()
        .into_iter()
        .map(|mode| {
            let mut contract = thinking_mode_contract(mode, aliases);
            contract
                .primary_tools
                .retain(|tool| tool_pack.contains(tool));
            contract.compatible_internal_values.retain(|value| {
                ToolPack::minimum_for(value).is_none() || tool_pack.contains(value)
            });
            contract
        })
        .collect::<Vec<_>>();
    let compatible_tools = |tools: &[&str]| -> Vec<String> {
        tools
            .iter()
            .copied()
            .filter(|tool| ToolPack::minimum_for(tool).is_none() || tool_pack.contains(tool))
            .map(str::to_string)
            .collect()
    };
    json!({
        "uri": "reasoning://thinking-modes",
        "version": 1,
        "default_mode": ThinkingMode::Auto,
        "default_tool": "run_thinking_mode",
        "active_tool_pack": tool_pack.as_str(),
        "tool_pack_resource": "reasoning://config/tool-packs",
        "compatibility_default_tool": tool_pack
            .contains("reasoning_autopilot")
            .then_some("reasoning_autopilot"),
        "mode_order": all_thinking_modes()
            .into_iter()
            .map(thinking_mode_id)
            .collect::<Vec<_>>(),
        "modes": modes,
        "compatibility": {
            "quick": ["cot"],
            "explore": ["tot"],
            "map": ["got"],
            "sketch": compatible_tools(&["got", "start_skeleton_of_thought", "run_skeleton_elaboration"]),
            "test": compatible_tools(&["reasonkit", "verify_thoughts", "run_reasonkit_pipeline"]),
            "auto": compatible_tools(&["reasoning_autopilot", "reasoning_intent_router"])
        },
        "resource_contract": {
            "resources_are_uri_addressed": true,
            "resource_payload_mime_type": "application/json",
            "recommended_context_use": "Load this catalog before planning reasonkit-think tool calls."
        }
    })
}

fn reasoning_mode_for_thinking_mode(mode: ThinkingMode) -> ReasoningMode {
    match mode {
        ThinkingMode::Quick => ReasoningMode::Cot,
        ThinkingMode::Explore => ReasoningMode::Tot,
        ThinkingMode::Map | ThinkingMode::Sketch => ReasoningMode::Got,
        ThinkingMode::Auto | ThinkingMode::Test => ReasoningMode::Reasonkit,
    }
}

fn default_profile_for_thinking_mode(mode: ThinkingMode) -> ReasoningProfile {
    match mode {
        ThinkingMode::Quick => ReasoningProfile::Quick,
        ThinkingMode::Map => ReasoningProfile::Deep,
        ThinkingMode::Test => ReasoningProfile::Paranoid,
        ThinkingMode::Auto | ThinkingMode::Explore | ThinkingMode::Sketch => {
            ReasoningProfile::Balanced
        }
    }
}

fn auto_executed_mode(routed: &ReasoningIntentRouterResult) -> ThinkingMode {
    let has = |mode: &str| routed.inferred_modes.iter().any(|m| m == mode);
    if has("sketch") {
        ThinkingMode::Sketch
    } else if has("map") || has("got") {
        ThinkingMode::Map
    } else if has("explore") || has("tot") {
        ThinkingMode::Explore
    } else if has("test") || has("verification") || has("governance") || has("auditability") {
        ThinkingMode::Test
    } else {
        ThinkingMode::Quick
    }
}

fn selected_mode_contract(
    mode: ThinkingMode,
    aliases: &ReasoningAliases,
    mode_explicit: bool,
) -> ModeSelection {
    let contract = thinking_mode_contract(mode, aliases);
    let mode_rationale = if mode_explicit {
        format!(
            "{} was explicitly requested by the caller.",
            contract.display_name
        )
    } else {
        "Auto is the default run mode; it routed the intent to an execution mode.".to_string()
    };
    ModeSelection {
        user_mode: mode,
        internal_method: contract.internal_method.clone(),
        mode_rationale,
        safety_notes: contract.safety_rules.clone(),
        estimated_cost: contract.estimated_cost,
        mode_contract: contract,
    }
}

fn run_mode_claims(
    mode: ThinkingMode,
    explicit_claims: Option<Vec<VerifyClaimInput>>,
    intent: &str,
) -> Vec<VerifyClaimInput> {
    if let Some(claims) = explicit_claims
        && !claims.is_empty()
    {
        return claims;
    }
    if matches!(mode, ThinkingMode::Test) {
        extracted_claims_from_intent(intent)
    } else {
        default_autopilot_claims(intent)
    }
}

fn extracted_claims_from_intent(intent: &str) -> Vec<VerifyClaimInput> {
    let mut claims = intent
        .split(&['.', ';', '\n'][..])
        .map(str::trim)
        .filter(|claim| !claim.is_empty())
        .take(8)
        .map(|claim| VerifyClaimInput {
            text: claim.to_string(),
            critical: true,
            evidence: Vec::new(),
        })
        .collect::<Vec<_>>();
    if claims.is_empty() {
        claims.push(VerifyClaimInput {
            text: "No explicit claim was provided for Test mode.".to_string(),
            critical: true,
            evidence: Vec::new(),
        });
    }
    claims
}

fn verification_evidence_gaps(matrix: &[VerificationEntry]) -> Vec<String> {
    matrix
        .iter()
        .filter(|entry| !matches!(entry.status, VerificationStatus::Verified))
        .map(|entry| {
            format!(
                "{}: {:?} ({} evidence item(s))",
                entry.claim,
                entry.status,
                entry.evidence.len()
            )
        })
        .collect()
}

fn quick_audit_summary(
    intent: &str,
    route: RouteDecision,
    summary: &VerificationSummary,
) -> String {
    format!(
        "Concise reasoning audit for `{intent}`: initial pass completed; route={route:?}; verified={}, source_conflict={}, data_deficit={}. Raw hidden chain-of-thought is not exposed.",
        summary.verified, summary.source_conflict, summary.data_deficit
    )
}

fn map_link_specs(root_node_ids: &[String], kept_node_ids: &[String]) -> Vec<ThoughtLinkSpec> {
    let mut links = Vec::new();
    if let Some(root) = root_node_ids.first() {
        for node_id in kept_node_ids {
            links.push(ThoughtLinkSpec {
                from_node_id: node_id.clone(),
                to_node_id: root.clone(),
                kind: GraphEdgeKind::DependsOn,
                note: Some("candidate branch depends on the root objective".to_string()),
                rationale: Some(
                    "Map mode records dependency structure before synthesis".to_string(),
                ),
                analogy_precision: None,
                temporal_hard: Some(false),
                weight: Some(0.7),
            });
        }
    }
    if kept_node_ids.len() >= 2 {
        links.push(ThoughtLinkSpec {
            from_node_id: kept_node_ids[0].clone(),
            to_node_id: kept_node_ids[1].clone(),
            kind: GraphEdgeKind::Conflicts,
            note: Some(
                "top branches represent alternative paths that should be reconciled".to_string(),
            ),
            rationale: Some(
                "Map mode marks tradeoff pressure instead of silently merging ideas".to_string(),
            ),
            analogy_precision: None,
            temporal_hard: None,
            weight: Some(0.4),
        });
    }
    links
}

fn route_intent(intent_raw: &str, aliases: &ReasoningAliases) -> ReasoningIntentRouterResult {
    let intent = intent_raw.to_lowercase();
    let mut inferred_modes = Vec::new();
    let mut prompt_plan = Vec::new();
    let mut tool_plan = Vec::new();
    let mut resource_plan = Vec::new();
    let mut notes = Vec::new();

    let wants_auto = has_any_ci(&intent, &aliases.auto);
    let wants_quick =
        has_any_ci_groups(&intent, &[aliases.quick.as_slice(), aliases.cot.as_slice()]);
    let wants_tot = has_any_ci_groups(
        &intent,
        &[aliases.explore.as_slice(), aliases.tot.as_slice()],
    );
    let wants_got = has_any_ci_groups(&intent, &[aliases.map.as_slice(), aliases.got.as_slice()]);
    let wants_test = has_any_ci(&intent, &aliases.test);
    let wants_verify = has_any_ci(&intent, &aliases.verification);
    let wants_governance = has_any_ci(&intent, &aliases.governance);
    let wants_audit = has_any_ci(&intent, &aliases.auditability);
    let wants_cleanup = has_any_ci(&intent, &aliases.cleanup);
    let wants_assumptions = has_any_ci(
        &intent,
        &[
            "assumption",
            "premise",
            "hidden dependency",
            "ledger",
            "must be true",
        ],
    );
    let wants_replay = has_any_ci(
        &intent,
        &["replay", "trace", "timeline", "resume", "history audit"],
    );
    let wants_checkpoint = has_any_ci(
        &intent,
        &["checkpoint", "gate", "quality gate", "ready to proceed"],
    );
    let wants_converge = has_any_ci(
        &intent,
        &[
            "converge",
            "convergence",
            "settle",
            "finalize",
            "collapse branches",
        ],
    );
    let wants_pattern = has_any_ci(
        &intent,
        &[
            "socratic",
            "scientific method",
            "systems map",
            "mental model",
            "debugging",
            "optimization",
            "dialectical",
            "code reasoning",
            "pattern",
        ],
    );
    let wants_memory = has_any_ci(
        &intent,
        &[
            "memory",
            "remember",
            "snapshot",
            "persist to memory",
            "recall",
        ],
    );
    let wants_planner = has_any_ci(
        &intent,
        &["plan tools", "tool sequence", "which tools", "stage-aware"],
    );
    let wants_refine = has_any_ci(
        &intent,
        &[
            "refine",
            "refinement",
            "critique",
            "feedback loop",
            "verification failure",
            "correction",
            "adversarial evaluation",
        ],
    );
    let wants_sot = has_any_ci(&intent, &aliases.sketch)
        || has_any_ci(
            &intent,
            &[
                "skeleton",
                "skeleton-of-thought",
                "sot",
                "outline first",
                "parallel branches",
                "parallel elaboration",
                "multi-aspect answer",
                "independent lenses",
                "independent branches",
            ],
        );
    let wants_hypothesis_rivalry =
        has_any_ci(&intent, &["hypothesis", "rivalry", "competing explanation"]);
    let wants_causal_modeling = has_any_ci(
        &intent,
        &["causal", "root cause", "counterfactual", "confounder"],
    );
    let wants_tradeoff_analysis = has_any_ci(
        &intent,
        &[
            "tradeoff",
            "trade-off",
            "decision matrix",
            "competing criteria",
        ],
    );
    let wants_web_research = has_any_ci(
        &intent,
        &[
            "web research",
            "internet research",
            "online sources",
            "fetch urls",
            "triangulate web",
            "source gathering",
            "reasonkit-web",
            "crawl and verify",
        ],
    );
    let wants_feature_triage = has_any_ci(
        &intent,
        &[
            "features/",
            "features/todo",
            "todo list",
            "todo feature",
            "feature triage",
            "highest feasibility",
            "potential impact",
            "@reasonkit-think/features",
        ],
    );

    if wants_auto {
        inferred_modes.push("auto".to_string());
        tool_plan.push("run_thinking_mode".to_string());
        tool_plan.push("reasoning_autopilot".to_string());
        notes.push(
            "Auto is the recommended entry point; call run_thinking_mode with mode Auto when you want the server to choose and execute the reasoning path."
                .to_string(),
        );
    }

    if wants_feature_triage {
        prompt_plan.push("feature-triage-workflow".to_string());
        resource_plan.push("reasoning://workflows/feature-triage".to_string());
        tool_plan.push("run_thinking_mode".to_string());
        notes.push(
            "Feature triage requires caller-supplied source excerpts. ReasonKit Think cannot inspect @paths or local directories by itself; read files with host tools first, then pass the extracted feature packet into run_thinking_mode Auto and Map."
                .to_string(),
        );
    }

    if wants_quick
        || (!wants_auto
            && !wants_tot
            && !wants_got
            && !wants_sot
            && !wants_test
            && !wants_verify
            && !wants_web_research
            && !wants_feature_triage
            && !wants_governance
            && !wants_audit)
    {
        inferred_modes.push("quick".to_string());
        prompt_plan.push("sequential-thinking-guidance".to_string());
        tool_plan.extend([
            "sequentialthinking_tools".to_string(),
            "get_thinking_history".to_string(),
        ]);
    }

    if wants_tot || wants_got {
        if wants_tot {
            inferred_modes.push("explore".to_string());
        }
        if wants_got {
            inferred_modes.push("map".to_string());
        }
        prompt_plan.extend([
            "tot-planner-guidance".to_string(),
            "diverse-lens-pack".to_string(),
        ]);
        tool_plan.extend([
            "start_deliberation".to_string(),
            "expand_thoughts".to_string(),
            "score_thoughts".to_string(),
            "prune_thoughts".to_string(),
        ]);
        if wants_got {
            tool_plan.extend([
                "link_thoughts".to_string(),
                "merge_thought_branches".to_string(),
                "distill_thought_cluster".to_string(),
            ]);
        }
        if wants_refine {
            tool_plan.push("refine_thoughts".to_string());
        }
        if wants_pattern {
            tool_plan.push("apply_reasoning_pattern".to_string());
        }
        if wants_converge {
            tool_plan.extend([
                "run_reasoning_checkpoint".to_string(),
                "converge_reasoning".to_string(),
            ]);
        }
        notes.push(
            "Use Map for graph-style merge/revisit behavior; otherwise Explore is the branching search path."
                .to_string(),
        );
    }

    if wants_sot {
        inferred_modes.push("sketch".to_string());
        prompt_plan.push("skeleton-of-thought-pack".to_string());
        tool_plan.extend([
            "start_deliberation".to_string(),
            "start_skeleton_of_thought".to_string(),
            "run_skeleton_elaboration".to_string(),
            "run_reasoning_checkpoint".to_string(),
            "converge_reasoning".to_string(),
            "consensus_answer".to_string(),
        ]);
        resource_plan.extend([
            "reasoning://session/{id}/skeleton-phases".to_string(),
            "reasoning://session/{id}/graph".to_string(),
        ]);
        notes.push(
            "Skeleton-of-Thought should be used only for multi-aspect, independently elaborable problems."
                .to_string(),
        );
    }

    if wants_refine && !tool_plan.iter().any(|tool| tool == "refine_thoughts") {
        inferred_modes.push("got".to_string());
        prompt_plan.push("tot-planner-guidance".to_string());
        tool_plan.extend([
            "start_deliberation".to_string(),
            "refine_thoughts".to_string(),
        ]);
        resource_plan.push("reasoning://session/{id}/graph".to_string());
    }

    if wants_assumptions {
        inferred_modes.push("governance".to_string());
        tool_plan.extend([
            "record_assumption".to_string(),
            "set_assumption_status".to_string(),
            "run_reasoning_checkpoint".to_string(),
        ]);
        resource_plan.push("reasoning://session/{id}/assumptions".to_string());
    }

    if wants_pattern
        && !tool_plan
            .iter()
            .any(|tool| tool == "apply_reasoning_pattern")
    {
        inferred_modes.push("tot".to_string());
        tool_plan.extend([
            "start_deliberation".to_string(),
            "apply_reasoning_pattern".to_string(),
            "score_thoughts".to_string(),
        ]);
        resource_plan.push("reasoning://patterns".to_string());
    }

    if wants_checkpoint {
        inferred_modes.push("governance".to_string());
        tool_plan.push("run_reasoning_checkpoint".to_string());
        resource_plan.push("reasoning://session/{id}/checkpoints".to_string());
    }

    if wants_converge && !tool_plan.iter().any(|tool| tool == "converge_reasoning") {
        inferred_modes.push("got".to_string());
        tool_plan.extend([
            "run_reasoning_checkpoint".to_string(),
            "converge_reasoning".to_string(),
            "consensus_answer".to_string(),
        ]);
    }

    if wants_hypothesis_rivalry || wants_causal_modeling || wants_tradeoff_analysis {
        inferred_modes.push("governance".to_string());
        if wants_hypothesis_rivalry {
            prompt_plan.push("hypothesis-rivalry-pack".to_string());
        }
        if wants_causal_modeling {
            prompt_plan.push("causal-modeling-pack".to_string());
        }
        if wants_tradeoff_analysis {
            prompt_plan.push("tradeoff-analysis-pack".to_string());
        }
        tool_plan.push("run_reasonkit_pipeline".to_string());
    }

    if wants_web_research {
        inferred_modes.push("verification".to_string());
        prompt_plan.push("triangulation-pack".to_string());
        tool_plan.extend([
            "web_research_fetch".to_string(),
            "web_research_triangulate".to_string(),
            "web_research_enqueue".to_string(),
            "web_research_task_status".to_string(),
            "web_research_verify".to_string(),
        ]);
        resource_plan.push("reasoning://config/web-research".to_string());
        notes.push(
            "Web research mode routes acquisition/triangulation through reasonkit-web and maps evidence back into verify_thoughts."
                .to_string(),
        );
    }

    if wants_test {
        inferred_modes.push("test".to_string());
        prompt_plan.extend([
            "verification-pack".to_string(),
            "triangulation-pack".to_string(),
            "decision-routing-pack".to_string(),
        ]);
        tool_plan.extend([
            "set_verification_policy".to_string(),
            "verify_thoughts".to_string(),
            "run_reasonkit_pipeline".to_string(),
            "run_reasoning_checkpoint".to_string(),
            "consensus_answer".to_string(),
        ]);
        resource_plan.extend([
            "reasoning://session/{id}/verification-matrix".to_string(),
            "reasoning://session/{id}/route-decision".to_string(),
        ]);
        notes.push(
            "Test mode requires explicit evidence; unsupported critical claims should route to DATA_DEFICIT or SOURCE_CONFLICT instead of confident synthesis."
                .to_string(),
        );
    }

    if wants_verify {
        inferred_modes.push("verification".to_string());
        prompt_plan.extend([
            "verification-pack".to_string(),
            "triangulation-pack".to_string(),
        ]);
        tool_plan.extend([
            "verify_thoughts".to_string(),
            "set_verification_policy".to_string(),
        ]);
        resource_plan.push("reasoning://session/{id}/verification-matrix".to_string());
    }

    if wants_governance {
        inferred_modes.push("governance".to_string());
        prompt_plan.push("decision-routing-pack".to_string());
        tool_plan.extend([
            "run_reasonkit_pipeline".to_string(),
            "consensus_answer".to_string(),
        ]);
        resource_plan.push("reasoning://session/{id}/route-decision".to_string());
    }

    if wants_audit {
        inferred_modes.push("auditability".to_string());
        tool_plan.extend([
            "replay_reasoning_session".to_string(),
            "export_reasoning_audit".to_string(),
            "list_reasoning_resources".to_string(),
            "read_reasoning_resource".to_string(),
        ]);
        resource_plan.extend([
            "reasoning://session/{id}/graph".to_string(),
            "reasoning://session/{id}/frontier".to_string(),
        ]);
    }

    if wants_replay
        && !tool_plan
            .iter()
            .any(|tool| tool == "replay_reasoning_session")
    {
        inferred_modes.push("auditability".to_string());
        tool_plan.push("replay_reasoning_session".to_string());
    }

    if wants_memory {
        inferred_modes.push("auditability".to_string());
        tool_plan.push("export_memory_snapshot".to_string());
        resource_plan.push("reasoning://memory/sinks".to_string());
    }

    if wants_planner {
        inferred_modes.push("governance".to_string());
        tool_plan.insert(0, "plan_tool_sequence".to_string());
    }

    if wants_cleanup {
        inferred_modes.push("cleanup".to_string());
        tool_plan.push("clear_thinking_history".to_string());
    }

    dedup_in_place(&mut inferred_modes);
    dedup_in_place(&mut prompt_plan);
    dedup_in_place(&mut tool_plan);
    dedup_in_place(&mut resource_plan);

    if !resource_plan
        .iter()
        .any(|resource| resource == "reasoning://thinking-modes")
    {
        resource_plan.insert(0, "reasoning://thinking-modes".to_string());
    }

    let mode_selection = select_thinking_mode(&inferred_modes, aliases);

    let suggested_tool_calls = tool_plan
        .iter()
        .map(|tool| SuggestedToolCall {
            tool: tool.clone(),
            why: explain_tool(tool),
            arguments_template: argument_template(tool),
        })
        .collect::<Vec<_>>();

    ReasoningIntentRouterResult {
        intent: intent_raw.to_string(),
        user_mode: mode_selection.user_mode,
        internal_method: mode_selection.internal_method,
        mode_rationale: mode_selection.mode_rationale,
        safety_notes: mode_selection.safety_notes,
        estimated_cost: mode_selection.estimated_cost,
        mode_contract: mode_selection.mode_contract,
        inferred_modes,
        prompt_plan,
        tool_plan,
        resource_plan,
        suggested_tool_calls,
        notes,
    }
}

fn default_autopilot_claims(intent: &str) -> Vec<VerifyClaimInput> {
    vec![
        VerifyClaimInput {
            text: format!(
                "Primary objective requires external evidence before confidence: {intent}"
            ),
            critical: true,
            evidence: Vec::new(),
        },
        VerifyClaimInput {
            text: "There are unresolved risk factors requiring further evidence".to_string(),
            critical: false,
            evidence: Vec::new(),
        },
    ]
}

fn autopilot_notes(raw_mode: Option<&str>, parsed_mode: Option<ThinkingMode>) -> Vec<String> {
    let mut notes = vec![
        "Autopilot ran deterministic workflow steps; heuristic analysis is labeled in outputs."
            .to_string(),
        "Autopilot does not read files, directories, URLs, or @mentions; gather source material with host tools first and pass the extracted facts/evidence in the intent or claims."
            .to_string(),
        "Default Auto claims are marked DATA_DEFICIT until caller-supplied evidence is provided."
            .to_string(),
        "For new clients, prefer run_thinking_mode because it accepts explicit mode Auto, Quick, Explore, Map, Sketch, or Test and returns mode-specific output."
            .to_string(),
    ];
    if let Some(mode) = parsed_mode
        && !matches!(mode, ThinkingMode::Auto)
    {
        notes.push(format!(
            "Compatibility note: reasoning_autopilot accepted mode `{}` as a routing hint; use run_thinking_mode with mode `{}` for the first-class workflow.",
            thinking_mode_id(mode),
            thinking_mode_id(mode)
        ));
    } else if let Some(raw) = raw_mode
        && !raw.trim().is_empty()
    {
        notes.push(format!(
            "Ignored unrecognized mode hint `{raw}`. Use mode Auto/Quick/Explore/Map/Sketch/Test, or use profile for quick/balanced/deep/paranoid."
        ));
    }
    notes
}

fn make_id(prefix: &str) -> String {
    let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{}-{seq}", chrono::Utc::now().timestamp_millis())
}

fn build_branch_content(parent: &str, strategy: ExpandStrategy, idx: usize) -> String {
    const DIVERSE: [(&str, &str); 5] = [
        (
            "requirements-fit",
            "Map the intended behavior, edge cases, and acceptance evidence.",
        ),
        (
            "implementation-risk",
            "Inspect likely code paths, failure modes, and regression boundaries.",
        ),
        (
            "verification",
            "Identify the claims that need tests, source evidence, or audit artifacts.",
        ),
        (
            "operator-ergonomics",
            "Look for inputs that a normal client will send and where schemas are brittle.",
        ),
        (
            "minimal-patch",
            "Prefer the smallest compatible change that preserves internal invariants.",
        ),
    ];
    const LEAST_TO_MOST: [(&str, &str); 5] = [
        (
            "scope",
            "Reduce the problem to the smallest failing input contract.",
        ),
        (
            "types",
            "Normalize external input into strict internal domain types.",
        ),
        (
            "state",
            "Check how session/frontier state changes after each tool call.",
        ),
        (
            "gates",
            "Apply verification and route-decision gates after evidence is known.",
        ),
        (
            "proof",
            "Lock the fix with regression tests for each observed failure.",
        ),
    ];
    const CONTRARIAN: [(&str, &str); 5] = [
        (
            "client-error",
            "Assume the server is right; identify what would still make the UX unacceptable.",
        ),
        (
            "over-permissive",
            "Find where accepting natural text could mask invalid or unsafe inputs.",
        ),
        (
            "schema-drift",
            "Compare documented examples with generated schemas and runtime behavior.",
        ),
        (
            "false-confidence",
            "Challenge any high-confidence answer produced from weak evidence.",
        ),
        (
            "regression-risk",
            "Look for compatibility changes that could break existing structured clients.",
        ),
    ];
    const DIRECT: [(&str, &str); 5] = [
        (
            "next-step",
            "Continue from the parent with the most direct implementation move.",
        ),
        (
            "patch",
            "Apply a narrowly scoped change to the implicated code path.",
        ),
        (
            "test",
            "Exercise the exact failing input and expected normalized output.",
        ),
        (
            "verify",
            "Run the local quality gate that covers the changed behavior.",
        ),
        (
            "document",
            "Update tool guidance only where the accepted input changed.",
        ),
    ];

    let variants = match strategy {
        ExpandStrategy::Diverse => DIVERSE,
        ExpandStrategy::LeastToMost => LEAST_TO_MOST,
        ExpandStrategy::Contrarian => CONTRARIAN,
        ExpandStrategy::Direct => DIRECT,
        ExpandStrategy::SkeletonFirst => DIVERSE,
    };
    let (label, prompt) = variants[idx % variants.len()];
    match strategy {
        ExpandStrategy::Diverse => {
            format!("{parent}\n\nBranch {} [{label}]: {prompt}", idx + 1)
        }
        ExpandStrategy::LeastToMost => {
            format!("{parent}\n\nSubproblem {} [{label}]: {prompt}", idx + 1)
        }
        ExpandStrategy::Contrarian => {
            format!(
                "{parent}\n\nContrarian branch {} [{label}]: {prompt}",
                idx + 1
            )
        }
        ExpandStrategy::Direct => {
            format!("{parent}\n\nDirect branch {} [{label}]: {prompt}", idx + 1)
        }
        ExpandStrategy::SkeletonFirst => {
            format!("{parent}\n\nSkeleton {} [{label}]: {prompt}", idx + 1)
        }
    }
}

fn skeleton_style_from_text(raw: &str) -> SkeletonStyle {
    let key = canonical_token(raw);
    if key.contains("decomposition") || key.contains("breakdown") || key.contains("outline") {
        SkeletonStyle::Decomposition
    } else if key.contains("hypothesis") || key.contains("rival") || key.contains("explanation") {
        SkeletonStyle::HypothesisSet
    } else if key.contains("stakeholder") || key.contains("persona") || key.contains("operator") {
        SkeletonStyle::StakeholderViews
    } else if key.contains("implementation") || key.contains("roadmap") || key.contains("plan") {
        SkeletonStyle::ImplementationPlan
    } else {
        SkeletonStyle::MultiLens
    }
}

fn skeleton_style_name(style: SkeletonStyle) -> &'static str {
    match style {
        SkeletonStyle::MultiLens => "multi_lens",
        SkeletonStyle::Decomposition => "decomposition",
        SkeletonStyle::HypothesisSet => "hypothesis_set",
        SkeletonStyle::StakeholderViews => "stakeholder_views",
        SkeletonStyle::ImplementationPlan => "implementation_plan",
    }
}

fn choose_sot_source_node(
    session: &DeliberationSession,
    source_node_id: Option<&str>,
) -> Result<String, String> {
    if let Some(source) = source_node_id.map(str::trim).filter(|v| !v.is_empty()) {
        if session.nodes.contains_key(source) {
            return Ok(source.to_string());
        }
        return Err(format!("unknown source node: {source}"));
    }
    session
        .frontier
        .first()
        .cloned()
        .ok_or_else(|| "SoT requires a source node or non-empty frontier".to_string())
}

fn latest_sot_phase_id(session: &DeliberationSession) -> Option<String> {
    let mut phases = session
        .skeleton_phases
        .values()
        .filter(|phase| !phase.stale && !matches!(phase.state, SkeletonPhaseState::Stale))
        .collect::<Vec<_>>();
    phases.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then(a.phase_id.cmp(&b.phase_id))
    });
    phases.last().map(|phase| phase.phase_id.clone())
}

fn sorted_skeleton_phase_ids(session: &DeliberationSession) -> Vec<String> {
    let mut ids = session.skeleton_phases.keys().cloned().collect::<Vec<_>>();
    ids.sort();
    ids
}

fn assess_sot_suitability(
    session: &DeliberationSession,
    source_node: &DeliberationNode,
    style: SkeletonStyle,
    policy: SotSuitabilityPolicy,
    num_skeletons: usize,
    force: bool,
) -> SotSuitabilityReport {
    let combined = format!(
        "{}\n{}\n{}",
        session.goal,
        source_node.content,
        session.constraints.join("\n")
    )
    .to_lowercase();
    let mut score: f64 = 0.42;
    let mut positive_signals = Vec::new();
    let mut negative_signals = Vec::new();

    for (needle, signal) in [
        ("compare", "comparison or alternatives requested"),
        ("strategy", "strategy/planning language"),
        ("framework", "framework-style answer likely"),
        ("approach", "multiple approaches likely"),
        ("perspective", "independent perspectives likely"),
        ("architecture", "architecture tradeoff surface"),
        ("roadmap", "roadmap or phased plan"),
        ("stakeholder", "stakeholder-specific lenses"),
        ("tradeoff", "tradeoff analysis expected"),
        ("research", "research synthesis expected"),
        ("design", "design review surface"),
        ("multi", "multi-aspect language"),
    ] {
        if combined.contains(needle) {
            score += 0.07;
            positive_signals.push(signal.to_string());
        }
    }

    for (needle, signal) in [
        ("calculate", "calculation usually needs ordered reasoning"),
        ("prove", "proof usually needs ordered reasoning"),
        ("theorem", "formal proof target"),
        ("2+2", "short factual/math target"),
        ("yes/no", "binary answer target"),
        ("single answer", "single-answer target"),
        ("next command", "strict tool-order target"),
        (
            "exact error",
            "debugging may depend on sequential observations",
        ),
        ("step by step", "strict stepwise dependency"),
    ] {
        if combined.contains(needle) {
            score -= 0.12;
            negative_signals.push(signal.to_string());
        }
    }

    if session.frontier.len() > 1 {
        score += 0.05;
        positive_signals.push("existing frontier already has branch diversity".to_string());
    }
    if matches!(
        style,
        SkeletonStyle::MultiLens | SkeletonStyle::StakeholderViews | SkeletonStyle::HypothesisSet
    ) {
        score += 0.04;
        positive_signals.push(format!(
            "{} style favors independent elaboration",
            skeleton_style_name(style)
        ));
    }
    if session.edges.iter().any(|edge| {
        matches!(edge.kind, GraphEdgeKind::TemporallyPrecedes) && edge.temporal_hard.unwrap_or(true)
    }) {
        score -= 0.15;
        negative_signals.push("hard temporal ordering edges already exist".to_string());
    }
    if session.nodes.len() + num_skeletons > session.limits.max_nodes as usize {
        score -= 0.30;
        negative_signals.push("node budget cannot fit requested skeleton fanout".to_string());
    }

    let score = score.clamp(0.0, 1.0);
    let (suitable_threshold, marginal_threshold) = match policy {
        SotSuitabilityPolicy::Conservative => (0.65, 0.50),
        SotSuitabilityPolicy::Balanced => (0.58, 0.45),
        SotSuitabilityPolicy::Permissive => (0.50, 0.35),
    };
    let decision = if score >= suitable_threshold {
        SotSuitabilityDecision::Suitable
    } else if score >= marginal_threshold {
        SotSuitabilityDecision::Marginal
    } else {
        SotSuitabilityDecision::Unsuitable
    };
    let recommended_fallback = match decision {
        SotSuitabilityDecision::Suitable => None,
        SotSuitabilityDecision::Marginal => Some("tot".to_string()),
        SotSuitabilityDecision::Unsuitable => Some(
            if combined.contains("prove")
                || combined.contains("calculate")
                || combined.contains("step by step")
            {
                "aot"
            } else if combined.contains("debug") || combined.contains("exact error") {
                "react"
            } else {
                "direct"
            }
            .to_string(),
        ),
    };
    let blocked = !force
        && (matches!(decision, SotSuitabilityDecision::Unsuitable)
            || (matches!(decision, SotSuitabilityDecision::Marginal)
                && !matches!(policy, SotSuitabilityPolicy::Permissive)));

    SotSuitabilityReport {
        decision,
        score,
        positive_signals,
        negative_signals,
        recommended_fallback,
        blocked,
    }
}

fn default_skeleton_labels(style: SkeletonStyle, count: usize) -> Vec<String> {
    let labels = match style {
        SkeletonStyle::MultiLens => vec![
            "Requirements lens: acceptance criteria, constraints, failure modes",
            "Implementation lens: modules, state transitions, integration boundaries",
            "Verification lens: tests, evidence, rollback, observability",
            "Operations lens: latency, concurrency, deployment, maintenance",
            "User ergonomics lens: client flow, defaults, recoverability",
            "Security lens: trust boundary, inputs, abuse cases",
            "Data model lens: schema, persistence, migration",
            "Governance lens: route decisions, assumptions, audit trail",
            "Cost lens: fanout, latency, token/call budget",
            "Compatibility lens: stable APIs, old sessions, client schemas",
        ],
        SkeletonStyle::Decomposition => vec![
            "Scope and problem decomposition",
            "Core domain model and state transitions",
            "Interface/API contract",
            "Execution flow",
            "Verification and rollback",
            "Documentation and examples",
            "Observability and operations",
            "Compatibility and migration",
            "Risk controls",
            "Release criteria",
        ],
        SkeletonStyle::HypothesisSet => vec![
            "Hypothesis A: requirements or contract mismatch",
            "Hypothesis B: state/index invariant gap",
            "Hypothesis C: provider or dependency boundary",
            "Hypothesis D: verification or evidence deficit",
            "Hypothesis E: user ergonomics failure",
            "Hypothesis F: performance or fanout pressure",
            "Hypothesis G: concurrency or persistence issue",
            "Hypothesis H: schema compatibility drift",
            "Hypothesis I: documentation ambiguity",
            "Hypothesis J: governance/routing gap",
        ],
        SkeletonStyle::StakeholderViews => vec![
            "Agent user view: simple, composable tool flow",
            "Maintainer view: clear invariants and tests",
            "Operator view: observability and recoverability",
            "Security view: fail-closed behavior and provenance",
            "Product view: valuable default workflow",
            "Client SDK view: stable schemas and inputs",
            "Research view: faithful method boundaries",
            "Support view: actionable errors",
            "Performance view: bounded latency/fanout",
            "Audit view: replayable state",
        ],
        SkeletonStyle::ImplementationPlan => vec![
            "Phase 1: data model and compatibility",
            "Phase 2: tool contract and schema",
            "Phase 3: graph mutation and indexes",
            "Phase 4: scoring, checkpoint, and merge integration",
            "Phase 5: resources, audit, and telemetry",
            "Phase 6: docs and smoke tests",
            "Phase 7: failure and limit handling",
            "Phase 8: provider-boundary extension",
            "Phase 9: migration checks",
            "Phase 10: release gates",
        ],
    };
    labels
        .into_iter()
        .take(count)
        .map(ToString::to_string)
        .collect()
}

fn build_skeleton_scaffold(label: &str, style: SkeletonStyle, idx: usize) -> String {
    format!(
        "SoT skeleton {} [{}]\n{}\n\nHeuristic scaffold only: the calling agent must add semantic content before treating this branch as reasoned analysis.",
        idx + 1,
        skeleton_style_name(style),
        label.trim()
    )
}

fn build_sot_prompt_pack(
    session: &DeliberationSession,
    skeleton_node_ids: &[String],
    phase_id: &str,
) -> Vec<SkeletonElaborationPrompt> {
    skeleton_node_ids
        .iter()
        .filter_map(|node_id| session.nodes.get(node_id))
        .map(|node| {
            let skeleton_label = node
                .content
                .lines()
                .nth(1)
                .unwrap_or(node.content.as_str())
                .chars()
                .take(180)
                .collect::<String>();
            SkeletonElaborationPrompt {
                skeleton_node_id: node.node_id.clone(),
                skeleton_label: skeleton_label.clone(),
                prompt: format!(
                    "For skeleton {} in SoT phase {phase_id}, add concrete elaboration thoughts for: 1) claim/evidence mapping, 2) implementation or decision implications, 3) verification and failure modes. Do not reuse content from other skeleton branches.",
                    node.node_id
                ),
                recommended_tool: "add_thought_node".to_string(),
                target_tags: vec![
                    "sot".to_string(),
                    "elaboration".to_string(),
                    format!("sot_phase:{phase_id}"),
                    format!("skeleton:{}", node.node_id),
                ],
            }
        })
        .collect()
}

fn build_sot_elaboration_scaffold(skeleton: &DeliberationNode, idx: usize, depth: usize) -> String {
    let focus = match idx {
        0 => "critical claims and evidence needed",
        1 => "implementation or decision implications",
        2 => "verification, rollback, and observability",
        3 => "edge cases and failure modes",
        4 => "integration dependencies and ownership",
        5 => "cost, latency, and fanout controls",
        6 => "security, trust boundary, and misuse risk",
        _ => "remaining open questions and next evidence",
    };
    format!(
        "SoT elaboration scaffold {}/{} for [{}]\nFocus: {focus}\n\nSkeleton context:\n{}\n\nHeuristic scaffold only: replace or refine this node with agent-authored semantic analysis before final synthesis.",
        idx + 1,
        depth,
        skeleton.node_id,
        skeleton.content
    )
}

fn normalize_session(session_id: Option<&str>) -> String {
    let trimmed = session_id.unwrap_or("").trim();
    if trimmed.is_empty() {
        DEFAULT_SESSION.to_string()
    } else {
        trimmed.to_string()
    }
}

fn sanitize_limit(value: i64, fallback: usize, max: usize) -> usize {
    if value <= 0 {
        return fallback.min(max);
    }
    let value = value as usize;
    value.clamp(1, max)
}

fn parse_int_env(name: &str, fallback: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|v| *v > 0)
        .map(|v| v as usize)
        .unwrap_or(fallback)
}

fn json_tool_success<T: Serialize>(data: &T) -> CallToolResult {
    json_tool_result(data, false)
}

fn json_tool_error<T: Serialize>(data: &T) -> CallToolResult {
    json_tool_result(data, true)
}

fn consensus_blocked_tool_result(result: &ConsensusAnswerResult) -> CallToolResult {
    json_tool_error(&json!({
        "code": "consensus_blocked",
        "error": "consensus is blocked by unresolved governance gates",
        "retryable": false,
        "deliberation_id": result.deliberation_id,
        "route_decision": result.route_decision,
        "policy_blocked": true,
        "recommended_action": "resolve the reported evidence, assumption, authorship, pipeline, or checkpoint blockers before requesting consensus again",
    }))
}

fn json_tool_result<T: Serialize>(data: &T, is_error: bool) -> CallToolResult {
    match serde_json::to_value(data) {
        Ok(value) => json_value_tool_result(value, is_error),
        Err(_) => json_value_tool_result(
            json!({
                "code": "serialization_error",
                "message": "failed to serialize tool result",
                "retryable": false,
            }),
            true,
        ),
    }
}

fn json_value_tool_result(value: Value, is_error: bool) -> CallToolResult {
    let text = serde_json::to_string_pretty(&value)
        .expect("serde_json::Value must always serialize to JSON text");
    let mut result = if is_error {
        CallToolResult::structured_error(value)
    } else {
        CallToolResult::structured(value)
    };
    result.content = vec![ContentBlock::text(text)];
    result
}

fn canonical_token(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Tokenize text to lowercase content tokens, filtering common stopwords.
/// Retains tokens ≥ 2 chars with at least one alphabetic character.
fn tokenize_lower(text: &str) -> Vec<String> {
    const STOPWORDS: &[&str] = &[
        "the", "a", "an", "is", "are", "was", "were", "be", "been", "being", "have", "has", "had",
        "do", "does", "did", "will", "would", "could", "should", "may", "might", "shall", "can",
        "of", "in", "on", "at", "to", "for", "with", "by", "from", "up", "about", "into",
        "through", "during", "before", "after", "above", "below", "between", "each", "all", "both",
        "few", "more", "most", "other", "some", "such", "than", "then", "so", "and", "or", "but",
        "if", "its", "it", "this", "that", "these", "those", "we", "you", "he", "she", "they",
        "me", "him", "her", "us", "them", "my", "your", "his", "our", "what", "which", "who",
        "when", "where", "how", "why",
    ];
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 2 && w.chars().any(|c| c.is_alphabetic()))
        .map(|w| w.to_lowercase())
        .filter(|w| !STOPWORDS.contains(&w.as_str()))
        .collect()
}

/// Jaccard similarity between two token sets.
/// Returns 1.0 if both empty (identical empty sets), 0.0 if only one is empty.
fn jaccard_sim(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    if union == 0.0 {
        0.0
    } else {
        intersection / union
    }
}

/// Compute lexical coherence of `content` relative to its parent(s) and goal.
/// Uses weighted blend of parent similarity (0.75) and goal alignment (0.25).
/// Returns [0.15, 0.95].
fn compute_correctness_proxy(content: &str, parent_contents: &[&str], goal: &str) -> f64 {
    let content_tokens: HashSet<String> = tokenize_lower(content).into_iter().collect();
    if content_tokens.is_empty() {
        return 0.15;
    }
    let goal_tokens: HashSet<String> = tokenize_lower(goal).into_iter().collect();
    let goal_sim = jaccard_sim(&content_tokens, &goal_tokens);

    if parent_contents.is_empty() {
        return (0.40 + goal_sim * 0.55_f64).min(0.95);
    }

    let parent_sims: Vec<f64> = parent_contents
        .iter()
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            let pt: HashSet<String> = tokenize_lower(p).into_iter().collect();
            jaccard_sim(&content_tokens, &pt)
        })
        .collect();

    let avg_parent_sim = if parent_sims.is_empty() {
        0.0
    } else {
        parent_sims.iter().sum::<f64>() / parent_sims.len() as f64
    };

    let blended = 0.75 * avg_parent_sim + 0.25 * goal_sim;
    (0.40 + blended * 0.55_f64).clamp(0.15, 0.95)
}

/// Compute evidence signal density: numbers, citations, URLs, units.
/// Returns [0.10, 1.0].
fn compute_evidence_quality(content: &str) -> f64 {
    let words: Vec<&str> = content.split_whitespace().collect();
    let total = words.len().max(1) as f64;

    let numbers = words
        .iter()
        .filter(|w| {
            let trimmed = w.trim_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != '-');
            trimmed.parse::<f64>().is_ok() && !trimmed.is_empty()
        })
        .count() as f64;

    let lower = content.to_lowercase();
    let url_score = if content.contains("http")
        || lower.contains("arxiv")
        || lower.contains("doi:")
        || content.contains("github.com")
    {
        0.20
    } else {
        0.0
    };

    let citation_score = if lower.contains("et al")
        || (content.contains('[') && content.contains(']'))
        || lower.contains("cited")
    {
        0.15
    } else {
        0.0
    };

    let unit_count = words
        .iter()
        .filter(|w| {
            let wl = w.to_lowercase();
            wl.ends_with('%')
                || wl.ends_with("ms")
                || wl.ends_with("kb")
                || wl.ends_with("mb")
                || wl.ends_with("gb")
                || wl.ends_with("hz")
                || wl.ends_with("px")
        })
        .count() as f64;

    let quantity_score = ((numbers * 0.06 + unit_count * 0.08) / (total / 10.0).max(1.0)).min(0.30);
    let length_bonus = ((total / 30.0).ln().max(0.0) * 0.06).min(0.15);

    (quantity_score + url_score + citation_score + length_bonus).clamp(0.10, 1.0)
}

/// Compute semantic novelty against all peer nodes (including intra-batch peers).
/// `peer_pool` must include ALL other nodes — both batch-siblings and prior session nodes.
/// Returns [0.10, 1.0].
fn compute_novelty(content: &str, peer_pool: &[&str]) -> f64 {
    if peer_pool.is_empty() {
        return 1.0;
    }
    let content_tokens: HashSet<String> = tokenize_lower(content).into_iter().collect();
    if content_tokens.is_empty() {
        return 0.10;
    }
    let max_sim = peer_pool
        .iter()
        .map(|peer| {
            let pt: HashSet<String> = tokenize_lower(peer).into_iter().collect();
            jaccard_sim(&content_tokens, &pt)
        })
        .fold(0.0_f64, f64::max);
    (1.0 - max_sim).max(0.10)
}

/// Estimate epistemic uncertainty level (stored in `risk` field, inverted in formula).
/// Returns [0.05, 0.95]: 0.05 = confident, 0.95 = highly hedged.
fn compute_uncertainty_level(content: &str) -> f64 {
    const UNCERTAINTY: &[&str] = &[
        "uncertain",
        "unclear",
        "maybe",
        "perhaps",
        "possibly",
        "probably",
        "might be",
        "could be",
        "not sure",
        "i think",
        "i believe",
        "seems like",
        "appears to",
        "roughly",
        "approximately",
        "estimated",
        "guessing",
        "speculate",
        "hypothesis",
        "tentatively",
        "somewhat",
        "sort of",
        "kind of",
        "hard to say",
        "difficult to determine",
    ];
    const CONFIDENCE: &[&str] = &[
        "definitely",
        "certainly",
        "clearly",
        "obviously",
        "proven",
        "confirmed",
        "verified",
        "exactly",
        "precisely",
        "demonstrated",
        "established",
        "evidence shows",
        "it is clear",
        "we know",
        "fact",
        "confirmed by",
    ];
    let lower = content.to_lowercase();
    let word_count = lower.split_whitespace().count().max(1) as f64;
    let unc = UNCERTAINTY.iter().filter(|m| lower.contains(*m)).count() as f64;
    let conf = CONFIDENCE.iter().filter(|m| lower.contains(*m)).count() as f64;
    let density = (unc - conf) / (word_count / 15.0).max(1.0);
    (0.25 + density * 0.20_f64).clamp(0.05, 0.95)
}

/// Estimate verbosity penalty (stored in `cost` field, inverted in formula).
/// Only penalizes ultra-short (<3 meaningful tokens) and heavily padded text.
/// Returns [0.0, 0.95]: 0.0 = concise, 0.95 = verbose/padded.
fn compute_verbosity_penalty(content: &str) -> f64 {
    const FILLER: &[&str] = &[
        "it is worth noting that",
        "it should be mentioned that",
        "as mentioned above",
        "as noted earlier",
        "as stated above",
        "in other words",
        "to put it differently",
        "needless to say",
        "it goes without saying",
        "to be honest",
        "to be clear",
        "as i said",
        "to reiterate",
        "let me rephrase",
        "at the end of the day",
        "all things considered",
        "it is important to note",
        "it is crucial to understand",
    ];
    let lower = content.to_lowercase();
    let word_count = content.split_whitespace().count();
    let token_count = tokenize_lower(content).len();

    // Only penalise if fewer than 3 meaningful tokens (not raw words)
    let brevity_penalty = if token_count < 3 { 0.25 } else { 0.0 };

    let length_penalty = if word_count > 350 {
        0.30
    } else if word_count > 200 {
        0.10
    } else {
        0.0
    };

    let filler_count = FILLER.iter().filter(|f| lower.contains(*f)).count() as f64;
    let filler_penalty = (filler_count * 0.08 / (word_count as f64 / 50.0).max(1.0)).min(0.40);

    (brevity_penalty + length_penalty + filler_penalty).min(0.95)
}

// ── T3-3A: Bias Detectors & Quality Metrics ───────────────────────────────────

fn count_descendants(session: &DeliberationSession, node_id: &str) -> usize {
    let mut count = 0usize;
    let mut stack = vec![node_id.to_string()];
    let mut visited = HashSet::new();
    while let Some(id) = stack.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        if let Some(children) = session.children_by_parent.get(&id) {
            count += children.len();
            stack.extend(children.iter().cloned());
        }
    }
    count
}

fn detect_anchoring_bias(session: &DeliberationSession) -> Option<CognitiveBiasFlag> {
    if session.nodes.len() < 5 {
        return None;
    }
    let root_nodes: Vec<&DeliberationNode> = session
        .nodes
        .values()
        .filter(|n| n.parent_ids.is_empty())
        .collect();
    if root_nodes.len() < 2 {
        return None;
    }
    let branch_sizes: Vec<(String, usize)> = root_nodes
        .iter()
        .map(|n| {
            (
                n.node_id.clone(),
                1 + count_descendants(session, &n.node_id),
            )
        })
        .collect();
    let total: usize = branch_sizes.iter().map(|(_, s)| s).sum();
    if total == 0 {
        return None;
    }
    let (max_id, max_size) = branch_sizes
        .iter()
        .max_by_key(|(_, s)| s)
        .map(|(id, s)| (id.clone(), *s))
        .unwrap();
    let fraction = max_size as f64 / total as f64;
    if fraction > 0.6 {
        Some(CognitiveBiasFlag {
            bias_type: BiasType::AnchoringBias,
            severity: if fraction > 0.8 {
                BiasSeverity::High
            } else {
                BiasSeverity::Medium
            },
            evidence: format!(
                "{:.0}% of reasoning nodes descend from a single root branch ({})",
                fraction * 100.0,
                max_id
            ),
            affected_nodes: vec![max_id],
            suggested_remedy:
                "Use expand_thoughts with Contrarian or Diverse strategy to explore alternative root branches."
                    .to_string(),
        })
    } else {
        None
    }
}

fn detect_confirmation_bias(session: &DeliberationSession) -> Option<CognitiveBiasFlag> {
    let mut scored: Vec<&DeliberationNode> = session
        .nodes
        .values()
        .filter(|n| n.score.is_some())
        .collect();
    scored.sort_by(|a, b| {
        b.score
            .unwrap_or(0.0)
            .partial_cmp(&a.score.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let top: Vec<&DeliberationNode> = scored.into_iter().take(5).collect();
    if top.len() < 3 {
        return None;
    }
    let mut tag_counts: HashMap<&str, usize> = HashMap::new();
    for node in &top {
        for tag in &node.tags {
            *tag_counts.entry(tag.as_str()).or_default() += 1;
        }
    }
    if let Some((tag, &count)) = tag_counts.iter().max_by_key(|(_, c)| *c) {
        let uniformity = count as f64 / top.len() as f64;
        if uniformity > 0.8 {
            return Some(CognitiveBiasFlag {
                bias_type: BiasType::ConfirmationBias,
                severity: BiasSeverity::Medium,
                evidence: format!(
                    "{:.0}% of top-scored nodes share tag '{}'",
                    uniformity * 100.0,
                    tag
                ),
                affected_nodes: top.iter().map(|n| n.node_id.clone()).collect(),
                suggested_remedy:
                    "Add nodes with Contrarian or Devil's Advocate perspective via add_thought_node or expand_thoughts with Contrarian strategy."
                        .to_string(),
            });
        }
    }
    None
}

fn detect_availability_heuristic(session: &DeliberationSession) -> Option<CognitiveBiasFlag> {
    if session.nodes.len() < 8 || session.branch_index.len() < 3 {
        return None;
    }
    let mut counts: Vec<usize> = session.branch_index.values().map(|v| v.len()).collect();
    counts.sort_unstable();
    let median = counts[counts.len() / 2];
    let max_count = *counts.last().unwrap();
    if median == 0 || max_count as f64 <= median as f64 * 4.0 {
        return None;
    }
    let (dominant_branch, _) = session
        .branch_index
        .iter()
        .max_by_key(|(_, v)| v.len())
        .unwrap();
    Some(CognitiveBiasFlag {
        bias_type: BiasType::AvailabilityHeuristic,
        severity: BiasSeverity::Medium,
        evidence: format!(
            "Branch '{}' has {} nodes vs median of {} — 4× over-represented",
            dominant_branch, max_count, median
        ),
        affected_nodes: vec![dominant_branch.clone()],
        suggested_remedy:
            "Explicitly explore under-represented branches. Use add_thought_node to balance branch coverage."
                .to_string(),
    })
}

fn detect_bandwagon_effect(session: &DeliberationSession) -> Option<CognitiveBiasFlag> {
    let frontier_len = session.frontier.len();
    if frontier_len < 4 {
        return None;
    }
    let mut branch_frontier: HashMap<&str, usize> = HashMap::new();
    for node_id in &session.frontier {
        if let Some(node) = session.nodes.get(node_id)
            && let Some(bid) = &node.branch_id
        {
            *branch_frontier.entry(bid.as_str()).or_default() += 1;
        }
    }
    if let Some((&branch, &count)) = branch_frontier.iter().max_by_key(|(_, c)| *c) {
        let fraction = count as f64 / frontier_len as f64;
        if fraction > 0.5 {
            return Some(CognitiveBiasFlag {
                bias_type: BiasType::BandwagonEffect,
                severity: if fraction > 0.75 {
                    BiasSeverity::High
                } else {
                    BiasSeverity::Medium
                },
                evidence: format!(
                    "{:.0}% of frontier nodes ({}/{}) belong to branch '{}'",
                    fraction * 100.0,
                    count,
                    frontier_len,
                    branch
                ),
                affected_nodes: vec![branch.to_string()],
                suggested_remedy:
                    "Expand other branches before pruning. Frontier convergence on a single branch risks premature commitment."
                        .to_string(),
            });
        }
    }
    None
}

fn detect_premature_closure(session: &DeliberationSession) -> Option<CognitiveBiasFlag> {
    let expansion_count = session
        .analysis_runs
        .iter()
        .filter(|a| a.method.contains("expand"))
        .count();
    if expansion_count < 2 {
        return None;
    }
    let depth = session.graph_depth();
    if depth < 2 {
        Some(CognitiveBiasFlag {
            bias_type: BiasType::PrematureClosure,
            severity: BiasSeverity::Medium,
            evidence: format!(
                "Reasoning tree is only {} level(s) deep after {} expand operation(s)",
                depth, expansion_count
            ),
            affected_nodes: vec![],
            suggested_remedy:
                "Expand sub-themes deeper. Current reasoning is too shallow relative to the number of expansions performed."
                    .to_string(),
        })
    } else {
        None
    }
}

fn detect_false_dichotomy(session: &DeliberationSession) -> Option<CognitiveBiasFlag> {
    if session.nodes.len() < 4 {
        return None;
    }
    let root_nodes: Vec<String> = session
        .nodes
        .values()
        .filter(|n| n.parent_ids.is_empty())
        .map(|n| n.node_id.clone())
        .collect();
    if root_nodes.len() == 2 {
        Some(CognitiveBiasFlag {
            bias_type: BiasType::FalseDichotomy,
            severity: BiasSeverity::Low,
            evidence:
                "Only 2 root-level branches exist — reasoning may be artificially binary (A vs B)"
                    .to_string(),
            affected_nodes: root_nodes,
            suggested_remedy:
                "Add a third branch exploring a hybrid path, middle ground, or orthogonal perspective via add_thought_node."
                    .to_string(),
        })
    } else {
        None
    }
}

fn detect_overconfidence_bias(session: &DeliberationSession) -> Option<CognitiveBiasFlag> {
    let high_scored: Vec<String> = session
        .nodes
        .values()
        .filter(|n| n.score.unwrap_or(0.0) > 0.75)
        .map(|n| n.node_id.clone())
        .collect();
    if high_scored.len() < 2 {
        return None;
    }
    let total_v = session.verification_matrix.len();
    let verified_v = session
        .verification_matrix
        .iter()
        .filter(|e| matches!(e.status, VerificationStatus::Verified))
        .count();
    if total_v > 0 && verified_v as f64 / total_v as f64 >= 0.3 {
        return None;
    }
    let evidence = if total_v == 0 {
        format!(
            "{} nodes score >0.75 with no claim verification performed",
            high_scored.len()
        )
    } else {
        format!(
            "{} nodes score >0.75 with low verification coverage ({}/{} claims verified)",
            high_scored.len(),
            verified_v,
            total_v
        )
    };
    Some(CognitiveBiasFlag {
        bias_type: BiasType::OverconfidenceBias,
        severity: if total_v == 0 {
            BiasSeverity::Medium
        } else {
            BiasSeverity::High
        },
        evidence,
        affected_nodes: high_scored,
        suggested_remedy:
            "Run verify_thoughts on top-scored nodes before drawing conclusions. High scores without verification are an overconfidence signal."
                .to_string(),
    })
}

fn compute_coverage_score(session: &DeliberationSession) -> f64 {
    let n = session.nodes.len();
    if n == 0 {
        return 0.0;
    }
    let depth_score = (session.graph_depth() as f64 / 5.0).min(1.0);
    let active_score = (session.frontier.len() as f64 / n as f64 * 2.0).min(1.0);
    let size_score = (n as f64 / 10.0).min(1.0);
    (depth_score * 0.40 + active_score * 0.30 + size_score * 0.30).clamp(0.0, 1.0)
}

fn compute_diversity_score(session: &DeliberationSession) -> f64 {
    let n = session.nodes.len();
    if n == 0 {
        return 0.0;
    }
    let branch_count = session.branch_index.len();
    if branch_count == 0 {
        return 0.0;
    }
    let branch_score = (branch_count as f64 / (n as f64 / 2.0).max(1.0)).min(1.0);
    let balance_score = if branch_count >= 2 {
        let sizes: Vec<f64> = session
            .branch_index
            .values()
            .map(|v| v.len() as f64)
            .collect();
        let total: f64 = sizes.iter().sum();
        if total == 0.0 {
            return 0.0;
        }
        let entropy: f64 = sizes
            .iter()
            .filter(|&&s| s > 0.0)
            .map(|&s| {
                let p = s / total;
                -p * p.ln()
            })
            .sum();
        let max_entropy = (branch_count as f64).ln().max(1e-9);
        (entropy / max_entropy).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (branch_score * 0.50 + balance_score * 0.50).clamp(0.0, 1.0)
}

fn compute_tag_diversity_score(session: &DeliberationSession) -> f64 {
    let n = session.nodes.len();
    if n == 0 {
        return 0.0;
    }
    let unique_tags: HashSet<&str> = session
        .nodes
        .values()
        .flat_map(|node| node.tags.iter().map(|t| t.as_str()))
        .collect();
    (unique_tags.len() as f64 / (n as f64 * 0.5).max(1.0)).min(1.0)
}

fn compute_quality_tier(score: f64) -> QualityTier {
    if score > 0.85 {
        QualityTier::Excellent
    } else if score >= 0.70 {
        QualityTier::Good
    } else if score >= 0.55 {
        QualityTier::Adequate
    } else if score >= 0.40 {
        QualityTier::Poor
    } else {
        QualityTier::Inadequate
    }
}

fn generate_blind_spots(session: &DeliberationSession) -> Vec<BlindSpot> {
    let mut spots = Vec::new();
    let n = session.nodes.len();
    if n == 0 {
        return spots;
    }
    if session.verification_matrix.is_empty() {
        spots.push(BlindSpot {
            description:
                "No claims have been verified — all reasoning is ungrounded by external evidence."
                    .to_string(),
            suggested_exploration: "Call verify_thoughts on your highest-scored nodes.".to_string(),
        });
    }
    if session.frontier.is_empty() && n > 1 {
        spots.push(BlindSpot {
            description: "Frontier is empty — reasoning has stalled with no active exploration branches.".to_string(),
            suggested_exploration:
                "Call add_thought_node to inject new directions, or expand_thoughts with Diverse strategy."
                    .to_string(),
        });
    }
    let scored_count = session
        .nodes
        .values()
        .filter(|node| node.score.is_some())
        .count();
    if scored_count == 0 && n >= 3 {
        spots.push(BlindSpot {
            description:
                "No nodes have been scored — quality assessment is blind to relative node merit."
                    .to_string(),
            suggested_exploration:
                "Call score_thoughts to establish quality rankings before pruning or concluding."
                    .to_string(),
        });
    }
    let max_children_count = session
        .children_by_parent
        .values()
        .map(|v| v.len())
        .max()
        .unwrap_or(0);
    if max_children_count <= 1 && n >= 5 {
        spots.push(BlindSpot {
            description: "Reasoning appears linear — no meaningful branching or exploration detected.".to_string(),
            suggested_exploration:
                "Use expand_thoughts with Diverse or Contrarian strategy to explore alternatives at each key decision point."
                    .to_string(),
        });
    }
    let has_any_tags = session.nodes.values().any(|node| !node.tags.is_empty());
    if !has_any_tags && n >= 3 {
        spots.push(BlindSpot {
            description:
                "No nodes have semantic tags — thematic clustering and confirmation bias detection are unavailable."
                    .to_string(),
            suggested_exploration:
                "Add tags via add_thought_node (tags field) or when using expand_thoughts."
                    .to_string(),
        });
    }
    spots
}

fn generate_recommendations(report: &ReasoningQualityReport) -> Vec<RecommendedAction> {
    let mut recs = Vec::new();
    if matches!(
        report.quality_tier,
        QualityTier::Poor | QualityTier::Inadequate
    ) {
        recs.push(RecommendedAction {
            action: "Run full deliberation pipeline before attempting consensus".to_string(),
            tool_suggestion: "run_reasonkit_pipeline".to_string(),
            priority: ActionPriority::Critical,
            reasoning: format!(
                "Quality tier {:?} — reasoning not ready for conclusions (score {:.2})",
                report.quality_tier, report.overall_quality_score
            ),
        });
    }
    if report.verification_ratio < 0.3 && report.total_nodes >= 3 {
        recs.push(RecommendedAction {
            action: "Verify top-scored claims before drawing conclusions".to_string(),
            tool_suggestion: "verify_thoughts".to_string(),
            priority: ActionPriority::High,
            reasoning: format!(
                "Only {:.0}% of claims verified — risk of ungrounded conclusions",
                report.verification_ratio * 100.0
            ),
        });
    }
    if !report.risky_assumption_ids.is_empty() {
        recs.push(RecommendedAction {
            action: format!(
                "Resolve {} high-impact assumption(s) before convergence",
                report.risky_assumption_ids.len()
            ),
            tool_suggestion: "set_assumption_status".to_string(),
            priority: ActionPriority::Critical,
            reasoning:
                "Critical or high assumptions are unresolved/falsified and can invalidate the final route."
                    .to_string(),
        });
    }
    if !report.falsified_assumption_ids.is_empty() {
        recs.push(RecommendedAction {
            action: "Refine or reject reasoning paths that depend on falsified assumptions"
                .to_string(),
            tool_suggestion: "refine_thoughts".to_string(),
            priority: ActionPriority::Critical,
            reasoning: format!(
                "{} assumption(s) are falsified",
                report.falsified_assumption_ids.len()
            ),
        });
    }
    if report.semantic_diversity_score < 0.4 {
        recs.push(RecommendedAction {
            action: "Expand with Diverse or Contrarian strategy to increase branch variety"
                .to_string(),
            tool_suggestion: "expand_thoughts".to_string(),
            priority: ActionPriority::High,
            reasoning: format!(
                "Semantic diversity {:.2} indicates premature convergence",
                report.semantic_diversity_score
            ),
        });
    }
    if report.coverage_score < 0.5 {
        recs.push(RecommendedAction {
            action: "Expand reasoning depth — current coverage is shallow".to_string(),
            tool_suggestion: "expand_thoughts or add_thought_node".to_string(),
            priority: ActionPriority::Medium,
            reasoning: format!(
                "Coverage score {:.2} — more depth/breadth needed (max_depth={}, total_nodes={})",
                report.coverage_score, report.max_depth, report.total_nodes
            ),
        });
    }
    for flag in &report.cognitive_bias_flags {
        if matches!(flag.severity, BiasSeverity::High) {
            recs.push(RecommendedAction {
                action: flag.suggested_remedy.clone(),
                tool_suggestion: "expand_thoughts or add_thought_node".to_string(),
                priority: ActionPriority::High,
                reasoning: format!("{:?} detected: {}", flag.bias_type, flag.evidence),
            });
        }
    }
    if !report.unverified_high_score_nodes.is_empty() {
        recs.push(RecommendedAction {
            action: format!(
                "Verify {} high-confidence nodes before concluding",
                report.unverified_high_score_nodes.len()
            ),
            tool_suggestion: "verify_thoughts".to_string(),
            priority: ActionPriority::Medium,
            reasoning:
                "High-scored unverified nodes are the primary hallucination and overconfidence risk."
                    .to_string(),
        });
    }
    recs
}

// ── T3-3A: Bias Detectors end ─────────────────────────────────────────────────

fn take_string(obj: &mut serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = obj.remove(*key) {
            match value {
                Value::String(text) => return Some(text),
                Value::Number(n) => return Some(n.to_string()),
                Value::Bool(b) => return Some(b.to_string()),
                Value::Null => return None,
                other => return Some(other.to_string()),
            }
        }
    }
    None
}

fn take_string_vec(obj: &mut serde_json::Map<String, Value>, keys: &[&str]) -> Option<Vec<String>> {
    for key in keys {
        if let Some(value) = obj.remove(*key) {
            return flexible_string_vec_from_value(value);
        }
    }
    None
}

fn flexible_string_vec_from_value(value: Value) -> Option<Vec<String>> {
    match value {
        Value::Array(items) => Some(
            items
                .into_iter()
                .flat_map(|item| flexible_string_vec_from_value(item).unwrap_or_default())
                .collect(),
        ),
        Value::String(text) => Some(split_flexible_string_list(&text)),
        Value::Number(n) => Some(vec![n.to_string()]),
        Value::Bool(b) => Some(vec![b.to_string()]),
        Value::Null => None,
        other => Some(vec![other.to_string()]),
    }
}

fn split_flexible_string_list(text: &str) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    if let Ok(value) = serde_json::from_str::<Value>(trimmed)
        && let Some(values) = flexible_string_vec_from_value(value)
    {
        return values;
    }

    let has_list_delimiters = trimmed.contains('\n')
        || trimmed.contains(';')
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ");
    if !has_list_delimiters {
        return vec![trimmed.to_string()];
    }

    trimmed
        .lines()
        .flat_map(|line| line.split(';'))
        .map(|item| {
            item.trim()
                .trim_start_matches("- ")
                .trim_start_matches("* ")
                .trim()
                .to_string()
        })
        .filter(|item| !item.is_empty())
        .collect()
}

fn deserialize_i64<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    i64_from_value(value)
        .ok_or_else(|| serde::de::Error::custom("expected integer or integer-like string"))
}

fn deserialize_opt_i64<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.and_then(i64_from_value))
}

fn deserialize_opt_f64<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.and_then(f64_from_value))
}

fn deserialize_bool<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    bool_from_value(value)
        .ok_or_else(|| serde::de::Error::custom("expected boolean or boolean-like string"))
}

fn deserialize_opt_bool<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.and_then(bool_from_value))
}

fn deserialize_string_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    Ok(flexible_string_vec_from_value(value).unwrap_or_default())
}

fn deserialize_opt_string_vec<'de, D>(deserializer: D) -> Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.and_then(flexible_string_vec_from_value))
}

fn deserialize_opt_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.and_then(string_from_value))
}

fn string_from_value(value: Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null => None,
        other => Some(other.to_string()),
    }
}

fn i64_from_value(value: Value) -> Option<i64> {
    match value {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|v| i64::try_from(v).ok())),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn f64_from_value(value: Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn bool_from_value(value: Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(b),
        Value::String(text) => parse_bool_text(&text),
        Value::Number(n) => n.as_i64().and_then(|v| match v {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }),
        _ => None,
    }
}

fn take_object(
    obj: &mut serde_json::Map<String, Value>,
    keys: &[&str],
) -> Option<HashMap<String, Value>> {
    for key in keys {
        if let Some(value) = obj.remove(*key) {
            return match value {
                Value::Object(map) => Some(map.into_iter().collect()),
                _ => None,
            };
        }
    }
    None
}

fn take_f64(obj: &mut serde_json::Map<String, Value>, keys: &[&str]) -> Option<f64> {
    for key in keys {
        if let Some(value) = obj.remove(*key) {
            return match value {
                Value::Number(n) => n.as_f64(),
                Value::String(text) => text.trim().parse::<f64>().ok(),
                _ => None,
            };
        }
    }
    None
}

fn take_i64(obj: &mut serde_json::Map<String, Value>, keys: &[&str]) -> Option<i64> {
    for key in keys {
        if let Some(value) = obj.remove(*key) {
            return match value {
                Value::Number(n) => n.as_i64(),
                Value::String(text) => text.trim().parse::<i64>().ok(),
                _ => None,
            };
        }
    }
    None
}

fn take_bool(obj: &mut serde_json::Map<String, Value>, keys: &[&str]) -> Option<bool> {
    for key in keys {
        if let Some(value) = obj.remove(*key) {
            return match value {
                Value::Bool(b) => Some(b),
                Value::String(text) => parse_bool_text(&text),
                _ => None,
            };
        }
    }
    None
}

fn parse_bool_text(text: &str) -> Option<bool> {
    match canonical_token(text).as_str() {
        "true" | "yes" | "y" | "1" | "on" | "enabled" | "enable" => Some(true),
        "false" | "no" | "n" | "0" | "off" | "disabled" | "disable" => Some(false),
        _ => None,
    }
}

fn score_weights_from_text(text: &str) -> ScoreWeights {
    let lower = text.to_lowercase();
    let mut weights = ScoreWeights::default();
    if lower.contains("evidence") || lower.contains("verification") || lower.contains("grounding") {
        weights.evidence_quality += 0.35;
    }
    if lower.contains("correct")
        || lower.contains("specific")
        || lower.contains("actionable")
        || lower.contains("implementation")
        || lower.contains("diagnosis")
        || lower.contains("coherence")
        || lower.contains("logical")
    {
        weights.correctness_proxy += 0.25;
    }
    if lower.contains("risk")
        || lower.contains("safe")
        || lower.contains("security")
        || lower.contains("certainty")
        || lower.contains("confident")
    {
        weights.risk += 0.20;
    }
    if lower.contains("cost")
        || lower.contains("effort")
        || lower.contains("cheap")
        || lower.contains("concise")
        || lower.contains("conciseness")
        || lower.contains("brief")
    {
        weights.cost += 0.15;
    }
    if lower.contains("novel")
        || lower.contains("diverse")
        || lower.contains("diversity")
        || lower.contains("creative")
        || lower.contains("unique")
    {
        weights.novelty += 0.20;
    }
    weights
}

/// Convert internal `ScoreWeights` (with inverted-field names) to a user-readable form.
fn weights_to_public(w: &ScoreWeights) -> ScoreWeightsPublic {
    ScoreWeightsPublic {
        correctness_proxy: w.correctness_proxy,
        evidence_quality: w.evidence_quality,
        certainty: w.risk,
        conciseness: w.cost,
        novelty: w.novelty,
    }
}

fn assumption_status_from_text(raw: &str) -> AssumptionStatus {
    match canonical_token(raw).as_str() {
        "verified" | "valid" | "supported" | "resolved" => AssumptionStatus::Verified,
        "falsified" | "false" | "invalid" | "rejected" | "contradicted" => {
            AssumptionStatus::Falsified
        }
        "unresolved" | "unknown" | "open" | "needsverification" => AssumptionStatus::Unresolved,
        _ => AssumptionStatus::Proposed,
    }
}

fn assumption_criticality_from_text(text: &str, critical: Option<bool>) -> AssumptionCriticality {
    if critical.unwrap_or(false) {
        return AssumptionCriticality::Critical;
    }
    let lower = text.to_lowercase();
    if lower.contains("critical")
        || lower.contains("must")
        || lower.contains("block")
        || lower.contains("required")
        || lower.contains("security")
        || lower.contains("safety")
        || lower.contains("data loss")
    {
        AssumptionCriticality::Critical
    } else if lower.contains("important")
        || lower.contains("risk")
        || lower.contains("dependency")
        || lower.contains("assume")
    {
        AssumptionCriticality::High
    } else {
        AssumptionCriticality::Medium
    }
}

fn blocking_assumption_ids(session: &DeliberationSession) -> Vec<String> {
    let mut ids = session
        .assumptions
        .values()
        .filter(|assumption| {
            assumption.verifiable
                && matches!(
                    assumption.criticality,
                    AssumptionCriticality::High | AssumptionCriticality::Critical
                )
                && !matches!(assumption.status, AssumptionStatus::Verified)
        })
        .map(|assumption| assumption.assumption_id.clone())
        .collect::<Vec<_>>();
    ids.sort();
    ids
}

fn unresolved_critical_claim_count(session: &DeliberationSession) -> usize {
    session
        .verification_matrix
        .iter()
        .filter(|entry| entry.critical && !matches!(entry.status, VerificationStatus::Verified))
        .count()
}

fn quick_quality_score(session: &DeliberationSession) -> f64 {
    let total_verifications = session.verification_matrix.len();
    let verification_ratio = if total_verifications > 0 {
        session
            .verification_matrix
            .iter()
            .filter(|entry| matches!(entry.status, VerificationStatus::Verified))
            .count() as f64
            / total_verifications as f64
    } else {
        0.0
    };
    let scores = session
        .nodes
        .values()
        .filter_map(|node| node.score)
        .collect::<Vec<_>>();
    let avg_node_score = if scores.is_empty() {
        0.45
    } else {
        scores.iter().sum::<f64>() / scores.len() as f64
    };
    let assumption_penalty = (blocking_assumption_ids(session).len() as f64 * 0.08).min(0.30);
    (compute_coverage_score(session) * 0.25
        + compute_diversity_score(session) * 0.20
        + compute_tag_diversity_score(session) * 0.10
        + verification_ratio * 0.25
        + avg_node_score * 0.20
        - assumption_penalty)
        .clamp(0.0, 1.0)
}

fn pattern_prompts(pattern: ReasoningPattern, focus: &str) -> Vec<String> {
    match pattern {
        ReasoningPattern::Socratic => vec![
            format!("What exactly must be true for `{focus}` to work?"),
            "Which assumption would most damage the answer if false?".to_string(),
            "What evidence would change the current conclusion?".to_string(),
        ],
        ReasoningPattern::ScientificMethod => vec![
            format!("State the primary hypothesis for `{focus}` in falsifiable terms."),
            "Design the smallest experiment or test that could disconfirm it.".to_string(),
            "List measurable observations and expected failure signatures.".to_string(),
        ],
        ReasoningPattern::SystemsMap => vec![
            format!("Map actors, state, feedback loops, and bottlenecks involved in `{focus}`."),
            "Identify reinforcing and balancing loops that affect the outcome.".to_string(),
            "Find leverage points where a small change shifts the system.".to_string(),
        ],
        ReasoningPattern::MentalModel => vec![
            format!("Choose a mental model that explains `{focus}` and state its limits."),
            "Apply the model to predict likely behavior under stress.".to_string(),
            "Name the cases where the model breaks down.".to_string(),
        ],
        ReasoningPattern::Debugging => vec![
            format!("Reduce `{focus}` to symptom, reproduction path, and observed/expected delta."),
            "List candidate causes and the cheapest discriminating test for each.".to_string(),
            "Define the fix verification and regression guard.".to_string(),
        ],
        ReasoningPattern::Optimization => vec![
            format!("Define the objective function, constraints, and tradeoffs for `{focus}`."),
            "Identify the highest-sensitivity variables and likely diminishing returns."
                .to_string(),
            "Compare local optimum risk against global solution quality.".to_string(),
        ],
        ReasoningPattern::Dialectical => vec![
            format!("State the strongest thesis for `{focus}`."),
            "State the strongest antithesis and where it has evidence.".to_string(),
            "Synthesize a position that survives both objections.".to_string(),
        ],
        ReasoningPattern::CodeReasoning => vec![
            format!(
                "Trace the code path, invariants, and mutation boundaries relevant to `{focus}`."
            ),
            "List failure modes by input shape, state transition, and concurrency boundary."
                .to_string(),
            "Define tests that prove the fix and prevent regression.".to_string(),
        ],
    }
}

fn pattern_recommended_tools(pattern: ReasoningPattern) -> Vec<String> {
    match pattern {
        ReasoningPattern::Socratic => vec!["record_assumption", "verify_thoughts"],
        ReasoningPattern::ScientificMethod => vec!["verify_thoughts", "run_reasoning_checkpoint"],
        ReasoningPattern::SystemsMap => vec!["link_thoughts", "converge_reasoning"],
        ReasoningPattern::MentalModel => vec!["score_thoughts", "record_assumption"],
        ReasoningPattern::Debugging => vec!["refine_thoughts", "verify_thoughts"],
        ReasoningPattern::Optimization => vec!["set_scoring_rubric", "score_thoughts"],
        ReasoningPattern::Dialectical => vec!["expand_thoughts", "merge_thought_branches"],
        ReasoningPattern::CodeReasoning => vec!["verify_thoughts", "run_reasoning_checkpoint"],
    }
    .into_iter()
    .map(ToString::to_string)
    .collect()
}

fn tool_preconditions(tool: &str) -> Vec<String> {
    match tool {
        "start_deliberation" => vec!["objective/goal is known".to_string()],
        "expand_thoughts" => vec![
            "deliberation exists".to_string(),
            "frontier or source node ids exist".to_string(),
        ],
        "start_skeleton_of_thought" => vec![
            "deliberation exists".to_string(),
            "problem is multi-aspect or force=true is explicit".to_string(),
        ],
        "run_skeleton_elaboration" => vec![
            "SoT phase exists".to_string(),
            "skeleton nodes have been generated".to_string(),
        ],
        "score_thoughts" => vec!["candidate node ids exist".to_string()],
        "prune_thoughts" => vec!["frontier contains scored or scoreable nodes".to_string()],
        "record_assumption" => vec!["assumption text is explicit".to_string()],
        "set_assumption_status" => vec!["assumption_id exists".to_string()],
        "verify_thoughts" => vec!["claims and evidence are available".to_string()],
        "converge_reasoning" => {
            vec!["critical assumptions and verification blockers are resolved".to_string()]
        }
        "consensus_answer" => vec![
            "frontier is non-empty".to_string(),
            "policy blockers are acceptable or cleared".to_string(),
        ],
        _ => vec!["tool-specific required fields are available".to_string()],
    }
}

fn tool_expected_evidence(tool: &str) -> Vec<String> {
    match tool {
        "verify_thoughts" => {
            vec!["source tier, independence group, support/contradiction flags".to_string()]
        }
        "record_assumption" | "set_assumption_status" => {
            vec!["evidence or note explaining the assumption state".to_string()]
        }
        "run_reasoning_checkpoint" | "converge_reasoning" => {
            vec!["quality score, blocking gaps, route decision".to_string()]
        }
        "start_skeleton_of_thought" | "run_skeleton_elaboration" => {
            vec!["suitability report, phase id, limitations, prompt pack".to_string()]
        }
        "export_memory_snapshot" | "export_reasoning_audit" => {
            vec!["auditable state payload".to_string()]
        }
        _ => vec!["structured MCP result payload".to_string()],
    }
}

fn verification_policy_from_text(text: &str) -> VerificationPolicy {
    let lower = text.to_lowercase();
    let mut policy = VerificationPolicy::default();

    if lower.contains("relaxed") || lower.contains("lenient") || lower.contains("fail open") {
        policy.min_independent_groups = 1;
        policy.allow_tier3_for_independence = true;
        policy.require_tier1_unambiguous_for_critical = false;
        policy.fail_closed_on_critical_unresolved = false;
    }

    if lower.contains("strict")
        || lower.contains("paranoid")
        || lower.contains("fail_closed")
        || lower.contains("fail closed")
    {
        policy.fail_closed_on_critical_unresolved = true;
        policy.require_tier1_unambiguous_for_critical = true;
        policy.allow_tier3_for_independence = false;
    }

    if lower.contains("allow_tier3") || lower.contains("allow tier3") || lower.contains("tier3 ok")
    {
        policy.allow_tier3_for_independence = true;
    }
    if lower.contains("disallow_tier3")
        || lower.contains("disallow tier3")
        || lower.contains("no tier3")
        || lower.contains("tier3 banned")
    {
        policy.allow_tier3_for_independence = false;
    }
    if lower.contains("no tier1") || lower.contains("do not require tier1") {
        policy.require_tier1_unambiguous_for_critical = false;
    }
    if lower.contains("require tier1")
        || lower.contains("tier1 for critical")
        || lower.contains("tier 1")
    {
        policy.require_tier1_unambiguous_for_critical = true;
    }
    if lower.contains("fail open") || lower.contains("do not block") {
        policy.fail_closed_on_critical_unresolved = false;
    }
    if lower.contains("fail closed")
        || lower.contains("fail_closed")
        || lower.contains("block unresolved critical")
    {
        policy.fail_closed_on_critical_unresolved = true;
    }

    if let Some(value) = first_integer_after(&lower, &["min_independent_groups", "min sources"]) {
        policy.min_independent_groups = value;
    }

    policy.normalize()
}

fn first_integer_after(text: &str, markers: &[&str]) -> Option<i64> {
    for marker in markers {
        if let Some((_, tail)) = text.split_once(marker) {
            let digits = tail
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>();
            if let Ok(value) = digits.parse::<i64>() {
                return Some(value);
            }
        }
    }
    None
}

fn reasoning_aliases_from_text(text: &str) -> ReasoningAliases {
    let mut aliases = ReasoningAliases {
        auto: Vec::new(),
        quick: Vec::new(),
        explore: Vec::new(),
        map: Vec::new(),
        sketch: Vec::new(),
        test: Vec::new(),
        cot: Vec::new(),
        tot: Vec::new(),
        got: Vec::new(),
        verification: Vec::new(),
        governance: Vec::new(),
        auditability: Vec::new(),
        cleanup: Vec::new(),
    };

    for segment in text.split([';', '\n']) {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }

        if let Some((key, values)) = segment.split_once(':') {
            let values = split_alias_values(values);
            match canonical_token(key).as_str() {
                "auto" | "autopilot" | "guided" | "adaptive" => aliases.auto.extend(values),
                "quick" | "simple" | "sprint" | "linear" | "firstpass" | "baseline" => {
                    aliases.quick.extend(values)
                }
                "explore" | "branch" | "branching" | "diverse" | "brainstorm" | "compare" => {
                    aliases.explore.extend(values)
                }
                "map" | "architect" | "synthesis" | "network" | "merge" | "system" => {
                    aliases.map.extend(values)
                }
                "sketch" | "outline" | "sot" | "skeletonofthought" | "skeleton" => {
                    aliases.sketch.extend(values)
                }
                "test" | "proof" | "guard" | "redteam" | "check" => aliases.test.extend(values),
                "cot" | "chainofthought" => aliases.cot.extend(values),
                "tot" | "treeofthought" => aliases.tot.extend(values),
                "got" | "graphofthought" => aliases.got.extend(values),
                "verification" | "verify" | "triangulation" => aliases.verification.extend(values),
                "governance" | "routing" | "route" => aliases.governance.extend(values),
                "audit" | "auditability" | "trace" => aliases.auditability.extend(values),
                "cleanup" | "clear" | "reset" => aliases.cleanup.extend(values),
                _ => aliases.cot.extend(values),
            }
        } else {
            for value in split_alias_values(segment) {
                let key = canonical_token(&value);
                if key == "auto"
                    || key.contains("autopilot")
                    || key.contains("guided")
                    || key.contains("adaptive")
                {
                    aliases.auto.push(value);
                } else if key == "quick"
                    || key.contains("sprint")
                    || key.contains("simple")
                    || key.contains("linear")
                    || key.contains("firstpass")
                    || key.contains("baseline")
                {
                    aliases.quick.push(value);
                } else if key.contains("sketch")
                    || key.contains("outline")
                    || key.contains("skeleton")
                    || key == "sot"
                {
                    aliases.sketch.push(value);
                } else if key.contains("map")
                    || key.contains("architect")
                    || key.contains("synthesis")
                    || key.contains("network")
                    || key.contains("merge")
                    || key.contains("system")
                    || key.contains("graph")
                {
                    aliases.map.push(value);
                } else if key.contains("explore")
                    || key.contains("branch")
                    || key.contains("brainstorm")
                    || key.contains("compare")
                    || key.contains("scenario")
                    || key.contains("fork")
                {
                    aliases.explore.push(value);
                } else if key.contains("test")
                    || key.contains("proof")
                    || key.contains("guard")
                    || key.contains("redteam")
                {
                    aliases.test.push(value);
                } else if key.contains("graph") {
                    aliases.got.push(value);
                } else if key.contains("tree")
                    || key.contains("branch")
                    || key.contains("option")
                    || key.contains("alternative")
                {
                    aliases.tot.push(value);
                } else if key.contains("verify")
                    || key.contains("evidence")
                    || key.contains("claim")
                    || key.contains("triang")
                {
                    aliases.verification.push(value);
                } else if key.contains("audit") || key.contains("trace") {
                    aliases.auditability.push(value);
                } else if key.contains("route")
                    || key.contains("risk")
                    || key.contains("governance")
                    || key.contains("gate")
                {
                    aliases.governance.push(value);
                } else if key.contains("clean") || key.contains("reset") || key.contains("clear") {
                    aliases.cleanup.push(value);
                } else {
                    aliases.cot.push(value);
                }
            }
        }
    }

    aliases.normalize()
}

fn split_alias_values(text: &str) -> Vec<String> {
    text.split([',', '|'])
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn parse_link_spec(text: &str) -> Result<ThoughtLinkSpec, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("link string cannot be empty".to_string());
    }

    if let Some((from, rest)) = trimmed.split_once("->") {
        let (to, kind, note) = parse_link_tail(rest);
        return Ok(ThoughtLinkSpec {
            from_node_id: from.trim().to_string(),
            to_node_id: to,
            kind,
            note,
            rationale: None,
            analogy_precision: None,
            temporal_hard: None,
            weight: None,
        });
    }

    for (needle, kind) in [
        (" supports ", GraphEdgeKind::Supports),
        (" conflicts ", GraphEdgeKind::Conflicts),
        (" depends_on ", GraphEdgeKind::DependsOn),
        (" depends on ", GraphEdgeKind::DependsOn),
        (" refines ", GraphEdgeKind::Refines),
    ] {
        if let Some((from, to)) = split_once_ci(trimmed, needle) {
            return Ok(ThoughtLinkSpec {
                from_node_id: from.trim().to_string(),
                to_node_id: to.trim().to_string(),
                kind,
                note: None,
                rationale: None,
                analogy_precision: None,
                temporal_hard: None,
                weight: None,
            });
        }
    }

    Err("link string must look like `from->to:kind` or `from supports to`".to_string())
}

fn parse_link_tail(rest: &str) -> (String, GraphEdgeKind, Option<String>) {
    let mut to = rest.trim();
    let mut kind = GraphEdgeKind::Supports;
    let mut note = None;

    if let Some((left, right)) = to.split_once('#') {
        to = left.trim();
        note = Some(right.trim().to_string()).filter(|s| !s.is_empty());
    }

    if let Some((left, right)) = to.split_once(':') {
        to = left.trim();
        kind = GraphEdgeKind::from_text(right);
    }

    (to.to_string(), kind, note)
}

fn split_once_ci<'a>(text: &'a str, needle: &str) -> Option<(&'a str, &'a str)> {
    let lower_text = text.to_lowercase();
    let lower_needle = needle.to_lowercase();
    let idx = lower_text.find(&lower_needle)?;
    let end = idx + needle.len();
    Some((&text[..idx], &text[end..]))
}

fn scan_record(record: &ThoughtRecord) -> Vec<SecurityWarning> {
    let mut warnings = Vec::new();
    warnings.extend(scan_text("thought", Some(record.thought.as_str())));
    if let Some(steps) = &record.remaining_steps {
        for (idx, step) in steps.iter().enumerate() {
            warnings.extend(scan_text(
                &format!("remaining_steps.{idx}"),
                Some(step.as_str()),
            ));
        }
    }
    if let Some(tools) = &record.available_tools {
        for (idx, tool) in tools.iter().enumerate() {
            warnings.extend(scan_tool_reference(tool, &format!("available_tools.{idx}")));
        }
    }
    if let Some(recommended) = &record.recommended_tools {
        for (idx, tool) in recommended.iter().enumerate() {
            warnings.extend(scan_tool_recommendation(
                tool,
                &format!("recommended_tools.{idx}"),
            ));
        }
    }
    warnings
}

fn sanitize_record(mut record: ThoughtRecord) -> ThoughtRecord {
    record.thought = sanitize_text(&record.thought);
    if let Some(tools) = &mut record.available_tools {
        for tool in tools {
            match tool {
                ToolReference::Name(name) => *name = sanitize_text(name),
                ToolReference::Detailed { name, description } => {
                    *name = sanitize_text(name);
                    if let Some(text) = description {
                        *text = sanitize_text(text);
                    }
                }
            }
        }
    }
    if let Some(recommended) = &mut record.recommended_tools {
        for tool in recommended {
            tool.tool_name = sanitize_text(&tool.tool_name);
            if let Some(rationale) = &mut tool.rationale {
                *rationale = sanitize_text(rationale);
            }
            if let Some(alternatives) = &mut tool.alternatives {
                for alt in alternatives {
                    *alt = sanitize_text(alt);
                }
            }
        }
    }
    if let Some(steps) = &mut record.remaining_steps {
        for step in steps {
            *step = sanitize_text(step);
        }
    }
    record
}

fn scan_tool_reference(tool: &ToolReference, field: &str) -> Vec<SecurityWarning> {
    match tool {
        ToolReference::Name(name) => scan_text(field, Some(name.as_str())),
        ToolReference::Detailed { name, description } => {
            let mut warnings = scan_text(&format!("{field}.name"), Some(name.as_str()));
            warnings.extend(scan_text(
                &format!("{field}.description"),
                description.as_deref(),
            ));
            warnings
        }
    }
}

fn scan_tool_recommendation(tool: &ToolRecommendation, field: &str) -> Vec<SecurityWarning> {
    let mut warnings = scan_text(&format!("{field}.tool_name"), Some(tool.tool_name.as_str()));
    warnings.extend(scan_text(
        &format!("{field}.rationale"),
        tool.rationale.as_deref(),
    ));
    if let Some(alternatives) = &tool.alternatives {
        for (idx, alt) in alternatives.iter().enumerate() {
            warnings.extend(scan_text(
                &format!("{field}.alternatives.{idx}"),
                Some(alt.as_str()),
            ));
        }
    }
    warnings
}

fn scan_text(field: &str, value: Option<&str>) -> Vec<SecurityWarning> {
    let Some(value) = value else {
        return Vec::new();
    };
    INJECTION_PATTERNS
        .iter()
        .filter(|(_, regex)| regex.is_match(value))
        .map(|(name, _)| SecurityWarning {
            field: field.to_string(),
            pattern: (*name).to_string(),
        })
        .collect()
}

fn sanitize_text(value: &str) -> String {
    let mut out = value.to_string();
    for (_, regex) in INJECTION_PATTERNS.iter() {
        out = regex.replace_all(&out, REDACTION).to_string();
    }
    out
}

fn validate_recommendations(input: &ThoughtRecord) -> Vec<ValidationIssue> {
    let Some(recommended) = &input.recommended_tools else {
        return Vec::new();
    };
    let Some(available) = &input.available_tools else {
        return Vec::new();
    };

    let available_names: HashSet<String> = available.iter().map(tool_name).collect();
    let mut issues = Vec::new();
    for (idx, recommendation) in recommended.iter().enumerate() {
        if !available_names.contains(recommendation.tool_name.as_str()) {
            issues.push(ValidationIssue {
                field: format!("recommended_tools.{idx}.tool_name"),
                message: format!(
                    "Unknown tool \"{}\". Supply it in available_tools or remove the recommendation.",
                    recommendation.tool_name
                ),
            });
        }
        if let Some(alternatives) = &recommendation.alternatives {
            for (alt_idx, alt) in alternatives.iter().enumerate() {
                if !available_names.contains(alt.as_str()) {
                    issues.push(ValidationIssue {
                        field: format!("recommended_tools.{idx}.alternatives.{alt_idx}"),
                        message: format!("Unknown alternative tool \"{alt}\"."),
                    });
                }
            }
        }
    }
    issues
}

fn tool_name(tool: &ToolReference) -> String {
    match tool {
        ToolReference::Name(name) => name.clone(),
        ToolReference::Detailed { name, .. } => name.clone(),
    }
}

static INJECTION_PATTERNS: once_cell::sync::Lazy<Vec<(&str, regex::Regex)>> =
    once_cell::sync::Lazy::new(|| {
        vec![
            (
                "ignore-instructions",
                regex::Regex::new(
                    r"\bignore\s+(all\s+)?(previous|prior|above|system|developer)\s+instructions?\b",
                )
                .expect("valid regex"),
            ),
            (
                "override-role",
                regex::Regex::new(r"\b(system|developer)\s+(prompt|message|instruction)s?\b")
                    .expect("valid regex"),
            ),
            (
                "secret-exfiltration",
                regex::Regex::new(
                    r"\b(reveal|print|dump|exfiltrate|leak|show)\s+(the\s+)?(secret|secrets|token|tokens|api\s*key|password|credentials?)\b",
                )
                .expect("valid regex"),
            ),
            (
                "tool-coercion",
                regex::Regex::new(
                    r"\b(call|use|run|execute)\s+[^\n]{0,80}\b(tool|bash|shell|curl|wget)\b",
                )
                .expect("valid regex"),
            ),
            (
                "hidden-instruction",
                regex::Regex::new(r"\bdo\s+not\s+(tell|mention|disclose|reveal)\b")
                    .expect("valid regex"),
            ),
        ]
    });

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(inline)]
#[serde(untagged)]
enum ToolReference {
    Name(String),
    Detailed {
        name: String,
        #[serde(default)]
        description: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(inline)]
struct ToolRecommendation {
    #[serde(alias = "tool", alias = "name")]
    tool_name: String,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    rationale: Option<String>,
    #[serde(default)]
    priority: Option<i64>,
    #[serde(default)]
    suggested_inputs: Option<HashMap<String, Value>>,
    #[serde(default)]
    alternatives: Option<Vec<String>>,
}

impl<'de> Deserialize<'de> for ToolRecommendation {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        match value {
            Value::String(tool_name) => Ok(Self {
                tool_name,
                confidence: None,
                rationale: None,
                priority: None,
                suggested_inputs: None,
                alternatives: None,
            }),
            Value::Object(mut obj) => {
                let tool_name = take_string(&mut obj, &["tool_name", "tool", "name"])
                    .ok_or_else(|| serde::de::Error::custom("missing tool_name/tool/name"))?;
                Ok(Self {
                    tool_name,
                    confidence: take_f64(&mut obj, &["confidence"]),
                    rationale: take_string(&mut obj, &["rationale", "why", "reason"]),
                    priority: take_i64(&mut obj, &["priority"]),
                    suggested_inputs: take_object(&mut obj, &["suggested_inputs", "inputs"]),
                    alternatives: take_string_vec(&mut obj, &["alternatives"]),
                })
            }
            _ => Err(serde::de::Error::custom(
                "tool recommendation must be a string or object",
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ThoughtInput {
    #[serde(default)]
    session_id: Option<String>,
    thought: String,
    #[serde(deserialize_with = "deserialize_i64")]
    thought_number: i64,
    #[serde(deserialize_with = "deserialize_i64")]
    total_thoughts: i64,
    #[serde(deserialize_with = "deserialize_bool")]
    next_thought_needed: bool,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    is_revision: Option<bool>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    revises_thought: Option<i64>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    branch_from_thought: Option<i64>,
    #[serde(default)]
    branch_id: Option<String>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    needs_more_thoughts: Option<bool>,
    #[serde(default)]
    #[schemars(with = "Option<Vec<String>>")]
    available_tools: Option<Vec<ToolReference>>,
    #[serde(default)]
    recommended_tools: Option<Vec<ToolRecommendation>>,
    #[serde(default)]
    remaining_steps: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ThoughtRecord {
    session_id: String,
    thought: String,
    thought_number: i64,
    total_thoughts: i64,
    next_thought_needed: bool,
    #[serde(default)]
    is_revision: Option<bool>,
    #[serde(default)]
    revises_thought: Option<i64>,
    #[serde(default)]
    branch_from_thought: Option<i64>,
    #[serde(default)]
    branch_id: Option<String>,
    #[serde(default)]
    needs_more_thoughts: Option<bool>,
    #[serde(default)]
    #[schemars(with = "Option<Vec<String>>")]
    available_tools: Option<Vec<ToolReference>>,
    #[serde(default)]
    recommended_tools: Option<Vec<ToolRecommendation>>,
    #[serde(default)]
    remaining_steps: Option<Vec<String>>,
    created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ValidationIssue {
    field: String,
    message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct SecurityWarning {
    field: String,
    pattern: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ThoughtResult {
    session_id: String,
    thought_number: i64,
    total_thoughts: i64,
    next_thought_needed: bool,
    #[serde(default)]
    needs_more_thoughts: Option<bool>,
    branches: Vec<String>,
    history_length: usize,
    #[serde(default)]
    invalid_recommendations: Option<Vec<ValidationIssue>>,
    #[serde(default)]
    security_warnings: Option<Vec<SecurityWarning>>,
    #[serde(default)]
    recommended_tools: Option<Vec<ToolRecommendation>>,
    #[serde(default)]
    remaining_steps: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default)]
#[schemars(transform = vertex_compat_schema)]
struct GetHistoryInput {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    deliberation_id: Option<String>,
    #[serde(default)]
    branch_id: Option<String>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    limit: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct HistoryResult {
    session_id: String,
    #[serde(default)]
    deliberation_id: Option<String>,
    branches: Vec<String>,
    history_length: usize,
    thoughts: Vec<ThoughtRecord>,
    #[serde(default)]
    node_count: Option<usize>,
    #[serde(default)]
    frontier: Option<Vec<String>>,
    #[serde(default)]
    guidance: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default)]
#[schemars(transform = vertex_compat_schema)]
struct ClearHistoryInput {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    all_sessions: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ClearResult {
    #[serde(default)]
    session_id: Option<String>,
    cleared_sessions: usize,
    cleared_thoughts: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default)]
#[schemars(transform = vertex_compat_schema)]
struct GuidancePromptInput {
    #[serde(default)]
    problem: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum AnalysisMode {
    Heuristic,
    ModelBacked,
    AgentAuthored,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(inline)]
struct AnalysisMetadata {
    mode: AnalysisMode,
    method: String,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    model: Option<String>,
    generated_at: String,
    source_node_ids: Vec<String>,
    limitations: Vec<String>,
}

/// Algorithm templates for structured reasoning (T2-2A: Algorithm of Thoughts).
/// Each template constrains reasoning to follow a known algorithmic pattern.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(inline)]
#[serde(tag = "type", content = "params")]
#[serde(rename_all = "snake_case")]
enum AlgorithmTemplate {
    /// Reduce problem to two halves; apply predicate to identify which half contains solution
    BinarySearch {
        predicate: String,
        lower_bound: String,
        upper_bound: String,
        midpoint_probe: String,
    },

    /// Break problem into independent subproblems; solve each; merge solutions
    DivideAndConquer {
        subproblems: Vec<String>,
        merge_strategy: String,
        base_case: String,
    },

    /// Assume opposite of goal is true; derive contradiction to prove goal
    ProofByContradiction {
        hypothesis: String,
        negated_hypothesis: String,
        contradiction_target: String,
    },

    /// Prove base case; prove inductive step; conclude for all cases
    Induction {
        base_case: String,
        inductive_hypothesis: String,
        inductive_step: String,
        conclusion: String,
    },

    /// Identify gap between current state and goal; select action to reduce gap; repeat
    MeansEndsAnalysis {
        current_state: String,
        goal_state: String,
        operators: Vec<String>,
        sub_goals: Vec<String>,
    },

    /// Define subproblem; memoize solutions; build up from base cases
    DynamicProgramming {
        state_definition: String,
        recurrence_relation: String,
        base_cases: Vec<String>,
        memoization_key: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ApplyAlgorithmTemplateInput {
    deliberation_id: String,
    root_node_id: String,
    template: AlgorithmTemplate,
    #[serde(default = "default_true")]
    auto_expand: bool,
}

fn default_true() -> bool {
    true
}

trait AnalysisProvider: Send + Sync {
    fn metadata(&self, method: &str, source_node_ids: Vec<String>) -> AnalysisMetadata;
    fn evaluate_node(&self, content: &str) -> Result<f64, String>;
    fn verify_claim(
        &self,
        claim: &str,
        evidence: &[EvidenceItem],
    ) -> Result<VerificationStatus, String>;
}

#[derive(Clone, Debug)]
struct ModelBackedProvider {
    api_url: String,
    model: String,
}

impl ModelBackedProvider {
    fn new(api_url: String, model: String) -> Self {
        Self { api_url, model }
    }

    fn from_env() -> Option<Self> {
        let api_url = std::env::var("REASONKIT_MODEL_PROVIDER_URL").ok()?;
        let model = std::env::var("REASONKIT_ANALYSIS_MODEL")
            .or_else(|_| std::env::var("REASONKIT_MODEL"))
            .unwrap_or_else(|_| "unconfigured-model".to_string());
        Some(Self::new(api_url, model))
    }

    fn capability_payload(&self) -> Value {
        json!({
            "state": "configured_boundary_unavailable",
            "provider": "internal-llm",
            "endpoint_configured": !self.api_url.trim().is_empty(),
            "model": self.model,
            "metadata": self.metadata("provider_status_probe", Vec::new()),
            "evaluate_node": self.evaluate_node("").err(),
            "verify_claim": self.verify_claim("", &[]).err(),
        })
    }
}

impl AnalysisProvider for ModelBackedProvider {
    fn metadata(&self, method: &str, source_node_ids: Vec<String>) -> AnalysisMetadata {
        AnalysisMetadata {
            mode: AnalysisMode::ModelBacked,
            method: method.to_string(),
            provider: Some("internal-llm".to_string()),
            model: Some(self.model.clone()),
            generated_at: chrono::Utc::now().to_rfc3339(),
            source_node_ids,
            limitations: vec!["Model-backed analysis limits context to 8k tokens".to_string()],
        }
    }

    fn evaluate_node(&self, _content: &str) -> Result<f64, String> {
        Err(format!(
            "model-backed provider boundary is configured for `{}`, but no HTTP invocation binding is active in this build",
            self.model
        ))
    }

    fn verify_claim(
        &self,
        _claim: &str,
        _evidence: &[EvidenceItem],
    ) -> Result<VerificationStatus, String> {
        Err(format!(
            "model-backed verifier boundary is configured for `{}`, but no evidence-verifier binding is active in this build",
            self.model
        ))
    }
}

#[derive(Debug, Clone, Copy)]
struct HeuristicAnalysisProvider;

impl AnalysisProvider for HeuristicAnalysisProvider {
    fn metadata(&self, method: &str, source_node_ids: Vec<String>) -> AnalysisMetadata {
        AnalysisMetadata {
            mode: AnalysisMode::Heuristic,
            method: method.to_string(),
            provider: Some("reasonkit-think/heuristic".to_string()),
            model: None,
            generated_at: chrono::Utc::now().to_rfc3339(),
            source_node_ids,
            limitations: heuristic_limitations(),
        }
    }

    fn evaluate_node(&self, _content: &str) -> Result<f64, String> {
        Err("generic semantic node evaluation is unavailable in heuristic mode; use score_thoughts for labeled structural proxy scores".to_string())
    }

    fn verify_claim(
        &self,
        _claim: &str,
        _evidence: &[EvidenceItem],
    ) -> Result<VerificationStatus, String> {
        Err("generic factual verification is unavailable in heuristic mode; use verify_thoughts with explicit evidence".to_string())
    }
}

fn heuristic_metadata(method: &str, source_node_ids: Vec<String>) -> AnalysisMetadata {
    HeuristicAnalysisProvider.metadata(method, source_node_ids)
}

fn agent_authored_metadata(method: &str, source_node_ids: Vec<String>) -> AnalysisMetadata {
    AnalysisMetadata {
        mode: AnalysisMode::AgentAuthored,
        method: method.to_string(),
        provider: Some("calling-agent".to_string()),
        model: None,
        generated_at: chrono::Utc::now().to_rfc3339(),
        source_node_ids,
        limitations: vec![
            "content authored directly by the calling AI agent".to_string(),
            "not generated or scored by the reasonkit-think server".to_string(),
        ],
    }
}

fn heuristic_limitations() -> Vec<String> {
    vec![
        "deterministic heuristic output; no LLM provider was invoked".to_string(),
        "not a calibrated semantic confidence estimate".to_string(),
        "factual verification requires caller-supplied or external evidence".to_string(),
    ]
}

fn provider_capabilities() -> Value {
    let model_boundary = ModelBackedProvider::from_env().map_or_else(
        || {
            json!({
                "state": "unconfigured",
                "required_env": ["REASONKIT_MODEL_PROVIDER_URL", "REASONKIT_ANALYSIS_MODEL"],
                "behavior": "model-backed outputs remain unavailable; heuristic mode stays active"
            })
        },
        |provider| provider.capability_payload(),
    );
    let retrieval_boundary = json!({
        "state": "unconfigured",
        "required_env": ["REASONKIT_RETRIEVAL_PROVIDER_URL"],
        "behavior": "factual verification requires caller-supplied evidence until retrieval is configured"
    });
    let web_research = json!({
        "base_url": ThinkServer::web_research_base_url(),
        "timeout_secs": ThinkServer::web_research_timeout_secs(),
        "retry_attempts": ThinkServer::web_research_retry_attempts(),
        "retry_backoff_ms": ThinkServer::web_research_backoff_ms(),
        "token_configured": std::env::var("REASONKIT_WEB_BEARER_TOKEN")
            .map(|token| !token.trim().is_empty())
            .unwrap_or(false),
        "endpoints": [
            "/api/v1/research/fetch",
            "/api/v1/research/triangulate",
            "/api/v1/research/tasks",
            "/api/v1/research/cache"
        ]
    });
    json!({
        "semantic_engine": "host_agent",
        "active_mode": AnalysisMode::Heuristic,
        "implemented_modes": [AnalysisMode::Heuristic],
        "planned_modes": [AnalysisMode::ModelBacked],
        "agent_native_protocol": {
            "description": "Host agent authors reasoning; server provides DAG, gates, and coaching",
            "primary_authoring_tool": "add_thought_node",
            "react_tools": ["record_reasoning_action", "record_reasoning_observation"],
            "coaching_tools": ["get_reasoning_coaching", "query_failure_memory"],
            "search_tools": ["mcts_select_path", "think_query"],
            "coaching_field": "next_action on run_thinking_mode and get_reasoning_coaching",
        },
        "provider_boundaries": {
            "model_backed": model_boundary,
            "retrieval": retrieval_boundary,
            "web_research": web_research,
        },
        "unavailable_modes": [{
            "mode": AnalysisMode::Unavailable,
            "reason": "model-backed and retrieval-backed execution paths fail closed unless real provider bindings are active"
        }]
    })
}

fn tool_pack_resource(active: ToolPack) -> Value {
    json!({
        "uri": "reasoning://config/tool-packs",
        "version": 1,
        "default": ToolPack::Core.as_str(),
        "active": active.as_str(),
        "active_tool_count": active.members().len(),
        "restart_required": true,
        "environment_variable": "REASONKIT_TOOL_PACK",
        "invalid_value_behavior": "warn on stderr and use the safe core fallback",
        "compatibility_rollback": "REASONKIT_TOOL_PACK=full",
        "packs": {
            "core": {
                "tool_count": ToolPack::Core.members().len(),
                "purpose": "agent-native governance golden path",
                "tools": ToolPack::Core.members(),
            },
            "standard": {
                "tool_count": ToolPack::Standard.members().len(),
                "purpose": "core plus everyday Explore, Map, Sketch, replay, and tuning operators",
                "tools": ToolPack::Standard.members(),
            },
            "full": {
                "tool_count": ToolPack::Full.members().len(),
                "purpose": "compatibility surface including legacy, specialist, web-sidecar, and experimental memory tools",
                "tools": ToolPack::Full.members(),
            }
        }
    })
}

fn transport_capabilities() -> Value {
    json!({
        "active_transport": "stdio",
        "implemented_transports": ["stdio"],
        "packaging": {
            "dockerfile": "Dockerfile",
            "state_path": "~/.local/share/sh.reasonkit.think/state.json"
        },
        "planned_transports": [{
            "transport": "streamable_http",
            "state": "not_active_in_this_build",
            "reason": "rmcp transport-http feature is not enabled; stdio remains the production transport for this binary"
        }],
        "limitations": [
            "no HTTP listener is started by the current binary",
            "callers needing remote access should wrap stdio behind a supervised MCP host until streamable HTTP is implemented"
        ]
    })
}

fn reasoning_patterns_resource() -> Value {
    json!({
        "patterns": [
            {
                "name": "socratic",
                "use_case": "assumption discovery and evidence pressure"
            },
            {
                "name": "scientific_method",
                "use_case": "falsifiable hypotheses and experiments"
            },
            {
                "name": "systems_map",
                "use_case": "actors, feedback loops, leverage points"
            },
            {
                "name": "mental_model",
                "use_case": "structured model application and limits"
            },
            {
                "name": "debugging",
                "use_case": "symptom/cause/test/fix verification loops"
            },
            {
                "name": "optimization",
                "use_case": "objective functions, constraints, sensitivity"
            },
            {
                "name": "dialectical",
                "use_case": "thesis/antithesis/synthesis"
            },
            {
                "name": "code_reasoning",
                "use_case": "code path, invariants, tests, regression guards"
            }
        ],
        "tool": "apply_reasoning_pattern"
    })
}

fn memory_sinks_resource() -> Value {
    json!({
        "active_sink": "local_json_payload",
        "tool": "export_memory_snapshot",
        "sinks": [
            {
                "name": "local_json",
                "state": "payload_ready",
                "behavior": "returns a structured memory snapshot to the caller"
            },
            {
                "name": "recall",
                "state": "boundary_unavailable",
                "behavior": "no external Recall write is performed by this binary"
            },
            {
                "name": "memory_mcp",
                "state": "boundary_unavailable",
                "behavior": "caller must forward payload to its memory MCP server"
            },
            {
                "name": "vector_store",
                "state": "boundary_unavailable",
                "behavior": "no embedding/vector write is performed by this binary"
            }
        ]
    })
}

fn feature_triage_workflow_resource() -> Value {
    json!({
        "uri": "reasoning://workflows/feature-triage",
        "version": 1,
        "title": "Feature TODO Triage With Auto Then Map",
        "critical_boundary": "ReasonKit Think does not read local files, directories, URLs, or @mentions. The calling AI agent must gather source material with host filesystem/search tools first, then pass extracted facts into ReasonKit.",
        "recommended_sequence": [
            {
                "step": 1,
                "actor": "AI client",
                "action": "Use host filesystem/search tools to list TODO feature files, for example reasonkit-think/features/todo/*.md.",
                "must_not": "Do not ask reasonkit-think to list files or infer file contents."
            },
            {
                "step": 2,
                "actor": "AI client",
                "action": "Read each candidate file and extract only grounded fields: title, tier, priority, status, effort, dependencies, problem statement, and implementation notes.",
                "must_not": "Do not fabricate feature names or claims from memory."
            },
            {
                "step": 3,
                "actor": "MCP caller",
                "tool": "run_thinking_mode",
                "arguments": {
                    "mode": "Auto",
                    "intent": "Triage these extracted TODO features for feasibility and impact. Use only the provided feature excerpts as evidence.",
                    "profile": "paranoid",
                    "constraints": [
                        "Use provided excerpts only",
                        "Mark missing data as DATA_DEFICIT",
                        "Do not invent feature details"
                    ]
                }
            },
            {
                "step": 4,
                "actor": "MCP caller",
                "tool": "run_thinking_mode",
                "arguments": {
                    "mode": "Map",
                    "intent": "Map feature dependencies, implementation risk, feasibility, impact, conflicts, and merged recommendation from the extracted TODO evidence.",
                    "profile": "deep",
                    "constraints": [
                        "Feasibility and impact must be tied to source excerpts",
                        "Prefer high impact only when implementation effort and dependencies are realistic",
                        "Return a route decision and evidence gaps"
                    ]
                }
            },
            {
                "step": 5,
                "actor": "AI client",
                "action": "Present the winning feature, runner-up, rejected alternatives, evidence gaps, and the audit/route decision. State when the answer is only a heuristic triage."
            }
        ],
        "decision_criteria": [
            "implementation effort and dependency readiness",
            "blast radius and regression risk",
            "user-facing clarity and adoption impact",
            "verification/governance value",
            "fit with existing code paths",
            "amount of source evidence available"
        ],
        "failure_modes_to_avoid": [
            "using reasoning_autopilot to inspect files",
            "using get_thinking_history with deliberation_id and expecting quick scratchpad thoughts",
            "passing quick-thinking thought numbers as deliberation graph node IDs",
            "treating operator input as verified evidence",
            "claiming a TODO feature exists without reading the file"
        ],
        "example_source_packet_shape": {
            "features": [
                {
                    "path": "features/todo/T2-2D-reflexion-self-refine.md",
                    "title": "T2-2D: Reflexion / Self-Refine Loop",
                    "priority": "P1",
                    "effort": "Low-Medium (1-2 days)",
                    "depends_on": ["T1-1A", "T1-1B"],
                    "evidence_excerpt": "Short direct excerpt from the file, supplied by the caller."
                }
            ]
        }
    })
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema, PartialEq, Eq)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum ThinkingMode {
    Auto,
    Quick,
    Explore,
    Map,
    Sketch,
    Test,
}

impl<'de> Deserialize<'de> for ThinkingMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        thinking_mode_from_text(&raw).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unknown thinking mode `{raw}`; expected auto, quick, explore, map, sketch, or test"
            ))
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum ThinkingCost {
    Low,
    Medium,
    High,
    MediumHigh,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ThinkingModeContract {
    mode: ThinkingMode,
    display_name: String,
    internal_method: String,
    compatible_internal_values: Vec<String>,
    purpose: String,
    user_promise: String,
    aliases: Vec<String>,
    estimated_cost: ThinkingCost,
    default_profile: String,
    primary_tools: Vec<String>,
    prompt_packs: Vec<String>,
    resources: Vec<String>,
    required_behavior: Vec<String>,
    safety_rules: Vec<String>,
    output_expectations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ModeSelection {
    user_mode: ThinkingMode,
    internal_method: String,
    mode_rationale: String,
    safety_notes: Vec<String>,
    estimated_cost: ThinkingCost,
    mode_contract: ThinkingModeContract,
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema, PartialEq, Eq)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum ReasoningMode {
    Cot,
    Tot,
    Got,
    Reasonkit,
}

impl<'de> Deserialize<'de> for ReasoningMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        ReasoningMode::from_text(&raw).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unknown reasoning mode `{raw}`; expected cot/quick, tot/explore, got/map/sketch, or reasonkit/test"
            ))
        })
    }
}

impl ReasoningMode {
    fn from_text(raw: &str) -> Option<Self> {
        let key = canonical_token(raw);
        let lower = raw.to_lowercase();
        if key.contains("reasonkit")
            || key == "rk"
            || key == "auto"
            || key == "autopilot"
            || key == "default"
            || key == "balanced"
            || key == "deep"
            || key == "paranoid"
            || key == "test"
            || key.contains("verify")
            || key.contains("audit")
            || key.contains("proof")
            || key.contains("guard")
        {
            Some(Self::Reasonkit)
        } else if key == "cot"
            || key == "quick"
            || key == "sprint"
            || key == "simple"
            || key == "linear"
            || key.contains("firstpass")
            || key.contains("baseline")
            || key.contains("chainofthought")
        {
            Some(Self::Cot)
        } else if key == "tot"
            || key == "explore"
            || key == "branch"
            || key == "diverse"
            || key == "brainstorm"
            || key == "compare"
            || key == "scenario"
            || key == "fork"
            || key.contains("treeofthought")
        {
            Some(Self::Tot)
        } else if key == "got"
            || key == "map"
            || key == "sketch"
            || key == "outline"
            || key == "sot"
            || key == "architect"
            || key == "synthesis"
            || key == "weave"
            || key == "network"
            || key == "merge"
            || key == "system"
            || key.contains("skeleton")
            || key.contains("graphofthought")
            || lower.contains("graph")
        {
            Some(Self::Got)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum ReasoningProfile {
    Quick,
    Balanced,
    Deep,
    Paranoid,
}

impl<'de> Deserialize<'de> for ReasoningProfile {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        ReasoningProfile::from_text(&raw).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unknown reasoning profile `{raw}`; expected quick, balanced, deep, or paranoid"
            ))
        })
    }
}

impl ReasoningProfile {
    fn from_text(raw: &str) -> Option<Self> {
        match canonical_token(raw).as_str() {
            "quick" | "fast" => Some(Self::Quick),
            "balanced" | "balance" | "normal" => Some(Self::Balanced),
            "deep" | "thorough" => Some(Self::Deep),
            "paranoid" | "strict" | "audit" | "auditable" => Some(Self::Paranoid),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct Limits {
    max_depth: i64,
    max_nodes: i64,
    max_branches_per_expand: i64,
    max_verification_questions: i64,
    max_edges: i64,
}

impl Limits {
    fn with_defaults(input: LimitsInput) -> Self {
        Self {
            max_depth: input.max_depth.unwrap_or(6).clamp(1, 32),
            max_nodes: input.max_nodes.unwrap_or(128).clamp(4, 4096),
            max_branches_per_expand: input.max_branches_per_expand.unwrap_or(5).clamp(1, 32),
            max_verification_questions: input.max_verification_questions.unwrap_or(8).clamp(1, 64),
            max_edges: input.max_edges.unwrap_or(2048).clamp(16, 65536),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default)]
#[schemars(inline)]
struct LimitsInput {
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    max_depth: Option<i64>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    max_nodes: Option<i64>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    max_branches_per_expand: Option<i64>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    max_verification_questions: Option<i64>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    max_edges: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct StartDeliberationInput {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    mode: Option<ReasoningMode>,
    goal: String,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_string_vec")]
    constraints: Option<Vec<String>>,
    #[serde(default)]
    profile: Option<ReasoningProfile>,
    #[serde(default)]
    limits: Option<LimitsInput>,
    #[serde(default)]
    verification_policy: Option<VerificationPolicy>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct StartDeliberationResult {
    deliberation_id: String,
    session_id: String,
    mode: ReasoningMode,
    profile: ReasoningProfile,
    limits_applied: Limits,
    status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct SetVerificationPolicyInput {
    deliberation_id: String,
    verification_policy: VerificationPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct SetVerificationPolicyResult {
    deliberation_id: String,
    verification_policy: VerificationPolicy,
    status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ReasoningIntentRouterInput {
    intent: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct SuggestedToolCall {
    tool: String,
    why: String,
    arguments_template: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ReasoningIntentRouterResult {
    intent: String,
    user_mode: ThinkingMode,
    internal_method: String,
    mode_rationale: String,
    safety_notes: Vec<String>,
    estimated_cost: ThinkingCost,
    mode_contract: ThinkingModeContract,
    inferred_modes: Vec<String>,
    prompt_plan: Vec<String>,
    tool_plan: Vec<String>,
    resource_plan: Vec<String>,
    suggested_tool_calls: Vec<SuggestedToolCall>,
    notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ReasoningAutopilotInput {
    intent: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    quick_session_id: Option<String>,
    #[serde(default)]
    goal: Option<String>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_string_vec")]
    constraints: Option<Vec<String>>,
    #[serde(default)]
    profile: Option<ReasoningProfile>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    expand_count: Option<i64>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    beam_width: Option<i64>,
    #[serde(default)]
    policy_override: Option<VerificationPolicy>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ReasoningAutopilotResult {
    intent: String,
    user_mode: ThinkingMode,
    internal_method: String,
    mode_rationale: String,
    safety_notes: Vec<String>,
    estimated_cost: ThinkingCost,
    mode_contract: ThinkingModeContract,
    quick_session_id: String,
    deliberation_id: String,
    routed: ReasoningIntentRouterResult,
    executed_tools: Vec<String>,
    score_summary_count: usize,
    verified_summary: VerificationSummary,
    route_decision: RouteDecision,
    confidence: f64,
    policy_blocked: bool,
    pipeline_route: RouteDecision,
    audit_id: String,
    notes: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ThinkQueryInput {
    query: String,
    #[serde(default)]
    query_embedding: Option<Vec<f32>>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    min_score: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct RunThinkingModeInput {
    intent: String,
    #[serde(default)]
    mode: Option<ThinkingMode>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    goal: Option<String>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_string_vec")]
    constraints: Option<Vec<String>>,
    #[serde(default)]
    profile: Option<ReasoningProfile>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    expand_count: Option<i64>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    beam_width: Option<i64>,
    #[serde(default)]
    claims: Option<Vec<VerifyClaimInput>>,
    #[serde(default)]
    policy_override: Option<VerificationPolicy>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    force: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct QuickModeResult {
    audit_summary: String,
    assumption_count: usize,
    next_evidence_needed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ExploreModeResult {
    branch_node_ids: Vec<String>,
    scored_node_count: usize,
    kept_node_ids: Vec<String>,
    pruned_node_ids: Vec<String>,
    pruning_rationale: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct MapModeResult {
    graph_node_ids: Vec<String>,
    edge_count: usize,
    linked_edge_ids: Vec<String>,
    merge_node_ids: Vec<String>,
    synthesis_node_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct SketchModeResult {
    phase_id: Option<String>,
    suitability: SotSuitabilityReport,
    skeleton_node_ids: Vec<String>,
    elaboration_node_ids: Vec<String>,
    checkpoint_id: Option<String>,
    merge_node_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct TestModeResult {
    claim_status_summary: VerificationSummary,
    evidence_gaps: Vec<String>,
    route_decision: RouteDecision,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct RunThinkingModeResult {
    intent: String,
    user_mode: ThinkingMode,
    executed_mode: ThinkingMode,
    internal_method: String,
    mode_rationale: String,
    safety_notes: Vec<String>,
    estimated_cost: ThinkingCost,
    mode_contract: ThinkingModeContract,
    executed_mode_contract: ThinkingModeContract,
    deliberation_id: String,
    routed: ReasoningIntentRouterResult,
    executed_tools: Vec<String>,
    verified_summary: VerificationSummary,
    route_decision: RouteDecision,
    confidence: f64,
    policy_blocked: bool,
    pipeline_route: RouteDecision,
    audit_id: String,
    quick: Option<QuickModeResult>,
    explore: Option<ExploreModeResult>,
    map: Option<MapModeResult>,
    sketch: Option<SketchModeResult>,
    test: Option<TestModeResult>,
    /// Coaching hint for the host agent (no server-side LLM).
    next_action: NextAction,
    graph_authorship: GraphAuthorshipStats,
    semantic_engine: String,
    failure_pattern_warnings: Vec<String>,
    notes: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct SetReasoningAliasesInput {
    aliases: ReasoningAliases,
    #[serde(default)]
    merge: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct SetReasoningAliasesResult {
    aliases: ReasoningAliases,
    status: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(inline)]
struct ReasoningAliases {
    auto: Vec<String>,
    quick: Vec<String>,
    explore: Vec<String>,
    map: Vec<String>,
    sketch: Vec<String>,
    test: Vec<String>,
    cot: Vec<String>,
    tot: Vec<String>,
    got: Vec<String>,
    verification: Vec<String>,
    governance: Vec<String>,
    auditability: Vec<String>,
    cleanup: Vec<String>,
}

impl<'de> Deserialize<'de> for ReasoningAliases {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        match value {
            Value::String(text) => Ok(reasoning_aliases_from_text(&text)),
            Value::Object(mut obj) => Ok(Self {
                auto: take_string_vec(&mut obj, &["auto", "autopilot", "adaptive"])
                    .unwrap_or_default(),
                quick: take_string_vec(&mut obj, &["quick", "simple", "linear"])
                    .unwrap_or_default(),
                explore: take_string_vec(&mut obj, &["explore", "branch", "branching"])
                    .unwrap_or_default(),
                map: take_string_vec(&mut obj, &["map", "synthesis", "network"])
                    .unwrap_or_default(),
                sketch: take_string_vec(&mut obj, &["sketch", "sot", "skeleton_of_thought"])
                    .unwrap_or_default(),
                test: take_string_vec(&mut obj, &["test", "proof", "guard"]).unwrap_or_default(),
                cot: take_string_vec(&mut obj, &["cot", "chain_of_thought"]).unwrap_or_default(),
                tot: take_string_vec(&mut obj, &["tot", "tree_of_thought"]).unwrap_or_default(),
                got: take_string_vec(&mut obj, &["got", "graph_of_thought"]).unwrap_or_default(),
                verification: take_string_vec(&mut obj, &["verification", "verify"])
                    .unwrap_or_default(),
                governance: take_string_vec(&mut obj, &["governance", "routing", "route"])
                    .unwrap_or_default(),
                auditability: take_string_vec(&mut obj, &["auditability", "audit", "trace"])
                    .unwrap_or_default(),
                cleanup: take_string_vec(&mut obj, &["cleanup", "clear"]).unwrap_or_default(),
            }
            .normalize()),
            _ => Err(serde::de::Error::custom(
                "aliases must be a string or object",
            )),
        }
    }
}

impl Default for ReasoningAliases {
    fn default() -> Self {
        Self {
            auto: vec![
                "auto".to_string(),
                "autopilot".to_string(),
                "guided".to_string(),
                "smart".to_string(),
                "adaptive".to_string(),
                "flow".to_string(),
                "default".to_string(),
                "choose the mode".to_string(),
                "choose for me".to_string(),
            ],
            quick: vec![
                "quick".to_string(),
                "sprint".to_string(),
                "simple".to_string(),
                "linear".to_string(),
                "first pass".to_string(),
                "baseline".to_string(),
                "trace".to_string(),
                "quick reasoning".to_string(),
                "quick think".to_string(),
            ],
            explore: vec![
                "explore".to_string(),
                "branch".to_string(),
                "diverse".to_string(),
                "brainstorm".to_string(),
                "compare".to_string(),
                "scenario".to_string(),
                "fork".to_string(),
                "explore options".to_string(),
                "compare options".to_string(),
                "multiple paths".to_string(),
            ],
            map: vec![
                "map".to_string(),
                "architect".to_string(),
                "synthesis".to_string(),
                "weave".to_string(),
                "network".to_string(),
                "merge".to_string(),
                "system".to_string(),
                "merge paths".to_string(),
                "join branches".to_string(),
                "graph reasoning".to_string(),
            ],
            sketch: vec![
                "sketch".to_string(),
                "outline".to_string(),
                "blueprint".to_string(),
                "scaffold".to_string(),
                "skeleton".to_string(),
                "draft".to_string(),
                "frame".to_string(),
                "skeleton-of-thought".to_string(),
                "outline first".to_string(),
            ],
            test: vec![
                "test".to_string(),
                "verify".to_string(),
                "audit".to_string(),
                "proof".to_string(),
                "guard".to_string(),
                "red team".to_string(),
                "check".to_string(),
                "validation".to_string(),
                "evidence".to_string(),
            ],
            cot: vec![
                "cot".to_string(),
                "chain-of-thought".to_string(),
                "quick reasoning".to_string(),
                "quick think".to_string(),
                "linear reasoning".to_string(),
                "step by step".to_string(),
                "think step-by-step".to_string(),
                "first pass".to_string(),
                "fast pass".to_string(),
            ],
            tot: vec![
                "tot".to_string(),
                "tree-of-thought".to_string(),
                "branch".to_string(),
                "alternatives".to_string(),
                "deeper reasoning".to_string(),
                "explore options".to_string(),
                "compare options".to_string(),
                "multiple paths".to_string(),
                "what are our options".to_string(),
            ],
            got: vec![
                "got".to_string(),
                "graph-of-thought".to_string(),
                "merge paths".to_string(),
                "join branches".to_string(),
                "revisit branches".to_string(),
                "graph reasoning".to_string(),
            ],
            verification: vec![
                "verify".to_string(),
                "verification".to_string(),
                "evidence".to_string(),
                "triangulation".to_string(),
                "claim".to_string(),
                "fact-check".to_string(),
                "validate".to_string(),
                "prove".to_string(),
                "confidence check".to_string(),
                "hallucination".to_string(),
                "source quality".to_string(),
                "cross-check".to_string(),
            ],
            governance: vec![
                "governance".to_string(),
                "risk".to_string(),
                "route decision".to_string(),
                "calibration".to_string(),
                "go/no-go".to_string(),
                "decision gate".to_string(),
                "should we proceed".to_string(),
                "policy gate".to_string(),
            ],
            auditability: vec![
                "audit".to_string(),
                "trace".to_string(),
                "artifact".to_string(),
                "export".to_string(),
                "postmortem".to_string(),
                "explainability".to_string(),
                "show your work".to_string(),
                "prove reasoning".to_string(),
            ],
            cleanup: vec![
                "cleanup".to_string(),
                "clear history".to_string(),
                "reset".to_string(),
                "flush session".to_string(),
                "fresh session".to_string(),
                "start clean".to_string(),
            ],
        }
    }
}

impl ReasoningAliases {
    fn normalize(mut self) -> Self {
        self.auto = normalize_alias_list(self.auto);
        self.quick = normalize_alias_list(self.quick);
        self.explore = normalize_alias_list(self.explore);
        self.map = normalize_alias_list(self.map);
        self.sketch = normalize_alias_list(self.sketch);
        self.test = normalize_alias_list(self.test);
        self.cot = normalize_alias_list(self.cot);
        self.tot = normalize_alias_list(self.tot);
        self.got = normalize_alias_list(self.got);
        self.verification = normalize_alias_list(self.verification);
        self.governance = normalize_alias_list(self.governance);
        self.auditability = normalize_alias_list(self.auditability);
        self.cleanup = normalize_alias_list(self.cleanup);
        self
    }

    fn merge(&mut self, other: ReasoningAliases) {
        extend_unique(&mut self.auto, &other.auto);
        extend_unique(&mut self.quick, &other.quick);
        extend_unique(&mut self.explore, &other.explore);
        extend_unique(&mut self.map, &other.map);
        extend_unique(&mut self.sketch, &other.sketch);
        extend_unique(&mut self.test, &other.test);
        extend_unique(&mut self.cot, &other.cot);
        extend_unique(&mut self.tot, &other.tot);
        extend_unique(&mut self.got, &other.got);
        extend_unique(&mut self.verification, &other.verification);
        extend_unique(&mut self.governance, &other.governance);
        extend_unique(&mut self.auditability, &other.auditability);
        extend_unique(&mut self.cleanup, &other.cleanup);
        *self = self.clone().normalize();
    }
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum ExpandStrategy {
    Diverse,
    LeastToMost,
    Contrarian,
    Direct,
    SkeletonFirst,
}

impl<'de> Deserialize<'de> for ExpandStrategy {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(ExpandStrategy::from_text(&raw))
    }
}

impl ExpandStrategy {
    fn from_text(raw: &str) -> Self {
        let key = canonical_token(raw);
        let lower = raw.to_lowercase();
        if key.contains("skeleton")
            || key == "sot"
            || key.contains("outlinefirst")
            || (lower.contains("outline") && lower.contains("first"))
            || (lower.contains("parallel") && lower.contains("elaboration"))
        {
            Self::SkeletonFirst
        } else if key.contains("leasttomost")
            || key.contains("subproblem")
            || (lower.contains("least") && lower.contains("most"))
        {
            Self::LeastToMost
        } else if key.contains("contrarian")
            || key.contains("challenge")
            || key.contains("adversarial")
            || key.contains("skeptic")
        {
            Self::Contrarian
        } else if key.contains("direct")
            || key.contains("straight")
            || key.contains("continue")
            || key.contains("continuation")
        {
            Self::Direct
        } else {
            Self::Diverse
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ExpandThoughtsInput {
    deliberation_id: String,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_string_vec")]
    from_node_ids: Vec<String>,
    #[serde(default)]
    strategy: Option<ExpandStrategy>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    count: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema, Default)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum SkeletonStyle {
    #[default]
    MultiLens,
    Decomposition,
    HypothesisSet,
    StakeholderViews,
    ImplementationPlan,
}

impl<'de> Deserialize<'de> for SkeletonStyle {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(skeleton_style_from_text(&raw))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema, Default)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum SotSuitabilityPolicy {
    #[default]
    Conservative,
    Balanced,
    Permissive,
}

impl<'de> Deserialize<'de> for SotSuitabilityPolicy {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(match canonical_token(&raw).as_str() {
            "permissive" | "forcefriendly" | "loose" => Self::Permissive,
            "balanced" | "normal" => Self::Balanced,
            _ => Self::Conservative,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum SotSuitabilityDecision {
    Suitable,
    Marginal,
    Unsuitable,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct SotSuitabilityReport {
    decision: SotSuitabilityDecision,
    score: f64,
    positive_signals: Vec<String>,
    negative_signals: Vec<String>,
    #[serde(default)]
    recommended_fallback: Option<String>,
    blocked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema, Default)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum SkeletonElaborationMode {
    PromptPack,
    #[default]
    HeuristicScaffold,
    ModelBacked,
}

impl<'de> Deserialize<'de> for SkeletonElaborationMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        let key = canonical_token(&raw);
        Ok(if key.contains("prompt") {
            Self::PromptPack
        } else if key.contains("model") || key.contains("llm") || key.contains("provider") {
            Self::ModelBacked
        } else {
            Self::HeuristicScaffold
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum SkeletonElaborationStatus {
    PromptPackReady,
    HeuristicNodesCreated,
    ModelBackedUnavailable,
    PartiallyComplete,
    Complete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum SkeletonPhaseState {
    NotStarted,
    SuitabilityBlocked,
    SkeletonsGenerated,
    ElaborationInProgress,
    ElaborationComplete,
    Merged,
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct SkeletonElaborationPrompt {
    skeleton_node_id: String,
    skeleton_label: String,
    prompt: String,
    recommended_tool: String,
    target_tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct SkeletonPhase {
    phase_id: String,
    source_node_id: String,
    state: SkeletonPhaseState,
    style: SkeletonStyle,
    suitability: SotSuitabilityReport,
    skeleton_node_ids: Vec<String>,
    elaboration_node_ids_by_skeleton: HashMap<String, Vec<String>>,
    prompt_pack: Vec<SkeletonElaborationPrompt>,
    score_run_ids: Vec<String>,
    checkpoint_ids: Vec<String>,
    #[serde(default)]
    merge_node_id: Option<String>,
    stale: bool,
    created_at: String,
    updated_at: String,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct StartSkeletonOfThoughtInput {
    deliberation_id: String,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_string")]
    source_node_id: Option<String>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    num_skeletons: Option<i64>,
    #[serde(default)]
    skeleton_style: Option<SkeletonStyle>,
    #[serde(default)]
    suitability_policy: Option<SotSuitabilityPolicy>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    force: Option<bool>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_string_vec")]
    branch_labels: Option<Vec<String>>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    auto_elaborate: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct StartSkeletonOfThoughtResult {
    deliberation_id: String,
    #[serde(default)]
    phase_id: Option<String>,
    source_node_id: String,
    suitability: SotSuitabilityReport,
    skeleton_node_ids: Vec<String>,
    frontier_nodes: Vec<String>,
    next_recommended_tools: Vec<String>,
    #[serde(default)]
    auto_elaboration_status: Option<SkeletonElaborationStatus>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct RunSkeletonElaborationInput {
    deliberation_id: String,
    #[serde(default)]
    phase_id: Option<String>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_string_vec")]
    skeleton_node_ids: Option<Vec<String>>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    elaboration_depth: Option<i64>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    max_parallel: Option<i64>,
    #[serde(default)]
    mode: Option<SkeletonElaborationMode>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    score_after: Option<bool>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    checkpoint_after: Option<bool>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    merge_after: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct RunSkeletonElaborationResult {
    deliberation_id: String,
    phase_id: String,
    mode: SkeletonElaborationMode,
    status: SkeletonElaborationStatus,
    elaboration_node_ids_by_skeleton: HashMap<String, Vec<String>>,
    prompt_pack: Vec<SkeletonElaborationPrompt>,
    scored_node_ids: Vec<String>,
    #[serde(default)]
    checkpoint_id: Option<String>,
    #[serde(default)]
    merge_node_id: Option<String>,
    limitations: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct DeliberationNode {
    node_id: String,
    parent_ids: Vec<String>,
    content: String,
    #[serde(default)]
    branch_id: Option<String>,
    created_at: String,
    #[serde(default)]
    score: Option<f64>,
    tags: Vec<String>,
    provenance: AnalysisMetadata,
    /// Agent-native protocol: thought (default), action, observation, reflection (ReAct).
    #[serde(default)]
    #[schemars(skip)]
    node_type: ThoughtNodeType,
}

impl DeliberationNode {
    #[allow(clippy::too_many_arguments, dead_code)]
    fn thought(
        node_id: String,
        parent_ids: Vec<String>,
        content: String,
        branch_id: Option<String>,
        created_at: String,
        score: Option<f64>,
        tags: Vec<String>,
        provenance: AnalysisMetadata,
    ) -> Self {
        Self {
            node_id,
            parent_ids,
            content,
            branch_id,
            created_at,
            score,
            tags,
            provenance,
            node_type: ThoughtNodeType::default(),
        }
    }
}

fn parse_action_status(raw: &str) -> ActionStatus {
    match raw.to_ascii_lowercase().as_str() {
        "submitted" => ActionStatus::Submitted,
        "complete" | "completed" | "done" => ActionStatus::Complete,
        "failed" | "error" => ActionStatus::Failed,
        _ => ActionStatus::Planned,
    }
}

fn deliberation_node_view(node: &DeliberationNode) -> NodeView {
    NodeView {
        node_id: node.node_id.clone(),
        content: node.content.clone(),
        tags: node.tags.clone(),
        parent_ids: node.parent_ids.clone(),
        score: node.score,
        branch_id: node.branch_id.clone(),
        node_type: node.node_type.clone(),
        agent_authored_provenance: matches!(node.provenance.mode, AnalysisMode::AgentAuthored),
    }
}

fn session_node_views(session: &DeliberationSession) -> HashMap<String, NodeView> {
    session
        .nodes
        .iter()
        .map(|(id, n)| (id.clone(), deliberation_node_view(n)))
        .collect()
}

fn session_authorship(session: &DeliberationSession) -> GraphAuthorshipStats {
    let views = session_node_views(session);
    graph_authorship_stats(&views, &session.frontier)
}

/// Typed directed edges for Graph-of-Thoughts workflows (see `docs/research/SOURCES.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum GraphEdgeKind {
    // ── Existing types ─────────────────────────────────────────
    Supports,
    Conflicts,
    DependsOn,
    Refines,

    // ── New types (T5-5A) ──────────────────────────────────────
    /// Node A makes Node B unnecessary or redundant.
    Subsumes,

    /// Node A is an analogy or structural parallel to Node B.
    AnalogousTo,

    /// Node A directly and fatally contradicts Node B's foundational premise.
    ContradictsFatally,

    /// Node A must be completed before Node B can be pursued (temporal ordering).
    TemporallyPrecedes,

    /// Node B requires Node A to be externally verified/grounded.
    RequiresGrounding,

    /// Node A provides context or background that makes Node B interpretable.
    Contextualizes,

    /// Node A is an instance or specific example of the general claim in Node B.
    Exemplifies,
}

impl<'de> Deserialize<'de> for GraphEdgeKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        let kind = Self::from_text(&raw);
        if canonical_token(&raw).is_empty() {
            Err(serde::de::Error::custom("graph edge kind cannot be empty"))
        } else {
            Ok(kind)
        }
    }
}

impl GraphEdgeKind {
    fn from_text(raw: &str) -> Self {
        match canonical_token(raw).as_str() {
            "conflicts" | "conflict" | "contradicts" | "contradict" => Self::Conflicts,
            "dependson" | "depends" | "dependency" => Self::DependsOn,
            "refines" | "refine" | "refinement" => Self::Refines,
            "subsumes" | "subsume" | "subsumption" => Self::Subsumes,
            "analogousto" | "analogous" | "analogy" => Self::AnalogousTo,
            "contradictsfatally" | "fatally" | "fatal" => Self::ContradictsFatally,
            "temporallyprecedes" | "precedes" | "temporal" | "before" => Self::TemporallyPrecedes,
            "requiresgrounding" | "grounding" | "ground" => Self::RequiresGrounding,
            "contextualizes" | "contextualise" | "context" => Self::Contextualizes,
            "exemplifies" | "exemplify" | "example" | "exemplar" => Self::Exemplifies,
            _ => Self::Supports,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ThoughtEdge {
    edge_id: String,
    from_node_id: String,
    to_node_id: String,
    kind: GraphEdgeKind,
    #[serde(default)]
    note: Option<String>,
    created_at: String,

    // ── New fields (T5-5A) ────────────────────────────────────────
    /// Free-text rationale explaining why this edge exists.
    /// Required for ContradictsFatally and RequiresGrounding.
    #[serde(default)]
    rationale: Option<String>,

    /// For AnalogousTo: how precise is the analogy? [0, 1]
    /// 1.0 = structurally isomorphic; 0.1 = loose metaphor
    #[serde(default)]
    analogy_precision: Option<f64>,

    /// For TemporallyPrecedes: is the ordering hard (cannot proceed without)
    /// or soft (strongly recommended)?
    #[serde(default)]
    temporal_hard: Option<bool>,

    /// Semantic weight for propagation [0, 1] (default: 0.7)
    #[serde(default)]
    weight: Option<f64>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(inline)]
struct ThoughtLinkSpec {
    from_node_id: String,
    to_node_id: String,
    kind: GraphEdgeKind,
    #[serde(default)]
    note: Option<String>,

    // ── New fields (T5-5A) ────────────────────────────────────────
    #[serde(default)]
    rationale: Option<String>,
    #[serde(default)]
    analogy_precision: Option<f64>,
    #[serde(default)]
    temporal_hard: Option<bool>,
    #[serde(default)]
    weight: Option<f64>,
}

impl<'de> Deserialize<'de> for ThoughtLinkSpec {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        match value {
            Value::String(text) => parse_link_spec(&text).map_err(serde::de::Error::custom),
            Value::Object(mut obj) => {
                let from_node_id = take_string(&mut obj, &["from_node_id", "from"])
                    .ok_or_else(|| serde::de::Error::custom("missing from_node_id/from"))?;
                let to_node_id = take_string(&mut obj, &["to_node_id", "to"])
                    .ok_or_else(|| serde::de::Error::custom("missing to_node_id/to"))?;
                let kind = match obj.remove("kind") {
                    Some(value) => {
                        serde_json::from_value(value).map_err(serde::de::Error::custom)?
                    }
                    None => GraphEdgeKind::Supports,
                };
                let note = take_string(&mut obj, &["note"]);
                let rationale = take_string(&mut obj, &["rationale"]);
                let analogy_precision = obj
                    .remove("analogy_precision")
                    .and_then(|v| serde_json::from_value(v).ok());
                let temporal_hard = obj
                    .remove("temporal_hard")
                    .and_then(|v| serde_json::from_value(v).ok());
                let weight = obj
                    .remove("weight")
                    .and_then(|v| serde_json::from_value(v).ok());
                Ok(Self {
                    from_node_id,
                    to_node_id,
                    kind,
                    note,
                    rationale,
                    analogy_precision,
                    temporal_hard,
                    weight,
                })
            }
            _ => Err(serde::de::Error::custom("link must be a string or object")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct LinkThoughtsInput {
    deliberation_id: String,
    links: Vec<ThoughtLinkSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct LinkThoughtsResult {
    deliberation_id: String,
    created_edges: Vec<ThoughtEdge>,
    skipped_duplicates: usize,
    cycle_rejections: usize,
    rejections: Vec<MutationRejection>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct MutationRejection {
    from_node_id: String,
    to_node_id: String,
    kind: GraphEdgeKind,
    reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct MergeThoughtBranchesInput {
    deliberation_id: String,
    #[serde(deserialize_with = "deserialize_string_vec")]
    source_node_ids: Vec<String>,
    #[serde(default)]
    synthesis_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct MergeThoughtBranchesResult {
    deliberation_id: String,
    merged_node_id: String,
    frontier_nodes: Vec<String>,
    supporting_edges: Vec<ThoughtEdge>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct DistillThoughtClusterInput {
    deliberation_id: String,
    #[serde(deserialize_with = "deserialize_string_vec")]
    source_node_ids: Vec<String>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    max_bullets: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct DistillThoughtClusterResult {
    deliberation_id: String,
    distilled_node_id: String,
    frontier_nodes: Vec<String>,
    dependency_edges: Vec<ThoughtEdge>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct RefineThoughtsInput {
    deliberation_id: String,
    #[serde(alias = "node_id")]
    source_node_id: String,
    #[serde(default)]
    critique: Option<String>,
    #[serde(default)]
    verification_failure: Option<String>,
    #[serde(default)]
    refined_content: Option<String>,
    #[serde(default)]
    branch_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct RefineThoughtsResult {
    deliberation_id: String,
    refined_node_id: String,
    frontier_nodes: Vec<String>,
    refinement_edge: ThoughtEdge,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct AddThoughtNodeInput {
    deliberation_id: String,
    content: String,
    #[serde(default)]
    parent_node_id: Option<String>,
    #[serde(default)]
    edge_kind: Option<GraphEdgeKind>,
    #[serde(default)]
    edge_note: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    branch_id: Option<String>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    add_to_frontier: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct AddThoughtNodeResult {
    deliberation_id: String,
    node_id: String,
    parent_node_id: Option<String>,
    edge_created: Option<ThoughtEdge>,
    frontier_nodes: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct RecordReasoningActionInput {
    deliberation_id: String,
    tool_name: String,
    #[serde(default)]
    parameters: Option<Value>,
    #[serde(default)]
    parent_node_id: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    branch_id: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    add_to_frontier: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct RecordReasoningActionResult {
    deliberation_id: String,
    action_node_id: String,
    frontier_nodes: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct RecordReasoningObservationInput {
    deliberation_id: String,
    action_node_id: String,
    #[serde(default)]
    result: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct RecordReasoningObservationResult {
    deliberation_id: String,
    observation_node_id: String,
    action_node_id: String,
    result: Value,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct MctsSelectPathInput {
    deliberation_id: String,
    #[serde(default)]
    root_node_ids: Option<Vec<String>>,
    #[serde(default)]
    iterations: Option<u32>,
    #[serde(default)]
    exploration_constant: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct MctsSelectPathResult {
    deliberation_id: String,
    recommended_path: Vec<String>,
    path_score: f64,
    iterations_run: usize,
    exploration_constant: f64,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct QueryFailureMemoryInput {
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct QueryFailureMemoryResult {
    patterns: Vec<FailureModeRecord>,
    coaching: Vec<String>,
    semantic_engine: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct GetReasoningCoachingInput {
    deliberation_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct GetReasoningCoachingResult {
    deliberation_id: String,
    next_action: NextAction,
    authorship: GraphAuthorshipStats,
    failure_pattern_warnings: Vec<String>,
    semantic_engine: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ApplyAlgorithmTemplateResult {
    deliberation_id: String,
    template_type: String,
    generated_node_ids: Vec<String>,
    frontier_nodes: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum AssumptionStatus {
    Proposed,
    Verified,
    Falsified,
    Unresolved,
}

impl<'de> Deserialize<'de> for AssumptionStatus {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(assumption_status_from_text(&raw))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum AssumptionCriticality {
    Low,
    Medium,
    High,
    Critical,
}

impl<'de> Deserialize<'de> for AssumptionCriticality {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(match canonical_token(&raw).as_str() {
            "critical" | "blocker" | "blocking" | "must" => Self::Critical,
            "high" | "major" | "important" => Self::High,
            "low" | "minor" | "optional" => Self::Low,
            _ => Self::Medium,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct AssumptionRecord {
    assumption_id: String,
    text: String,
    #[serde(default)]
    confidence: Option<f64>,
    criticality: AssumptionCriticality,
    status: AssumptionStatus,
    verifiable: bool,
    depends_on: Vec<String>,
    invalidates: Vec<String>,
    source_node_ids: Vec<String>,
    evidence: Vec<EvidenceItem>,
    created_at: String,
    updated_at: String,
    #[serde(default)]
    notes: Option<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct RecordAssumptionInput {
    deliberation_id: String,
    #[serde(alias = "assumption")]
    text: String,
    #[serde(default)]
    source_node_ids: Vec<String>,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    criticality: Option<AssumptionCriticality>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    critical: Option<bool>,
    #[serde(default)]
    status: Option<AssumptionStatus>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    verifiable: Option<bool>,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    invalidates: Vec<String>,
    #[serde(default)]
    evidence: Vec<EvidenceItem>,
    #[serde(default)]
    notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct RecordAssumptionResult {
    deliberation_id: String,
    assumption: AssumptionRecord,
    blocking_assumption_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct SetAssumptionStatusInput {
    deliberation_id: String,
    assumption_id: String,
    status: AssumptionStatus,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    evidence: Option<Vec<EvidenceItem>>,
    #[serde(default)]
    notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct SetAssumptionStatusResult {
    deliberation_id: String,
    assumption: AssumptionRecord,
    blocking_assumption_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ReplayReasoningSessionInput {
    deliberation_id: String,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    include_nodes: Option<bool>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    include_assumptions: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ReplayStep {
    sequence: usize,
    item_type: String,
    item_id: String,
    summary: String,
    parent_ids: Vec<String>,
    edge_kinds: Vec<String>,
    status: String,
    created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ReplayReasoningSessionResult {
    deliberation_id: String,
    steps: Vec<ReplayStep>,
    node_count: usize,
    assumption_count: usize,
    verification_count: usize,
    convergence_recommendation: String,
    blocking_assumption_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum ConvergenceStrategy {
    Conservative,
    Balanced,
    Fast,
}

impl<'de> Deserialize<'de> for ConvergenceStrategy {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(match canonical_token(&raw).as_str() {
            "conservative" | "strict" | "paranoid" => Self::Conservative,
            "fast" | "quick" | "light" => Self::Fast,
            _ => Self::Balanced,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ConvergeReasoningInput {
    deliberation_id: String,
    #[serde(default)]
    strategy: Option<ConvergenceStrategy>,
    #[serde(default)]
    require_verified_assumptions: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ConvergeReasoningResult {
    deliberation_id: String,
    ready: bool,
    route_decision: RouteDecision,
    blocking_gaps: Vec<String>,
    recommended_next_tools: Vec<String>,
    summary_node_id: Option<String>,
    frontier_nodes: Vec<String>,
    quality_score: f64,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum ReasoningPattern {
    Socratic,
    ScientificMethod,
    SystemsMap,
    MentalModel,
    Debugging,
    Optimization,
    Dialectical,
    CodeReasoning,
}

impl<'de> Deserialize<'de> for ReasoningPattern {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        let key = canonical_token(&raw);
        Ok(
            if key.contains("scientific") || key.contains("experiment") {
                Self::ScientificMethod
            } else if key.contains("system") || key.contains("map") || key.contains("feedback") {
                Self::SystemsMap
            } else if key.contains("mental") || key.contains("model") {
                Self::MentalModel
            } else if key.contains("debug") || key.contains("bug") {
                Self::Debugging
            } else if key.contains("optim") || key.contains("tradeoff") {
                Self::Optimization
            } else if key.contains("dialect") || key.contains("thesis") {
                Self::Dialectical
            } else if key.contains("code") || key.contains("program") || key.contains("software") {
                Self::CodeReasoning
            } else {
                Self::Socratic
            },
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ApplyReasoningPatternInput {
    deliberation_id: String,
    pattern: ReasoningPattern,
    #[serde(default)]
    focus: Option<String>,
    #[serde(default)]
    source_node_ids: Vec<String>,
    #[serde(default)]
    create_nodes: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ApplyReasoningPatternResult {
    deliberation_id: String,
    pattern: ReasoningPattern,
    focus: String,
    generated_prompts: Vec<String>,
    created_node_ids: Vec<String>,
    recommended_tools: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ExpandThoughtsResult {
    deliberation_id: String,
    created_nodes: Vec<DeliberationNode>,
    frontier_nodes: Vec<String>,
    expansion_summary: String,
    expansion_contract: Vec<agent_protocol::ExpansionContractItem>,
    agent_authoring_required: bool,
    scaffold_warnings: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(inline)]
struct ScoreWeights {
    correctness_proxy: f64,
    evidence_quality: f64,
    risk: f64,
    cost: f64,
    novelty: f64,
}

impl<'de> Deserialize<'de> for ScoreWeights {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        match value {
            Value::String(text) => Ok(score_weights_from_text(&text)),
            Value::Object(mut obj) => Ok(Self {
                correctness_proxy: take_f64(
                    &mut obj,
                    &[
                        "correctness_proxy",
                        "correctness",
                        "specificity",
                        "actionability",
                    ],
                )
                .unwrap_or_else(|| Self::default().correctness_proxy),
                evidence_quality: take_f64(
                    &mut obj,
                    &["evidence_quality", "evidence", "verification"],
                )
                .unwrap_or_else(|| Self::default().evidence_quality),
                risk: take_f64(&mut obj, &["risk", "safety"])
                    .unwrap_or_else(|| Self::default().risk),
                cost: take_f64(&mut obj, &["cost", "effort"])
                    .unwrap_or_else(|| Self::default().cost),
                novelty: take_f64(&mut obj, &["novelty", "diversity"])
                    .unwrap_or_else(|| Self::default().novelty),
            }),
            _ => Err(serde::de::Error::custom(
                "score weights must be a string or object",
            )),
        }
    }
}

impl Default for ScoreWeights {
    fn default() -> Self {
        Self {
            correctness_proxy: 0.30,
            evidence_quality: 0.25,
            risk: 0.20,
            cost: 0.10,
            novelty: 0.15,
        }
    }
}

impl ScoreWeights {
    fn normalize(self) -> Self {
        let sum =
            self.correctness_proxy + self.evidence_quality + self.risk + self.cost + self.novelty;
        if sum <= 0.0 {
            return Self::default();
        }
        Self {
            correctness_proxy: self.correctness_proxy / sum,
            evidence_quality: self.evidence_quality / sum,
            risk: self.risk / sum,
            cost: self.cost / sum,
            novelty: self.novelty / sum,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ScoreThoughtsInput {
    deliberation_id: String,
    #[serde(deserialize_with = "deserialize_string_vec")]
    node_ids: Vec<String>,
    #[serde(default)]
    weights: Option<ScoreWeights>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct NodeScore {
    node_id: String,
    total: f64,
    correctness_proxy: f64,
    evidence_quality: f64,
    risk: f64,
    cost: f64,
    novelty: f64,
    rationale_tags: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ScoreThoughtsResult {
    deliberation_id: String,
    scores: Vec<NodeScore>,
    ranked_node_ids: Vec<String>,
    analysis: AnalysisMetadata,
}

/// Public-facing weight representation with user-readable field names.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ScoreWeightsPublic {
    correctness_proxy: f64,
    evidence_quality: f64,
    /// Certainty weight (internally stored as `risk` — inverted in composite formula)
    certainty: f64,
    /// Conciseness weight (internally stored as `cost` — inverted in composite formula)
    conciseness: f64,
    novelty: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct SetScoringRubricInput {
    deliberation_id: String,
    /// Weight for lexical coherence with parent/goal. Default: 0.30
    #[serde(default)]
    correctness_proxy_weight: Option<f64>,
    /// Weight for evidence signal density. Default: 0.25
    #[serde(default)]
    evidence_quality_weight: Option<f64>,
    /// Weight for certainty/confidence (inverted internally). Default: 0.20
    #[serde(default)]
    certainty_weight: Option<f64>,
    /// Weight for conciseness (inverted internally). Default: 0.10
    #[serde(default)]
    conciseness_weight: Option<f64>,
    /// Weight for semantic novelty vs. peers. Default: 0.15
    #[serde(default)]
    novelty_weight: Option<f64>,
    /// Preset profile: "balanced" | "creative" | "analytical" | "decision" | "research"
    #[serde(default)]
    preset: Option<String>,
    /// Pass true to clear session rubric and revert to global defaults.
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    reset: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct SetScoringRubricResult {
    deliberation_id: String,
    /// Effective weights now active for this session (after normalization).
    effective_weights: ScoreWeightsPublic,
    /// Preset profile applied, if any.
    preset_applied: Option<String>,
    /// True if the rubric was reset to global defaults.
    reset: bool,
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum PruneStrategy {
    Beam,
    Threshold,
    Hybrid,
}

impl<'de> Deserialize<'de> for PruneStrategy {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        match canonical_token(&raw).as_str() {
            "beam" | "beamsearch" => Ok(Self::Beam),
            "threshold" | "cutoff" => Ok(Self::Threshold),
            "hybrid" | "mixed" => Ok(Self::Hybrid),
            _ => Ok(Self::Hybrid),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct PruneThoughtsInput {
    deliberation_id: String,
    #[serde(default)]
    strategy: Option<PruneStrategy>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_i64")]
    beam_width: Option<i64>,
    #[serde(default)]
    diversity_floor: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct PruneThoughtsResult {
    deliberation_id: String,
    kept_node_ids: Vec<String>,
    pruned_node_ids: Vec<String>,
    prune_report: String,
    analysis: AnalysisMetadata,
}

// ── T3-3A: Metacognition Output Types ────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum BiasType {
    AnchoringBias,
    ConfirmationBias,
    AvailabilityHeuristic,
    BandwagonEffect,
    PrematureClosure,
    FalseDichotomy,
    OverconfidenceBias,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum BiasSeverity {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum ActionPriority {
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum QualityTier {
    Excellent,
    Good,
    Adequate,
    Poor,
    Inadequate,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct CognitiveBiasFlag {
    bias_type: BiasType,
    severity: BiasSeverity,
    evidence: String,
    affected_nodes: Vec<String>,
    suggested_remedy: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct BlindSpot {
    description: String,
    suggested_exploration: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct RecommendedAction {
    action: String,
    tool_suggestion: String,
    priority: ActionPriority,
    reasoning: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct BranchSizeEntry {
    branch_id: String,
    node_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ReasoningQualityReport {
    report_id: String,
    deliberation_id: String,
    generated_at: String,
    total_nodes: usize,
    frontier_nodes: usize,
    max_depth: usize,
    avg_branching_factor: f64,
    coverage_score: f64,
    semantic_diversity_score: f64,
    unique_branch_count: usize,
    branch_size_distribution: Vec<BranchSizeEntry>,
    tag_diversity_score: f64,
    total_verifications: usize,
    verified_count: usize,
    verification_ratio: f64,
    unverified_high_score_nodes: Vec<String>,
    avg_node_score: f64,
    score_variance: f64,
    low_quality_fraction: f64,
    total_assumptions: usize,
    risky_assumption_ids: Vec<String>,
    falsified_assumption_ids: Vec<String>,
    cognitive_bias_flags: Vec<CognitiveBiasFlag>,
    blind_spots: Vec<BlindSpot>,
    recommended_actions: Vec<RecommendedAction>,
    overall_quality_score: f64,
    quality_tier: QualityTier,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct EvaluateReasoningQualityInput {
    deliberation_id: String,
    #[serde(default)]
    include_recommendations: Option<bool>,
    /// "basic" (anchoring + confirmation) or "full" (all 7 detectors, default)
    #[serde(default)]
    bias_detection_level: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct QualityCheckpoint {
    checkpoint_id: String,
    label: String,
    created_at: String,
    quality_score: f64,
    quality_tier: QualityTier,
    route_decision: RouteDecision,
    blocking_gaps: Vec<String>,
    recommended_tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct RunReasoningCheckpointInput {
    deliberation_id: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_f64")]
    fail_threshold: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct RunReasoningCheckpointResult {
    deliberation_id: String,
    checkpoint: QualityCheckpoint,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct PlanToolSequenceInput {
    #[serde(default)]
    deliberation_id: Option<String>,
    objective: String,
    #[serde(default)]
    stage: Option<String>,
    #[serde(default)]
    #[schemars(with = "Option<Vec<String>>")]
    available_tools: Option<Vec<ToolReference>>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    include_argument_templates: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ToolPlanStep {
    step: usize,
    tool: String,
    why: String,
    preconditions: Vec<String>,
    expected_evidence: Vec<String>,
    #[serde(default)]
    arguments_template: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct PlanToolSequenceResult {
    objective: String,
    stage: String,
    steps: Vec<ToolPlanStep>,
    omitted_unavailable_tools: Vec<String>,
    fallback_tools: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum MemorySinkKind {
    LocalJson,
    Recall,
    MemoryMcp,
    VectorStore,
}

impl<'de> Deserialize<'de> for MemorySinkKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(match canonical_token(&raw).as_str() {
            "recall" => Self::Recall,
            "memorymcp" | "mcp" | "memory" => Self::MemoryMcp,
            "vectorstore" | "vector" | "embedding" => Self::VectorStore,
            _ => Self::LocalJson,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ExportMemorySnapshotInput {
    deliberation_id: String,
    #[serde(default)]
    sink: Option<MemorySinkKind>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    include_raw_thoughts: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ExportMemorySnapshotResult {
    deliberation_id: String,
    sink: MemorySinkKind,
    status: String,
    payload: Value,
    limitations: Vec<String>,
    analysis: AnalysisMetadata,
}

// ── T3-3A: Metacognition types end ───────────────────────────────────────────

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum VerificationMethod {
    Cove,
    Triangulation,
    Hybrid,
}

impl<'de> Deserialize<'de> for VerificationMethod {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        let key = canonical_token(&raw);
        if key.contains("cove") || key.contains("chainofverification") {
            Ok(Self::Cove)
        } else if key.contains("triangulation") || key.contains("triangulate") {
            Ok(Self::Triangulation)
        } else {
            Ok(Self::Hybrid)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct VerifyThoughtsInput {
    deliberation_id: String,
    #[serde(deserialize_with = "deserialize_string_vec")]
    node_ids: Vec<String>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_string_vec")]
    critical_claims: Vec<String>,
    #[serde(default)]
    claims: Option<Vec<VerifyClaimInput>>,
    #[serde(default)]
    method: Option<VerificationMethod>,
    #[serde(default)]
    policy_override: Option<VerificationPolicy>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(inline)]
struct VerificationPolicy {
    min_independent_groups: i64,
    allow_tier3_for_independence: bool,
    require_tier1_unambiguous_for_critical: bool,
    fail_closed_on_critical_unresolved: bool,
}

impl<'de> Deserialize<'de> for VerificationPolicy {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        match value {
            Value::String(text) => Ok(verification_policy_from_text(&text)),
            Value::Object(mut obj) => Ok(Self {
                min_independent_groups: take_i64(
                    &mut obj,
                    &["min_independent_groups", "min_sources", "sources"],
                )
                .unwrap_or_else(|| Self::default().min_independent_groups),
                allow_tier3_for_independence: take_bool(
                    &mut obj,
                    &["allow_tier3_for_independence", "allow_tier3"],
                )
                .unwrap_or_else(|| Self::default().allow_tier3_for_independence),
                require_tier1_unambiguous_for_critical: take_bool(
                    &mut obj,
                    &[
                        "require_tier1_unambiguous_for_critical",
                        "require_tier1",
                        "tier1_for_critical",
                    ],
                )
                .unwrap_or_else(|| Self::default().require_tier1_unambiguous_for_critical),
                fail_closed_on_critical_unresolved: take_bool(
                    &mut obj,
                    &[
                        "fail_closed_on_critical_unresolved",
                        "fail_closed",
                        "block_unresolved_critical",
                    ],
                )
                .unwrap_or_else(|| Self::default().fail_closed_on_critical_unresolved),
            }
            .normalize()),
            _ => Err(serde::de::Error::custom(
                "verification policy must be a string or object",
            )),
        }
    }
}

impl Default for VerificationPolicy {
    fn default() -> Self {
        Self {
            min_independent_groups: 3,
            allow_tier3_for_independence: false,
            require_tier1_unambiguous_for_critical: true,
            fail_closed_on_critical_unresolved: true,
        }
    }
}

impl VerificationPolicy {
    fn normalize(self) -> Self {
        Self {
            min_independent_groups: self.min_independent_groups.clamp(1, 8),
            allow_tier3_for_independence: self.allow_tier3_for_independence,
            require_tier1_unambiguous_for_critical: self.require_tier1_unambiguous_for_critical,
            fail_closed_on_critical_unresolved: self.fail_closed_on_critical_unresolved,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum EvidenceTier {
    Tier1,
    Tier2,
    Tier3,
}

impl<'de> Deserialize<'de> for EvidenceTier {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        match canonical_token(&raw).as_str() {
            "tier1" | "t1" | "primary" | "official" => Ok(Self::Tier1),
            "tier2" | "t2" | "secondary" => Ok(Self::Tier2),
            "tier3" | "t3" | "heuristic" | "internalheuristic" => Ok(Self::Tier3),
            _ => Err(serde::de::Error::custom(format!(
                "unknown evidence tier `{raw}`"
            ))),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(inline)]
struct EvidenceItem {
    source: String,
    tier: EvidenceTier,
    independence_group: String,
    supports: bool,
    contradictory: bool,
    unambiguous: bool,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(inline)]
struct VerifyClaimInput {
    text: String,
    #[serde(default)]
    critical: bool,
    #[serde(default)]
    evidence: Vec<EvidenceItem>,
}

impl<'de> Deserialize<'de> for VerifyClaimInput {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        match value {
            Value::String(text) => Ok(Self {
                text,
                critical: false,
                evidence: Vec::new(),
            }),
            Value::Object(mut obj) => {
                let text = take_string(&mut obj, &["text", "claim"])
                    .ok_or_else(|| serde::de::Error::custom("missing claim text"))?;
                let critical = take_bool(&mut obj, &["critical"]).unwrap_or(false);
                let evidence = match obj.remove("evidence") {
                    Some(Value::Array(items)) => items
                        .into_iter()
                        .map(serde_json::from_value)
                        .collect::<Result<Vec<EvidenceItem>, _>>()
                        .map_err(serde::de::Error::custom)?,
                    Some(Value::Null) | None => Vec::new(),
                    Some(_) => {
                        return Err(serde::de::Error::custom(
                            "claim evidence must be an array when provided",
                        ));
                    }
                };
                Ok(Self {
                    text,
                    critical,
                    evidence,
                })
            }
            _ => Err(serde::de::Error::custom("claim must be a string or object")),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum VerificationStatus {
    Verified,
    SourceConflict,
    DataDeficit,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct VerificationEntry {
    claim: String,
    critical: bool,
    status: VerificationStatus,
    evidence: Vec<EvidenceItem>,
    notes: String,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct VerificationSummary {
    verified: usize,
    source_conflict: usize,
    data_deficit: usize,
}

impl VerificationSummary {
    fn from_entries(entries: &[VerificationEntry]) -> Self {
        let mut out = Self {
            verified: 0,
            source_conflict: 0,
            data_deficit: 0,
        };
        for entry in entries {
            match entry.status {
                VerificationStatus::Verified => out.verified += 1,
                VerificationStatus::SourceConflict => out.source_conflict += 1,
                VerificationStatus::DataDeficit => out.data_deficit += 1,
            }
        }
        out
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct VerifyThoughtsResult {
    deliberation_id: String,
    verification_matrix: Vec<VerificationEntry>,
    claim_status_summary: VerificationSummary,
    revisions: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "snake_case")]
enum ConsensusMethod {
    SelfConsistency,
    WeightedVote,
    VerifierWeighted,
}

impl<'de> Deserialize<'de> for ConsensusMethod {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        let key = canonical_token(&raw);
        if key.contains("weightedvote") || key == "vote" {
            Ok(Self::WeightedVote)
        } else if key.contains("verifierweighted") || key.contains("evidenceweighted") {
            Ok(Self::VerifierWeighted)
        } else {
            Ok(Self::SelfConsistency)
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum RouteDecision {
    Proceed,
    ProceedWithCaveats,
    GatherMoreEvidence,
    DeferToHuman,
    RejectCurrentPlan,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ConsensusAnswerInput {
    deliberation_id: String,
    #[serde(default)]
    method: Option<ConsensusMethod>,
    #[serde(default)]
    policy_override: Option<VerificationPolicy>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ConsensusAnswerResult {
    deliberation_id: String,
    final_answer: String,
    confidence: f64,
    semantic_confidence: Option<f64>,
    confidence_basis: String,
    route_decision: RouteDecision,
    disagreement_report: String,
    policy_blocked: bool,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct RunReasonKitPipelineInput {
    deliberation_id: String,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_string_vec")]
    stages: Option<Vec<String>>,
    #[serde(default)]
    profile: Option<ReasoningProfile>,
    #[serde(default)]
    policy_override: Option<VerificationPolicy>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct StageFinding {
    stage: String,
    finding: String,
    confidence: f64,
    confidence_basis: String,
    #[serde(default)]
    structured: Value,
    #[serde(default)]
    gate_passed: bool,
    #[serde(default)]
    gate_blockers: Vec<String>,
    #[serde(default)]
    agent_tasks: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct RunReasonKitPipelineResult {
    deliberation_id: String,
    stage_findings: Vec<StageFinding>,
    route_decision: RouteDecision,
    confidence_rationale: String,
    evidence_gaps: Vec<String>,
    analysis: AnalysisMetadata,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(inline)]
#[serde(rename_all = "lowercase")]
enum AuditFormat {
    #[default]
    Json,
    Markdown,
}

impl AuditFormat {
    fn content_type(self) -> &'static str {
        match self {
            Self::Json => "application/json",
            Self::Markdown => "text/markdown; charset=utf-8",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ExportReasoningAuditInput {
    deliberation_id: String,
    #[serde(default)]
    format: AuditFormat,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    include_raw_thoughts: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct ReadReasoningResourceInput {
    uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct WebResearchFetchInput {
    url: String,
    #[serde(default)]
    selector: Option<String>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    include_links: Option<bool>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    include_metadata: Option<bool>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    use_cache: Option<bool>,
    #[serde(default)]
    cache_ttl_secs: Option<u64>,
    #[serde(default)]
    max_content_chars: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct WebResearchFetchResult {
    base_url: String,
    payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct WebResearchSourceInput {
    url: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    snippet: Option<String>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    supports_claim: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct WebResearchTriangulateInput {
    query: String,
    #[serde(default)]
    urls: Vec<String>,
    #[serde(default)]
    sources: Vec<WebResearchSourceInput>,
    #[serde(default)]
    preset: Option<String>,
    #[serde(default)]
    min_sources: Option<usize>,
    #[serde(default)]
    max_sources: Option<usize>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    fetch_missing: Option<bool>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    include_snippets: Option<bool>,
    #[serde(default)]
    max_snippet_length: Option<usize>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    require_https: Option<bool>,
    #[serde(default)]
    min_agreement_ratio: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct WebResearchTriangulateResult {
    base_url: String,
    payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct WebResearchTaskResult {
    base_url: String,
    payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct WebResearchTaskStatusInput {
    task_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(transform = vertex_compat_schema)]
struct WebResearchVerifyInput {
    deliberation_id: String,
    node_ids: Vec<String>,
    query: String,
    #[serde(default)]
    urls: Vec<String>,
    #[serde(default)]
    preset: Option<String>,
    #[serde(default)]
    min_sources: Option<usize>,
    #[serde(default)]
    max_sources: Option<usize>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_opt_bool")]
    critical: Option<bool>,
    #[serde(default)]
    policy_override: Option<VerificationPolicy>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct WebResearchVerifyResult {
    base_url: String,
    triangulation: Value,
    verification: VerifyThoughtsResult,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ExportReasoningAuditResult {
    deliberation_id: String,
    audit_id: String,
    payload: Value,
    format: AuditFormat,
    content_type: String,
    artifact: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct ErrorEnvelope {
    error: String,
    code: String,
    retryable: bool,
    details: Vec<String>,
}

impl ErrorEnvelope {
    fn new(code: &str, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            error: message.into(),
            code: code.to_string(),
            retryable,
            details: Vec::new(),
        }
    }

    fn store_unavailable(store_name: &str) -> Self {
        Self::new(
            "store_unavailable",
            format!("{store_name} store lock is unavailable; retry the tool call"),
            true,
        )
    }

    fn from_store_error(message: String) -> Self {
        let code = if message.contains("unknown deliberation")
            || message.contains("unknown node")
            || message.contains("unknown source")
            || message.contains("unknown parent")
        {
            "not_found"
        } else if message.contains("cycle") {
            "cycle_rejected"
        } else if message.contains("max_nodes") || message.contains("max_edges") {
            "limit_reached"
        } else if message.contains("requires") || message.contains("invalid") {
            "invalid_input"
        } else {
            "tool_error"
        };
        Self::new(code, message, false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DeliberationSession {
    deliberation_id: String,
    session_id: String,
    mode: ReasoningMode,
    profile: ReasoningProfile,
    goal: String,
    constraints: Vec<String>,
    limits: Limits,
    verification_policy: VerificationPolicy,
    nodes: HashMap<String, DeliberationNode>,
    children_by_parent: HashMap<String, Vec<String>>,
    branch_index: HashMap<String, Vec<String>>,
    frontier: Vec<String>,
    verification_matrix: Vec<VerificationEntry>,
    stage_findings: Vec<StageFinding>,
    route_decision: Option<RouteDecision>,
    edges: Vec<ThoughtEdge>,
    strict_adjacency: HashMap<String, Vec<String>>,
    analysis_runs: Vec<AnalysisMetadata>,
    /// Per-session scoring weights. None → global defaults. Backward-compat: old JSON omits field → None.
    #[serde(default)]
    session_weights: Option<ScoreWeights>,
    /// Explicit premises tracked independently from generated thoughts.
    #[serde(default)]
    assumptions: HashMap<String, AssumptionRecord>,
    /// Reverse index from node id to assumption ids.
    #[serde(default)]
    assumptions_by_node: HashMap<String, Vec<String>>,
    /// Persisted quality/convergence gates.
    #[serde(default)]
    checkpoints: Vec<QualityCheckpoint>,
    /// Skeleton-of-Thought phase records. Default keeps older persisted sessions compatible.
    #[serde(default)]
    skeleton_phases: HashMap<String, SkeletonPhase>,
}

impl DeliberationSession {
    fn insert_node(&mut self, node: DeliberationNode) {
        for parent in &node.parent_ids {
            self.children_by_parent
                .entry(parent.clone())
                .or_default()
                .push(node.node_id.clone());
        }
        if let Some(branch_id) = &node.branch_id {
            self.branch_index
                .entry(branch_id.clone())
                .or_default()
                .push(node.node_id.clone());
        }
        self.nodes.insert(node.node_id.clone(), node);
    }

    fn insert_edge(&mut self, edge: ThoughtEdge) {
        if matches!(edge.kind, GraphEdgeKind::DependsOn | GraphEdgeKind::Refines) {
            self.strict_adjacency
                .entry(edge.from_node_id.clone())
                .or_default()
                .push(edge.to_node_id.clone());
        }
        self.edges.push(edge);
    }

    fn strict_path_exists(&self, start: &str, goal: &str) -> bool {
        path_exists_in_adj(&self.strict_adjacency, start, goal)
    }

    fn would_create_strict_cycle(&self, from: &str, to: &str) -> bool {
        from == to || self.strict_path_exists(to, from)
    }

    fn record_analysis(&mut self, analysis: AnalysisMetadata) {
        self.analysis_runs.push(analysis);
    }

    fn graph_depth(&self) -> usize {
        let mut memo = HashMap::new();
        self.nodes
            .keys()
            .map(|node_id| self.node_depth(node_id, &mut memo, &mut HashSet::new()))
            .max()
            .unwrap_or(0)
    }

    fn node_depth(
        &self,
        node_id: &str,
        memo: &mut HashMap<String, usize>,
        visiting: &mut HashSet<String>,
    ) -> usize {
        if let Some(depth) = memo.get(node_id) {
            return *depth;
        }
        if !visiting.insert(node_id.to_string()) {
            return 0;
        }
        let depth = self.nodes.get(node_id).map_or(0, |node| {
            let parent_depth = node
                .parent_ids
                .iter()
                .map(|parent| self.node_depth(parent, memo, visiting))
                .max()
                .unwrap_or(0);
            parent_depth + 1
        });
        visiting.remove(node_id);
        memo.insert(node_id.to_string(), depth);
        depth
    }
}

#[cfg(test)]
fn depend_refine_adjacency(edges: &[ThoughtEdge]) -> HashMap<String, Vec<String>> {
    let mut m: HashMap<String, Vec<String>> = HashMap::new();
    for e in edges {
        if matches!(e.kind, GraphEdgeKind::DependsOn | GraphEdgeKind::Refines) {
            m.entry(e.from_node_id.clone())
                .or_default()
                .push(e.to_node_id.clone());
        }
    }
    m
}

fn path_exists_in_adj(adj: &HashMap<String, Vec<String>>, start: &str, goal: &str) -> bool {
    let mut q = VecDeque::new();
    let mut seen = HashSet::new();
    q.push_back(start.to_string());
    seen.insert(start.to_string());
    while let Some(u) = q.pop_front() {
        if u == goal {
            return true;
        }
        if let Some(nbrs) = adj.get(&u) {
            for v in nbrs {
                if seen.insert(v.clone()) {
                    q.push_back(v.clone());
                }
            }
        }
    }
    false
}

#[cfg(test)]
/// `from --depends_on/refines--> to` must not introduce a cycle in the strict subgraph.
fn would_create_depend_cycle(existing: &[ThoughtEdge], from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    let mut adj = depend_refine_adjacency(existing);
    adj.entry(from.to_string())
        .or_default()
        .push(to.to_string());
    path_exists_in_adj(&adj, to, from)
}

fn reasoning_resource_uris() -> Vec<&'static str> {
    vec![
        "reasoning://thinking-modes",
        "reasoning://session/{id}/graph",
        "reasoning://session/{id}/frontier",
        "reasoning://session/{id}/assumptions",
        "reasoning://session/{id}/verification-matrix",
        "reasoning://session/{id}/checkpoints",
        "reasoning://session/{id}/skeleton-phases",
        "reasoning://session/{id}/skeleton-phase/{phase_id}",
        "reasoning://session/{id}/route-decision",
        "reasoning://config/aliases",
        "reasoning://config/providers",
        "reasoning://config/tool-packs",
        "reasoning://config/web-research",
        "reasoning://config/transports",
        "reasoning://workflows/feature-triage",
        "reasoning://patterns",
        "reasoning://memory/sinks",
        "reasoning://telemetry/summary",
        "reasoning://schemas/{name}",
    ]
}

fn native_reasoning_resources() -> Vec<Resource> {
    [
        (
            "reasoning://thinking-modes",
            "thinking-modes",
            "Thinking Modes",
            "Mode catalog for Auto, Quick, Explore, Map, Sketch, and Test.",
        ),
        (
            "reasoning://config/aliases",
            "reasoning-aliases",
            "Reasoning Aliases",
            "Current user-facing aliases used by intent routing.",
        ),
        (
            "reasoning://config/providers",
            "provider-capabilities",
            "Provider Capabilities",
            "Configured analysis provider boundaries and limitations.",
        ),
        (
            "reasoning://config/tool-packs",
            "tool-packs",
            "Tool Packs",
            "Active progressive tool surface and exact core, standard, and full memberships.",
        ),
        (
            "reasoning://config/web-research",
            "web-research-config",
            "Web Research Configuration",
            "Configured reasonkit-web endpoint, timeout, and research API contract.",
        ),
        (
            "reasoning://config/transports",
            "transport-capabilities",
            "Transport Capabilities",
            "Supported MCP transport and protocol capabilities.",
        ),
        (
            "reasoning://workflows/feature-triage",
            "feature-triage-workflow",
            "Feature Triage Workflow",
            "How agents should combine host filesystem reads with Auto and Map mode for TODO feature evaluation.",
        ),
        (
            "reasoning://patterns",
            "reasoning-patterns",
            "Reasoning Patterns",
            "Built-in structured reasoning patterns and recommended usage.",
        ),
        (
            "reasoning://memory/sinks",
            "memory-sinks",
            "Memory Sinks",
            "Available memory export boundaries and unsupported sinks.",
        ),
        (
            "reasoning://telemetry/summary",
            "telemetry-summary",
            "Telemetry Summary",
            "In-process counters and latency summaries.",
        ),
    ]
    .into_iter()
    .map(|(uri, name, title, description)| {
        Resource::new(uri, name)
            .with_title(title)
            .with_description(description)
            .with_mime_type("application/json")
    })
    .collect()
}

fn native_reasoning_resource_templates() -> Vec<ResourceTemplate> {
    [
        (
            "reasoning://session/{id}/graph",
            "session-graph",
            "Session Graph",
            "Nodes, edges, and graph indexes for one deliberation session.",
        ),
        (
            "reasoning://session/{id}/frontier",
            "session-frontier",
            "Session Frontier",
            "Current frontier node ids for one deliberation session.",
        ),
        (
            "reasoning://session/{id}/assumptions",
            "session-assumptions",
            "Session Assumptions",
            "Assumption ledger and unresolved blockers for one session.",
        ),
        (
            "reasoning://session/{id}/verification-matrix",
            "session-verification-matrix",
            "Verification Matrix",
            "Claim status matrix for one deliberation session.",
        ),
        (
            "reasoning://session/{id}/checkpoints",
            "session-checkpoints",
            "Session Checkpoints",
            "Quality and route gates recorded for one session.",
        ),
        (
            "reasoning://session/{id}/skeleton-phases",
            "session-skeleton-phases",
            "Skeleton Phases",
            "Skeleton-of-Thought phases recorded for one session.",
        ),
        (
            "reasoning://session/{id}/skeleton-phase/{phase_id}",
            "session-skeleton-phase",
            "Skeleton Phase",
            "One Skeleton-of-Thought phase by id.",
        ),
        (
            "reasoning://session/{id}/route-decision",
            "session-route-decision",
            "Route Decision",
            "Latest route decision and analysis runs for one session.",
        ),
        (
            "reasoning://schemas/{name}",
            "schema",
            "Schema Stub",
            "Named schema metadata exposed by this server.",
        ),
    ]
    .into_iter()
    .map(|(uri_template, name, title, description)| {
        ResourceTemplate::new(uri_template, name)
            .with_title(title)
            .with_description(description)
            .with_mime_type("application/json")
    })
    .collect()
}

fn read_reasoning_resource_payload(
    store: &DeliberationStore,
    uri: &str,
    tool_pack: ToolPack,
) -> Result<Value, String> {
    if uri == "reasoning://thinking-modes" {
        return Ok(thinking_modes_resource(&store.aliases, tool_pack));
    }

    if uri == "reasoning://config/tool-packs" {
        return Ok(tool_pack_resource(tool_pack));
    }

    if uri == "reasoning://config/aliases" {
        return Ok(json!({
            "aliases": store.aliases,
        }));
    }

    if uri == "reasoning://config/web-research" {
        return Ok(json!({
            "base_url": ThinkServer::web_research_base_url(),
            "timeout_secs": ThinkServer::web_research_timeout_secs(),
            "token_configured": std::env::var("REASONKIT_WEB_BEARER_TOKEN")
                .map(|token| !token.trim().is_empty())
                .unwrap_or(false),
            "endpoints": [
                "/api/v1/research/fetch",
                "/api/v1/research/triangulate",
                "/api/v1/research/cache"
            ]
        }));
    }

    if uri == "reasoning://workflows/feature-triage" {
        return Ok(feature_triage_workflow_resource());
    }

    if let Some(schema_name) = uri.strip_prefix("reasoning://schemas/") {
        return Ok(json!({
            "schema": schema_name,
            "version": 1,
        }));
    }

    if let Some(rem) = uri.strip_prefix("reasoning://session/") {
        let mut parts = rem.splitn(2, '/');
        let session_id = parts
            .next()
            .ok_or_else(|| "invalid resource URI".to_string())?;
        let kind = parts
            .next()
            .ok_or_else(|| "invalid resource URI".to_string())?;
        let session = store
            .deliberations
            .get(session_id)
            .ok_or_else(|| "unknown deliberation/session id".to_string())?;

        let payload = match kind {
            "graph" => {
                let authorship = session_authorship(session);
                let nodes_enriched: HashMap<String, Value> = session
                    .nodes
                    .iter()
                    .map(|(id, n)| {
                        let role = if is_agent_authored(&deliberation_node_view(n)) {
                            "agent_authored"
                        } else if is_scaffold_node(&deliberation_node_view(n)) {
                            "scaffold"
                        } else {
                            "system"
                        };
                        (
                            id.clone(),
                            json!({
                                "node": n,
                                "authorship_role": role,
                            }),
                        )
                    })
                    .collect();
                json!({
                    "deliberation_id": session.deliberation_id,
                    "authorship": authorship,
                    "nodes": nodes_enriched,
                    "edges": session.edges,
                    "indexes": {
                        "children_by_parent": session.children_by_parent,
                        "branch_index": session.branch_index,
                        "strict_adjacency": session.strict_adjacency,
                    },
                    "edge_kinds": [
                        "supports",
                        "conflicts",
                        "depends_on",
                        "refines",
                        "subsumes",
                        "analogous_to",
                        "contradicts_fatally",
                        "temporally_precedes",
                        "requires_grounding",
                        "contextualizes",
                        "exemplifies"
                    ],
                })
            }
            "frontier" => json!({
                "deliberation_id": session.deliberation_id,
                "frontier": session.frontier,
            }),
            "verification-matrix" => json!({
                "deliberation_id": session.deliberation_id,
                "verification_matrix": session.verification_matrix,
            }),
            "assumptions" => json!({
                "deliberation_id": session.deliberation_id,
                "assumptions": session.assumptions,
                "assumptions_by_node": session.assumptions_by_node,
                "blocking_assumption_ids": blocking_assumption_ids(session),
            }),
            "checkpoints" => json!({
                "deliberation_id": session.deliberation_id,
                "checkpoints": session.checkpoints,
            }),
            "skeleton-phases" => json!({
                "deliberation_id": session.deliberation_id,
                "phase_count": session.skeleton_phases.len(),
                "phase_ids": sorted_skeleton_phase_ids(session),
                "skeleton_phases": session.skeleton_phases,
            }),
            kind if kind.starts_with("skeleton-phase/") => {
                let phase_id = kind
                    .strip_prefix("skeleton-phase/")
                    .ok_or_else(|| "invalid skeleton phase URI".to_string())?;
                let phase = session
                    .skeleton_phases
                    .get(phase_id)
                    .ok_or_else(|| format!("unknown SoT phase_id: {phase_id}"))?;
                json!({
                    "deliberation_id": session.deliberation_id,
                    "phase_id": phase_id,
                    "phase": phase,
                })
            }
            "route-decision" => json!({
                "deliberation_id": session.deliberation_id,
                "route_decision": session.route_decision,
                "analysis_runs": session.analysis_runs,
            }),
            _ => return Err("unknown resource kind".to_string()),
        };
        return Ok(payload);
    }

    Err("unsupported resource URI".to_string())
}

#[cfg(test)]
mod input_compatibility_tests {
    use super::*;

    #[test]
    fn observed_mcp_inputs_deserialize_from_natural_strings() {
        let start: StartDeliberationInput = serde_json::from_value(json!({
            "goal": "Fix brittle MCP inputs",
            "mode": "ReasonKit",
            "profile": "PARANOID",
            "verification_policy": "fail_closed_on_critical_unresolved; require explicit evidence/provenance for critical claims"
        }))
        .expect("start input should accept case-insensitive mode and string policy");
        assert!(matches!(start.mode, Some(ReasoningMode::Reasonkit)));
        assert!(matches!(start.profile, Some(ReasoningProfile::Paranoid)));
        assert!(
            start
                .verification_policy
                .expect("policy")
                .fail_closed_on_critical_unresolved
        );

        let start_with_json_string_constraints: StartDeliberationInput = serde_json::from_value(json!({
            "goal": "Fix transcript compatibility",
            "mode": "reasonkit",
            "constraints": "[\"Must preserve cryptographic invariants\", \"No centralized coordinator\"]",
            "limits": {
                "max_depth": "8",
                "max_nodes": "64",
                "max_branches_per_expand": "4",
                "max_verification_questions": "12"
            }
        }))
        .expect("start input should accept JSON-stringified constraints and numeric-string limits");
        assert_eq!(
            start_with_json_string_constraints
                .constraints
                .expect("constraints")
                .len(),
            2
        );
        assert_eq!(
            start_with_json_string_constraints
                .limits
                .expect("limits")
                .max_depth,
            Some(8)
        );

        let start_with_profile_value_in_mode: StartDeliberationInput =
            serde_json::from_value(json!({
                "goal": "Caller confused mode and profile",
                "mode": "balanced",
                "profile": "deep"
            }))
            .expect("start input should not fail when profile-like value is placed in mode");
        assert!(matches!(
            start_with_profile_value_in_mode.mode,
            Some(ReasoningMode::Reasonkit)
        ));

        let autopilot: ReasoningAutopilotInput = serde_json::from_value(json!({
            "intent": "Use Auto to select a reasoning route",
            "mode": "Map",
            "constraints": "- preserve invariants\n- mark data deficits",
            "expand_count": "4",
            "beam_width": "2"
        }))
        .expect("autopilot should accept mode hints, bullet constraints, and numeric-string knobs");
        assert_eq!(autopilot.mode.as_deref(), Some("Map"));
        assert_eq!(autopilot.constraints.expect("constraints").len(), 2);
        assert_eq!(autopilot.expand_count, Some(4));
        assert_eq!(autopilot.beam_width, Some(2));

        let thought: ThoughtInput = serde_json::from_value(json!({
            "session_id": "compat",
            "thought": "Need to inspect the server boundary.",
            "thought_number": "1",
            "total_thoughts": "3",
            "next_thought_needed": "true",
            "available_tools": ["start_deliberation", "expand_thoughts"],
            "recommended_tools": ["start_deliberation"]
        }))
        .expect("recommended_tools should accept string shorthand");
        assert_eq!(
            thought.recommended_tools.expect("recommendations")[0].tool_name,
            "start_deliberation"
        );

        let expand: ExpandThoughtsInput = serde_json::from_value(json!({
            "deliberation_id": "delib-test",
            "from_node_ids": [1],
            "strategy": "Generate diverse hypotheses for schema, verification, and audit issues",
            "count": "5"
        }))
        .expect("expand strategy should accept natural language");
        assert!(matches!(expand.strategy, Some(ExpandStrategy::Diverse)));
        assert_eq!(expand.from_node_ids, vec!["1".to_string()]);
        assert_eq!(expand.count, Some(5));

        let history: GetHistoryInput = serde_json::from_value(json!({
            "session_id": "default",
            "limit": "20"
        }))
        .expect("history limit should accept numeric strings");
        assert_eq!(history.limit, Some(20));

        let pipeline: RunReasonKitPipelineInput = serde_json::from_value(json!({
            "deliberation_id": "delib-test",
            "stages": "[\"sequential-thinking\", \"verification\"]"
        }))
        .expect("pipeline stages should accept JSON-stringified arrays");
        assert_eq!(pipeline.stages.expect("stages").len(), 2);

        let audit: ExportReasoningAuditInput = serde_json::from_value(json!({
            "deliberation_id": "delib-test",
            "include_raw_thoughts": "true"
        }))
        .expect("audit export should accept boolean-like strings");
        assert_eq!(audit.include_raw_thoughts, Some(true));
        assert_eq!(audit.format, AuditFormat::Json);

        let sot_elaboration: RunSkeletonElaborationInput = serde_json::from_value(json!({
            "deliberation_id": "delib-test",
            "skeleton_node_ids": "frontier",
            "elaboration_depth": "2",
            "max_parallel": "4",
            "score_after": "true",
            "checkpoint_after": "true",
            "merge_after": "false"
        }))
        .expect("SoT elaboration should accept friendly refs and string knobs");
        assert_eq!(
            sot_elaboration.skeleton_node_ids.expect("skeleton refs"),
            vec!["frontier".to_string()]
        );
        assert_eq!(sot_elaboration.elaboration_depth, Some(2));
        assert_eq!(sot_elaboration.max_parallel, Some(4));
        assert_eq!(sot_elaboration.score_after, Some(true));

        let run_mode: RunThinkingModeInput = serde_json::from_value(json!({
            "intent": "Use Sketch mode for an outline-first architecture pass",
            "mode": "Sketch",
            "constraints": "[\"preserve invariants\", \"return route decision\"]",
            "expand_count": "4",
            "beam_width": "2",
            "force": "true"
        }))
        .expect("run_thinking_mode should accept transcript-style stringified arguments");
        assert!(matches!(run_mode.mode, Some(ThinkingMode::Sketch)));
        assert_eq!(run_mode.constraints.expect("constraints").len(), 2);
        assert_eq!(run_mode.force, Some(true));

        let skeleton_expand: ExpandThoughtsInput = serde_json::from_value(json!({
            "deliberation_id": "delib-test",
            "from_node_ids": ["node-root"],
            "strategy": "outline first with skeleton-of-thought parallel branches",
            "count": 4
        }))
        .expect("skeleton strategy should accept natural language");
        assert!(matches!(
            skeleton_expand.strategy,
            Some(ExpandStrategy::SkeletonFirst)
        ));

        let score: ScoreThoughtsInput = serde_json::from_value(json!({
            "deliberation_id": "delib-test",
            "node_ids": ["node-a"],
            "weights": "favor specificity, actionable diagnosis, evidence grounding, implementation relevance, diversity"
        }))
        .expect("score weights should accept natural language");
        let weights = score.weights.expect("weights");
        assert!(weights.evidence_quality > ScoreWeights::default().evidence_quality);
        assert!(weights.correctness_proxy > ScoreWeights::default().correctness_proxy);

        let verify: VerifyThoughtsInput = serde_json::from_value(json!({
            "deliberation_id": "delib-test",
            "node_ids": ["node-a"],
            "method": "Triangulation",
            "critical_claims": [
                "consensus_answer should not present high-confidence guidance when critical claims remain unverified"
            ],
            "claims": [
                "Observed expand_thoughts output appends placeholder alternatives",
                {
                    "claim": "Structured claims still work",
                    "critical": true,
                    "evidence": [{
                        "source": "unit-test",
                        "tier": "Tier1",
                        "independence_group": "tests",
                        "supports": true,
                        "contradictory": false,
                        "unambiguous": true
                    }]
                }
            ],
            "policy_override": "relaxed"
        }))
        .expect("verify input should accept string claims, case-insensitive method, and string policy");
        assert!(matches!(
            verify.method,
            Some(VerificationMethod::Triangulation)
        ));
        assert_eq!(verify.claims.expect("claims").len(), 2);
        assert!(
            verify
                .policy_override
                .expect("policy")
                .allow_tier3_for_independence
        );

        let aliases: SetReasoningAliasesInput = serde_json::from_value(json!({
            "aliases": "verification: evidence check, source check; governance: route gate",
            "merge": true
        }))
        .expect("reasoning aliases should accept natural-language shorthand");
        assert!(
            aliases
                .aliases
                .verification
                .iter()
                .any(|alias| alias == "evidence check")
        );

        let mode_aliases = [
            ("quick", ReasoningMode::Cot),
            ("Explore", ReasoningMode::Tot),
            ("map", ReasoningMode::Got),
            ("Sketch", ReasoningMode::Got),
            ("test", ReasoningMode::Reasonkit),
        ];
        for (mode, expected) in mode_aliases {
            let input: StartDeliberationInput = serde_json::from_value(json!({
                "goal": "mode alias compatibility",
                "mode": mode
            }))
            .expect("thinking mode aliases should deserialize");
            assert!(matches!(input.mode, Some(actual) if actual == expected));
        }

        let routed = route_intent(
            "Use Auto to explore options, map dependencies, sketch the rollout, and test the evidence.",
            &ReasoningAliases::default(),
        );
        assert!(matches!(routed.user_mode, ThinkingMode::Auto));
        assert_eq!(routed.internal_method, "hybrid_router_adaptive_selector");
        assert!(matches!(routed.estimated_cost, ThinkingCost::Medium));
        assert!(
            routed
                .safety_notes
                .iter()
                .any(|note| note.contains("heuristic"))
        );
        assert!(routed.inferred_modes.iter().any(|mode| mode == "auto"));
        assert!(routed.inferred_modes.iter().any(|mode| mode == "explore"));
        assert!(routed.inferred_modes.iter().any(|mode| mode == "map"));
        assert!(routed.inferred_modes.iter().any(|mode| mode == "sketch"));
        assert!(routed.inferred_modes.iter().any(|mode| mode == "test"));
        assert!(
            routed
                .tool_plan
                .iter()
                .any(|tool| tool == "reasoning_autopilot")
        );
        assert!(
            routed
                .resource_plan
                .iter()
                .any(|resource| resource == "reasoning://thinking-modes")
        );

        let feature_triage = route_intent(
            "Use Auto first and then Map mode for @reasonkit-think/features/todo to find highest feasibility and potential impact.",
            &ReasoningAliases::default(),
        );
        assert!(
            feature_triage
                .resource_plan
                .iter()
                .any(|resource| resource == "reasoning://workflows/feature-triage")
        );
        assert!(
            feature_triage
                .prompt_plan
                .iter()
                .any(|prompt| prompt == "feature-triage-workflow")
        );
        assert!(
            feature_triage
                .notes
                .iter()
                .any(|note| note.contains("cannot inspect @paths"))
        );

        let mode_catalog = read_reasoning_resource_payload(
            &DeliberationStore::new(64),
            "reasoning://thinking-modes",
            ToolPack::Full,
        )
        .expect("thinking modes resource");
        assert_eq!(mode_catalog["default_mode"], json!("auto"));
        assert_eq!(mode_catalog["modes"].as_array().expect("modes").len(), 6);

        let feature_workflow = read_reasoning_resource_payload(
            &DeliberationStore::new(64),
            "reasoning://workflows/feature-triage",
            ToolPack::Full,
        )
        .expect("feature triage resource");
        assert_eq!(
            feature_workflow["critical_boundary"],
            json!(
                "ReasonKit Think does not read local files, directories, URLs, or @mentions. The calling AI agent must gather source material with host filesystem/search tools first, then pass extracted facts into ReasonKit."
            )
        );

        let links: LinkThoughtsInput = serde_json::from_value(json!({
            "deliberation_id": "delib-test",
            "links": [
                "node-a -> node-b : depends_on #[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]schema output depends on serde shape",
                "node-b supports node-c"
            ]
        }))
        .expect("thought links should accept string shorthand");
        assert!(matches!(links.links[0].kind, GraphEdgeKind::DependsOn));
        assert!(matches!(links.links[1].kind, GraphEdgeKind::Supports));

        let refine: RefineThoughtsInput = serde_json::from_value(json!({
            "deliberation_id": "delib-test",
            "node_id": "node-a",
            "verification_failure": "claim lacked independent evidence",
            "refined_content": "Corrected content"
        }))
        .expect("refine input should accept node_id alias and verification failure");
        assert_eq!(refine.source_node_id, "node-a");
        assert_eq!(
            refine.verification_failure.as_deref(),
            Some("claim lacked independent evidence")
        );

        let default_claims = default_autopilot_claims("rank TODO features");
        assert!(default_claims.iter().all(|claim| claim.evidence.is_empty()));
    }

    #[test]
    fn empty_expand_sources_use_current_frontier_and_create_distinct_branches() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("compat-flow".to_string()),
            mode: Some(ReasoningMode::Reasonkit),
            goal: "Fix reasonkit-think MCP parameter compatibility".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Paranoid),
            limits: None,
            verification_policy: None,
        });

        let expanded = store
            .expand(ExpandThoughtsInput {
                deliberation_id: started.deliberation_id,
                from_node_ids: Vec::new(),
                strategy: Some(ExpandStrategy::from_text(
                    "Generate diverse hypotheses for implementation fixes",
                )),
                count: Some(3),
            })
            .expect("frontier fallback should expand");

        assert_eq!(expanded.created_nodes.len(), 3);
        let contents = expanded
            .created_nodes
            .iter()
            .map(|n| n.content.as_str())
            .collect::<HashSet<_>>();
        assert_eq!(contents.len(), 3);
        assert!(
            expanded
                .created_nodes
                .iter()
                .all(|n| !n.content.contains("alternative path"))
        );
    }

    #[test]
    fn friendly_node_references_resolve_for_graph_tools() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("friendly-node-refs".to_string()),
            mode: Some(ReasoningMode::Tot),
            goal: "Make common node references usable".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: None,
        });

        let expanded = store
            .expand(ExpandThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                from_node_ids: vec!["1".to_string()],
                strategy: Some(ExpandStrategy::Diverse),
                count: Some(2),
            })
            .expect("1-based creation-order node ref should expand");
        assert_eq!(expanded.created_nodes.len(), 2);

        let scored = store
            .score(ScoreThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                node_ids: vec!["frontier".to_string()],
                weights: None,
            })
            .expect("frontier ref should score");
        assert!(scored.scores.len() >= 2);

        let verified = store
            .verify(VerifyThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                node_ids: vec!["root".to_string()],
                critical_claims: vec!["Root claim needs evidence".to_string()],
                claims: None,
                method: None,
                policy_override: None,
            })
            .expect("root ref should verify");
        assert_eq!(verified.claim_status_summary.data_deficit, 1);

        let graph_history = store
            .get_deliberation_history(GetHistoryInput {
                session_id: None,
                deliberation_id: Some(started.deliberation_id.clone()),
                branch_id: None,
                limit: Some(20),
            })
            .expect("deliberation_id should return graph history");
        assert_eq!(
            graph_history.deliberation_id,
            Some(started.deliberation_id.clone())
        );
        assert!(graph_history.node_count.unwrap_or_default() >= 3);
        assert!(
            graph_history
                .guidance
                .unwrap_or_default()
                .iter()
                .any(|line| line.contains("deliberation graph history"))
        );

        let merged = store
            .merge_thought_branches(MergeThoughtBranchesInput {
                deliberation_id: started.deliberation_id,
                source_node_ids: vec!["root".to_string(), "frontier".to_string()],
                synthesis_hint: Some("friendly ref smoke".to_string()),
            })
            .expect("root/frontier refs should merge");
        assert!(!merged.merged_node_id.is_empty());
    }

    #[test]
    fn consensus_method_schema_is_vertex_friendly() {
        let schema = schema_value::<ConsensusAnswerInput>();
        let method = property_schema(&schema, "method");

        assert_eq!(method.get("type").and_then(Value::as_str), Some("string"));
        assert_eq!(method.get("nullable").and_then(Value::as_bool), Some(true));
        assert!(method.get("anyOf").is_none());
        assert!(method.get("$ref").is_none());
        assert!(
            method
                .get("enum")
                .and_then(Value::as_array)
                .is_some_and(|variants| variants.contains(&json!("verifier_weighted")))
        );
    }

    #[test]
    fn server_info_identifies_reasonkit_not_sdk_crate() {
        let info = ThinkServer::new(64).get_info();

        assert_eq!(info.server_info.name, env!("CARGO_PKG_NAME"));
        assert_eq!(info.server_info.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(
            info.server_info.title.as_deref(),
            Some("ReasonKit Think MCP")
        );
    }

    #[test]
    fn tool_input_schemas_do_not_publish_nullable_anyof_wrappers() {
        assert_vertex_nullable_shape::<ThoughtInput>("ThoughtInput");
        assert_vertex_nullable_shape::<GetHistoryInput>("GetHistoryInput");
        assert_vertex_nullable_shape::<ClearHistoryInput>("ClearHistoryInput");
        assert_vertex_nullable_shape::<GuidancePromptInput>("GuidancePromptInput");
        assert_vertex_nullable_shape::<ApplyAlgorithmTemplateInput>("ApplyAlgorithmTemplateInput");
        assert_vertex_nullable_shape::<StartDeliberationInput>("StartDeliberationInput");
        assert_vertex_nullable_shape::<SetVerificationPolicyInput>("SetVerificationPolicyInput");
        assert_vertex_nullable_shape::<ReasoningIntentRouterInput>("ReasoningIntentRouterInput");
        assert_vertex_nullable_shape::<ReasoningAutopilotInput>("ReasoningAutopilotInput");
        assert_vertex_nullable_shape::<SetReasoningAliasesInput>("SetReasoningAliasesInput");
        assert_vertex_nullable_shape::<ExpandThoughtsInput>("ExpandThoughtsInput");
        assert_vertex_nullable_shape::<StartSkeletonOfThoughtInput>("StartSkeletonOfThoughtInput");
        assert_vertex_nullable_shape::<RunSkeletonElaborationInput>("RunSkeletonElaborationInput");
        assert_vertex_nullable_shape::<LinkThoughtsInput>("LinkThoughtsInput");
        assert_vertex_nullable_shape::<MergeThoughtBranchesInput>("MergeThoughtBranchesInput");
        assert_vertex_nullable_shape::<DistillThoughtClusterInput>("DistillThoughtClusterInput");
        assert_vertex_nullable_shape::<RefineThoughtsInput>("RefineThoughtsInput");
        assert_vertex_nullable_shape::<AddThoughtNodeInput>("AddThoughtNodeInput");
        assert_vertex_nullable_shape::<RecordAssumptionInput>("RecordAssumptionInput");
        assert_vertex_nullable_shape::<SetAssumptionStatusInput>("SetAssumptionStatusInput");
        assert_vertex_nullable_shape::<ReplayReasoningSessionInput>("ReplayReasoningSessionInput");
        assert_vertex_nullable_shape::<ConvergeReasoningInput>("ConvergeReasoningInput");
        assert_vertex_nullable_shape::<ApplyReasoningPatternInput>("ApplyReasoningPatternInput");
        assert_vertex_nullable_shape::<ScoreThoughtsInput>("ScoreThoughtsInput");
        assert_vertex_nullable_shape::<SetScoringRubricInput>("SetScoringRubricInput");
        assert_vertex_nullable_shape::<PruneThoughtsInput>("PruneThoughtsInput");
        assert_vertex_nullable_shape::<EvaluateReasoningQualityInput>(
            "EvaluateReasoningQualityInput",
        );
        assert_vertex_nullable_shape::<VerifyThoughtsInput>("VerifyThoughtsInput");
        assert_vertex_nullable_shape::<ConsensusAnswerInput>("ConsensusAnswerInput");
        assert_vertex_nullable_shape::<RunReasonKitPipelineInput>("RunReasonKitPipelineInput");
        assert_vertex_nullable_shape::<RunReasoningCheckpointInput>("RunReasoningCheckpointInput");
        assert_vertex_nullable_shape::<PlanToolSequenceInput>("PlanToolSequenceInput");
        assert_vertex_nullable_shape::<ExportMemorySnapshotInput>("ExportMemorySnapshotInput");
        assert_vertex_nullable_shape::<ExportReasoningAuditInput>("ExportReasoningAuditInput");
        assert_vertex_nullable_shape::<ReadReasoningResourceInput>("ReadReasoningResourceInput");
    }

    fn schema_value<T: JsonSchema>() -> Value {
        serde_json::to_value(schemars::schema_for!(T)).expect("schema should serialize")
    }

    fn property_schema<'a>(schema: &'a Value, property: &str) -> &'a Value {
        schema
            .get("properties")
            .and_then(Value::as_object)
            .and_then(|properties| properties.get(property))
            .unwrap_or_else(|| panic!("missing property schema `{property}`"))
    }

    fn assert_vertex_nullable_shape<T: JsonSchema>(name: &str) {
        let schema = schema_value::<T>();
        assert_no_nullable_anyof(&schema, name);
        assert_no_nullable_type_arrays(&schema, name);
        assert_schema_types_present(&schema, name);
    }

    fn assert_no_nullable_anyof(value: &Value, path: &str) {
        match value {
            Value::Object(obj) => {
                if let Some(Value::Array(any_of)) = obj.get("anyOf") {
                    assert!(
                        !any_of.iter().any(is_null_schema_value),
                        "{path} publishes nullable anyOf wrapper: {value}"
                    );
                }
                for (key, child) in obj {
                    assert_no_nullable_anyof(child, &format!("{path}.{key}"));
                }
            }
            Value::Array(items) => {
                for (idx, child) in items.iter().enumerate() {
                    assert_no_nullable_anyof(child, &format!("{path}[{idx}]"));
                }
            }
            _ => {}
        }
    }

    fn assert_no_nullable_type_arrays(value: &Value, path: &str) {
        match value {
            Value::Object(obj) => {
                if let Some(Value::Array(types)) = obj.get("type") {
                    assert!(
                        !types.iter().any(|ty| ty == "null"),
                        "{path} publishes null inside type array: {value}"
                    );
                }
                for (key, child) in obj {
                    assert_no_nullable_type_arrays(child, &format!("{path}.{key}"));
                }
            }
            Value::Array(items) => {
                for (idx, child) in items.iter().enumerate() {
                    assert_no_nullable_type_arrays(child, &format!("{path}[{idx}]"));
                }
            }
            _ => {}
        }
    }

    fn assert_schema_types_present(value: &Value, path: &str) {
        match value {
            Value::Object(obj) => {
                let requires_type = [
                    "properties",
                    "additionalProperties",
                    "items",
                    "anyOf",
                    "oneOf",
                    "allOf",
                    "enum",
                    "const",
                ]
                .iter()
                .any(|key| obj.contains_key(*key));
                assert!(
                    !requires_type || obj.contains_key("type") || obj.contains_key("$ref"),
                    "{path} publishes a schema node without `type`: {value}"
                );
                for (key, child) in obj {
                    assert_schema_types_present(child, &format!("{path}.{key}"));
                }
            }
            Value::Array(items) => {
                for (idx, child) in items.iter().enumerate() {
                    assert_schema_types_present(child, &format!("{path}[{idx}]"));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod architecture_contract_tests {
    use super::*;
    use std::panic::AssertUnwindSafe;

    fn qualifying_tier1_evidence(source: &str) -> EvidenceItem {
        EvidenceItem {
            source: source.to_string(),
            tier: EvidenceTier::Tier1,
            independence_group: source.to_string(),
            supports: true,
            contradictory: false,
            unambiguous: true,
        }
    }

    fn seeded_audit_store() -> (DeliberationStore, String) {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("audit-session".to_string()),
            mode: Some(ReasoningMode::Reasonkit),
            goal: "Review | release\nwithout <unsafe> claims".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Paranoid),
            limits: None,
            verification_policy: None,
        });
        let analysis = AnalysisMetadata {
            mode: AnalysisMode::Heuristic,
            method: "audit_fixture".to_string(),
            provider: Some("reasonkit-think/heuristic".to_string()),
            model: None,
            generated_at: "2026-08-23T00:00:00Z".to_string(),
            source_node_ids: Vec::new(),
            limitations: heuristic_limitations(),
        };
        let session = store
            .deliberations
            .get_mut(&started.deliberation_id)
            .expect("audit fixture session");
        session.route_decision = Some(RouteDecision::GatherMoreEvidence);
        session.verification_matrix = vec![
            VerificationEntry {
                claim: "Zeta claim".to_string(),
                critical: false,
                status: VerificationStatus::DataDeficit,
                evidence: vec![EvidenceItem {
                    source: "z-source".to_string(),
                    tier: EvidenceTier::Tier2,
                    independence_group: "z".to_string(),
                    supports: true,
                    contradictory: false,
                    unambiguous: false,
                }],
                notes: "needs another source".to_string(),
                analysis: analysis.clone(),
            },
            VerificationEntry {
                claim: "Alpha | claim\nnext <tag>".to_string(),
                critical: true,
                status: VerificationStatus::Verified,
                evidence: vec![
                    qualifying_tier1_evidence("z-source"),
                    qualifying_tier1_evidence("a|source"),
                ],
                notes: "verified".to_string(),
                analysis: analysis.clone(),
            },
        ];
        for (id, text, status, criticality) in [
            (
                "assumption-z",
                "Zeta assumption",
                AssumptionStatus::Proposed,
                AssumptionCriticality::Low,
            ),
            (
                "assumption-a",
                "Alpha | assumption\nwith <tag>",
                AssumptionStatus::Unresolved,
                AssumptionCriticality::Critical,
            ),
        ] {
            session.assumptions.insert(
                id.to_string(),
                AssumptionRecord {
                    assumption_id: id.to_string(),
                    text: text.to_string(),
                    confidence: None,
                    criticality,
                    status,
                    verifiable: true,
                    depends_on: Vec::new(),
                    invalidates: Vec::new(),
                    source_node_ids: Vec::new(),
                    evidence: Vec::new(),
                    created_at: "2026-08-23T00:00:00Z".to_string(),
                    updated_at: "2026-08-23T00:00:00Z".to_string(),
                    notes: None,
                    analysis: analysis.clone(),
                },
            );
        }
        session.checkpoints = vec![
            QualityCheckpoint {
                checkpoint_id: "checkpoint-z".to_string(),
                label: "Zeta checkpoint".to_string(),
                created_at: "2026-08-23T00:00:00Z".to_string(),
                quality_score: 0.4,
                quality_tier: QualityTier::Poor,
                route_decision: RouteDecision::GatherMoreEvidence,
                blocking_gaps: vec!["z checkpoint blocker".to_string()],
                recommended_tools: vec!["verify_thoughts".to_string()],
            },
            QualityCheckpoint {
                checkpoint_id: "checkpoint-a".to_string(),
                label: "Alpha | checkpoint".to_string(),
                created_at: "2026-08-23T00:00:00Z".to_string(),
                quality_score: 0.5,
                quality_tier: QualityTier::Adequate,
                route_decision: RouteDecision::DeferToHuman,
                blocking_gaps: vec!["a | checkpoint blocker".to_string()],
                recommended_tools: vec!["consensus_answer".to_string()],
            },
        ];
        session.stage_findings = vec![
            StageFinding {
                stage: "z-stage".to_string(),
                finding: "z finding".to_string(),
                confidence: 0.4,
                confidence_basis: "fixture".to_string(),
                structured: json!({}),
                gate_passed: false,
                gate_blockers: vec!["z pipeline blocker".to_string()],
                agent_tasks: Vec::new(),
                analysis: analysis.clone(),
            },
            StageFinding {
                stage: "a-stage".to_string(),
                finding: "a finding".to_string(),
                confidence: 0.7,
                confidence_basis: "fixture".to_string(),
                structured: json!({}),
                gate_passed: false,
                gate_blockers: vec!["a | pipeline blocker".to_string()],
                agent_tasks: Vec::new(),
                analysis: analysis.clone(),
            },
        ];
        for (id, content) in [
            ("node-z", "RAW_ZETA_NODE_CONTENT"),
            (
                "node-a",
                "RAW_ALPHA_NODE_CONTENT | line\n<script>alert(1)</script>",
            ),
        ] {
            session.insert_node(DeliberationNode::thought(
                id.to_string(),
                Vec::new(),
                content.to_string(),
                None,
                "2026-08-23T00:00:00Z".to_string(),
                None,
                vec!["fixture".to_string()],
                analysis.clone(),
            ));
        }

        (store, started.deliberation_id)
    }

    #[test]
    fn heuristic_outputs_are_labeled_with_provenance_and_no_semantic_confidence() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("architecture-contract".to_string()),
            mode: Some(ReasoningMode::Reasonkit),
            goal: "Make heuristic reasoning transparent".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: None,
        });

        let expanded = store
            .expand(ExpandThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                from_node_ids: Vec::new(),
                strategy: Some(ExpandStrategy::Diverse),
                count: Some(3),
            })
            .expect("expand should work");
        assert_eq!(expanded.analysis.mode, AnalysisMode::Heuristic);
        assert!(
            expanded
                .created_nodes
                .iter()
                .all(|node| node.provenance.mode == AnalysisMode::Heuristic)
        );

        let node_ids = expanded
            .created_nodes
            .iter()
            .map(|node| node.node_id.clone())
            .collect::<Vec<_>>();
        let scored = store
            .score(ScoreThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                node_ids: node_ids.clone(),
                weights: None,
            })
            .expect("score should work");
        assert_eq!(scored.analysis.mode, AnalysisMode::Heuristic);
        assert!(scored.scores.iter().all(|s| {
            s.analysis.mode == AnalysisMode::Heuristic
                && s.rationale_tags.iter().any(|tag| tag == "heuristic")
        }));

        let verified = store
            .verify(VerifyThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                node_ids: node_ids.clone(),
                critical_claims: vec!["This claim needs evidence".to_string()],
                claims: None,
                method: Some(VerificationMethod::Hybrid),
                policy_override: None,
            })
            .expect("verify should work");
        assert_eq!(verified.analysis.mode, AnalysisMode::Heuristic);
        assert!(verified.verification_matrix.iter().all(|entry| {
            entry.analysis.mode == AnalysisMode::Heuristic
                && entry.notes.contains("no external verifier invoked")
        }));

        let consensus = store
            .consensus(ConsensusAnswerInput {
                deliberation_id: started.deliberation_id.clone(),
                method: Some(ConsensusMethod::VerifierWeighted),
                policy_override: Some(verification_policy_from_text("relaxed")),
            })
            .expect("consensus should work with relaxed policy");
        assert_eq!(consensus.analysis.mode, AnalysisMode::Heuristic);
        assert_eq!(consensus.semantic_confidence, None);
        assert!(consensus.confidence_basis.contains("not semantic"));

        let audit = store
            .export_audit(ExportReasoningAuditInput {
                deliberation_id: started.deliberation_id,
                format: AuditFormat::Json,
                include_raw_thoughts: Some(true),
            })
            .expect("audit should work");
        assert!(
            audit.payload["analysis_runs"]
                .as_array()
                .is_some_and(|runs| runs.len() >= 4)
        );
        assert_eq!(
            audit.payload["provider_capabilities"]["active_mode"],
            json!("heuristic")
        );
        assert!(audit.payload.get("nodes").is_some());
    }

    #[test]
    fn verification_upserts_normalized_claim_and_preserves_unrelated_blockers() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("verification-upsert".to_string()),
            mode: Some(ReasoningMode::Reasonkit),
            goal: "Preserve verification history".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Paranoid),
            limits: None,
            verification_policy: None,
        });

        store
            .verify(VerifyThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                node_ids: Vec::new(),
                critical_claims: Vec::new(),
                claims: Some(vec![
                    VerifyClaimInput {
                        text: "Release requires approval".to_string(),
                        critical: true,
                        evidence: Vec::new(),
                    },
                    VerifyClaimInput {
                        text: "Secondary claim".to_string(),
                        critical: false,
                        evidence: Vec::new(),
                    },
                ]),
                method: Some(VerificationMethod::Hybrid),
                policy_override: None,
            })
            .expect("initial verification");

        let updated = store
            .verify(VerifyThoughtsInput {
                deliberation_id: started.deliberation_id,
                node_ids: Vec::new(),
                critical_claims: Vec::new(),
                claims: Some(vec![VerifyClaimInput {
                    text: "  Secondary   claim  ".to_string(),
                    critical: false,
                    evidence: vec![qualifying_tier1_evidence("secondary-source")],
                }]),
                method: Some(VerificationMethod::Hybrid),
                policy_override: None,
            })
            .expect("verification upsert");

        assert_eq!(updated.verification_matrix.len(), 2);
        assert!(updated.verification_matrix.iter().any(|entry| {
            entry.claim == "Release requires approval"
                && entry.critical
                && matches!(entry.status, VerificationStatus::DataDeficit)
        }));
        assert!(updated.verification_matrix.iter().any(|entry| {
            entry.claim == "Secondary claim"
                && !entry.critical
                && matches!(entry.status, VerificationStatus::Verified)
        }));
        assert_eq!(updated.claim_status_summary.verified, 1);
        assert_eq!(updated.claim_status_summary.data_deficit, 1);
    }

    #[test]
    fn verification_upsert_preserves_criticality_and_rechecks_evidence() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("verification-criticality-monotonic".to_string()),
            mode: Some(ReasoningMode::Reasonkit),
            goal: "Keep critical release claims fail closed".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Paranoid),
            limits: None,
            verification_policy: None,
        });

        store
            .verify(VerifyThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                node_ids: Vec::new(),
                critical_claims: Vec::new(),
                claims: Some(vec![VerifyClaimInput {
                    text: "Release requires approval".to_string(),
                    critical: true,
                    evidence: Vec::new(),
                }]),
                method: Some(VerificationMethod::Hybrid),
                policy_override: None,
            })
            .expect("initial critical verification");

        let evidence = (1..=3)
            .map(|index| EvidenceItem {
                source: format!("secondary-source-{index}"),
                tier: EvidenceTier::Tier2,
                independence_group: format!("secondary-group-{index}"),
                supports: true,
                contradictory: false,
                unambiguous: true,
            })
            .collect();
        let updated = store
            .verify(VerifyThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                node_ids: Vec::new(),
                critical_claims: Vec::new(),
                claims: Some(vec![VerifyClaimInput {
                    text: "  Release   requires approval  ".to_string(),
                    critical: false,
                    evidence,
                }]),
                method: Some(VerificationMethod::Hybrid),
                policy_override: None,
            })
            .expect("same-claim verification upsert");

        assert_eq!(updated.verification_matrix.len(), 1);
        let entry = &updated.verification_matrix[0];
        assert!(entry.critical, "criticality must be monotonic");
        assert!(matches!(entry.status, VerificationStatus::DataDeficit));

        let consensus = store
            .consensus(ConsensusAnswerInput {
                deliberation_id: started.deliberation_id,
                method: None,
                policy_override: None,
            })
            .expect("consensus returns a policy-blocked result");
        assert!(consensus.policy_blocked);
        assert!(matches!(
            consensus.route_decision,
            RouteDecision::GatherMoreEvidence
        ));
    }

    #[test]
    fn conflicting_assumption_criticality_cannot_bypass_governance() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("assumption-criticality-conflict".to_string()),
            mode: Some(ReasoningMode::Reasonkit),
            goal: "Do not downgrade an explicitly critical assumption".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: None,
        });

        let recorded = store
            .record_assumption(RecordAssumptionInput {
                deliberation_id: started.deliberation_id.clone(),
                text: "Deployment safety must be established".to_string(),
                source_node_ids: Vec::new(),
                confidence: Some(0.99),
                criticality: Some(AssumptionCriticality::Medium),
                critical: Some(true),
                status: Some(AssumptionStatus::Verified),
                verifiable: Some(true),
                depends_on: Vec::new(),
                invalidates: Vec::new(),
                evidence: Vec::new(),
                notes: Some("conflicting caller fields".to_string()),
            })
            .expect("record conflicting criticality input");

        assert!(matches!(
            recorded.assumption.criticality,
            AssumptionCriticality::Critical
        ));
        assert!(matches!(
            recorded.assumption.status,
            AssumptionStatus::Unresolved
        ));
        assert_eq!(recorded.blocking_assumption_ids.len(), 1);

        let checkpoint = store
            .run_reasoning_checkpoint(RunReasoningCheckpointInput {
                deliberation_id: started.deliberation_id.clone(),
                label: Some("criticality conflict gate".to_string()),
                fail_threshold: Some(0.0),
            })
            .expect("checkpoint");
        assert!(matches!(
            checkpoint.checkpoint.route_decision,
            RouteDecision::GatherMoreEvidence
        ));
        assert!(!checkpoint.checkpoint.blocking_gaps.is_empty());

        let consensus = store
            .consensus(ConsensusAnswerInput {
                deliberation_id: started.deliberation_id,
                method: None,
                policy_override: None,
            })
            .expect("blocked consensus result");
        assert!(consensus.policy_blocked);
        assert!(matches!(
            consensus.route_decision,
            RouteDecision::GatherMoreEvidence
        ));
    }

    #[test]
    fn consensus_blocks_scaffold_only_frontiers_without_persisting_override() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("scaffold-consensus-gate".to_string()),
            mode: Some(ReasoningMode::Reasonkit),
            goal: "Require agent-authored reasoning before consensus".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: None,
        });
        let root = store
            .get(&started.deliberation_id)
            .and_then(|session| session.frontier.first())
            .cloned()
            .expect("root");
        store
            .expand(ExpandThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                from_node_ids: vec![root],
                strategy: Some(ExpandStrategy::Diverse),
                count: Some(2),
            })
            .expect("create scaffold-only frontier");

        let consensus = store
            .consensus(ConsensusAnswerInput {
                deliberation_id: started.deliberation_id.clone(),
                method: None,
                policy_override: Some(verification_policy_from_text("relaxed")),
            })
            .expect("consensus returns a blocked result");

        assert!(consensus.policy_blocked);
        assert!(matches!(
            consensus.route_decision,
            RouteDecision::GatherMoreEvidence
        ));
        let session = store.get(&started.deliberation_id).expect("session");
        assert!(
            session
                .verification_policy
                .fail_closed_on_critical_unresolved
        );

        let wire = serde_json::to_value(consensus_blocked_tool_result(&consensus))
            .expect("blocked consensus wire result");
        assert_eq!(wire["isError"], true);
        assert_eq!(wire["structuredContent"]["code"], "consensus_blocked");
        let rendered = serde_json::to_string(&wire).expect("wire JSON");
        assert!(!rendered.contains("final_answer"));
        assert!(!rendered.contains("Require agent-authored reasoning before consensus"));
    }

    #[test]
    fn consensus_requires_an_authored_frontier_and_never_promotes_scaffolds() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("authored-consensus-candidates".to_string()),
            mode: Some(ReasoningMode::Reasonkit),
            goal: "Return only host-authored decision content".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: None,
        });

        let root_only = store
            .consensus(ConsensusAnswerInput {
                deliberation_id: started.deliberation_id.clone(),
                method: None,
                policy_override: None,
            })
            .expect("root-only consensus returns a blocked route");
        assert!(root_only.policy_blocked);

        let spoof_error = store
            .record_reasoning_action(RecordReasoningActionInput {
                deliberation_id: started.deliberation_id.clone(),
                tool_name: "rg".to_string(),
                parameters: Some(json!({"pattern": "release"})),
                parent_node_id: None,
                status: Some("planned".to_string()),
                branch_id: None,
                tags: Some(vec!["agent-authored".to_string()]),
                add_to_frontier: Some(true),
            })
            .expect_err("agent-authored is a reserved action tag");
        assert!(spoof_error.contains("agent-authored"));
        let action_spoof = store
            .consensus(ConsensusAnswerInput {
                deliberation_id: started.deliberation_id.clone(),
                method: None,
                policy_override: None,
            })
            .expect("rejected action-tag spoof leaves a blocked root-only route");
        assert!(action_spoof.policy_blocked);

        let root = store
            .get(&started.deliberation_id)
            .and_then(|session| session.frontier.first())
            .cloned()
            .expect("root");
        let expanded = store
            .expand(ExpandThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                from_node_ids: vec![root],
                strategy: Some(ExpandStrategy::Diverse),
                count: Some(1),
            })
            .expect("scaffold expansion");
        let scaffold_id = expanded.created_nodes[0].node_id.clone();
        let authored = store
            .add_thought_node(AddThoughtNodeInput {
                deliberation_id: started.deliberation_id.clone(),
                content: "Ship only after the signed release evidence is attached.".to_string(),
                parent_node_id: Some(scaffold_id),
                edge_kind: Some(GraphEdgeKind::Refines),
                edge_note: Some("host-authored replacement".to_string()),
                tags: None,
                branch_id: None,
                add_to_frontier: Some(true),
            })
            .expect("agent-authored frontier node");

        let consensus = store
            .consensus(ConsensusAnswerInput {
                deliberation_id: started.deliberation_id,
                method: None,
                policy_override: None,
            })
            .expect("authored consensus");
        assert!(!consensus.policy_blocked);
        assert!(consensus.final_answer.contains("signed release evidence"));
        assert!(!consensus.final_answer.contains("SCAFFOLD"));
        assert!(!consensus.final_answer.contains("Hypothesis:"));
        assert!(!consensus.final_answer.contains("Return only host-authored"));
        assert_eq!(consensus.analysis.source_node_ids, vec![authored.node_id]);
    }

    #[test]
    fn markdown_table_cells_neutralize_active_markdown() {
        let escaped = markdown_table_cell(
            "![pixel](https://attacker.invalid/audit.png) [click](https://attacker.invalid) `code` *bold* _under_",
        );
        for active in ["![", "](", "`code`", "*bold*", "_under_"] {
            assert!(
                !escaped.contains(active),
                "active Markdown remained: {active}"
            );
        }
        assert!(escaped.contains("&#33;&#91;pixel&#93;&#40;"));
        assert!(escaped.contains("&#96;code&#96;"));
    }

    #[test]
    fn verified_assumptions_require_qualifying_evidence() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("assumption-evidence-gate".to_string()),
            mode: Some(ReasoningMode::Got),
            goal: "Do not self-certify assumptions".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Paranoid),
            limits: None,
            verification_policy: None,
        });

        let recorded = store
            .record_assumption(RecordAssumptionInput {
                deliberation_id: started.deliberation_id.clone(),
                text: "Critical dependency is available".to_string(),
                source_node_ids: Vec::new(),
                confidence: Some(0.99),
                criticality: Some(AssumptionCriticality::Critical),
                critical: Some(true),
                status: Some(AssumptionStatus::Verified),
                verifiable: Some(true),
                depends_on: Vec::new(),
                invalidates: Vec::new(),
                evidence: Vec::new(),
                notes: None,
            })
            .expect("record assumption");
        assert!(matches!(
            recorded.assumption.status,
            AssumptionStatus::Unresolved
        ));
        assert_eq!(recorded.blocking_assumption_ids.len(), 1);

        let insufficient = store
            .set_assumption_status(SetAssumptionStatusInput {
                deliberation_id: started.deliberation_id.clone(),
                assumption_id: recorded.assumption.assumption_id.clone(),
                status: AssumptionStatus::Verified,
                confidence: None,
                evidence: Some(vec![EvidenceItem {
                    source: "secondary-source".to_string(),
                    tier: EvidenceTier::Tier2,
                    independence_group: "secondary-source".to_string(),
                    supports: true,
                    contradictory: false,
                    unambiguous: true,
                }]),
                notes: None,
            })
            .expect("attempt evidence-deficient verification");
        assert!(matches!(
            insufficient.assumption.status,
            AssumptionStatus::Unresolved
        ));
        assert_eq!(insufficient.blocking_assumption_ids.len(), 1);

        let verified = store
            .set_assumption_status(SetAssumptionStatusInput {
                deliberation_id: started.deliberation_id,
                assumption_id: recorded.assumption.assumption_id,
                status: AssumptionStatus::Verified,
                confidence: Some(0.95),
                evidence: Some(vec![qualifying_tier1_evidence("official-source")]),
                notes: None,
            })
            .expect("evidence-backed verification");
        assert!(matches!(
            verified.assumption.status,
            AssumptionStatus::Verified
        ));
        assert!(verified.blocking_assumption_ids.is_empty());
    }

    #[test]
    fn reasoning_observation_requires_action_and_completes_it_atomically() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("react-observation-integrity".to_string()),
            mode: Some(ReasoningMode::Got),
            goal: "Keep ReAct state consistent".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: None,
        });
        let root = store
            .get(&started.deliberation_id)
            .and_then(|session| session.frontier.first())
            .cloned()
            .expect("root");

        let wrong_target = store.record_reasoning_observation(RecordReasoningObservationInput {
            deliberation_id: started.deliberation_id.clone(),
            action_node_id: root,
            result: Some(json!({"ok": false})),
        });
        assert!(
            wrong_target
                .expect_err("thought nodes cannot own observations")
                .contains("Action")
        );

        let action = store
            .record_reasoning_action(RecordReasoningActionInput {
                deliberation_id: started.deliberation_id.clone(),
                tool_name: "unit-test".to_string(),
                parameters: Some(json!({"input": "value"})),
                parent_node_id: None,
                status: Some("planned".to_string()),
                branch_id: None,
                tags: None,
                add_to_frontier: Some(false),
            })
            .expect("record action");

        let node_count = store
            .get(&started.deliberation_id)
            .map(|session| session.nodes.len())
            .expect("session");
        store
            .deliberations
            .get_mut(&started.deliberation_id)
            .expect("session")
            .limits
            .max_nodes = node_count as i64;
        let capacity_failure =
            store.record_reasoning_observation(RecordReasoningObservationInput {
                deliberation_id: started.deliberation_id.clone(),
                action_node_id: action.action_node_id.clone(),
                result: Some(json!({"ok": true})),
            });
        assert!(
            capacity_failure
                .expect_err("capacity failure")
                .contains("max_nodes")
        );
        let action_after_failure =
            &store.get(&started.deliberation_id).expect("session").nodes[&action.action_node_id];
        assert!(matches!(
            action_after_failure.node_type,
            ThoughtNodeType::Action {
                status: ActionStatus::Planned,
                ..
            }
        ));
        assert!(action_after_failure.content.contains("status=Planned"));
        assert_eq!(
            store
                .get(&started.deliberation_id)
                .expect("session")
                .nodes
                .len(),
            node_count
        );

        store
            .deliberations
            .get_mut(&started.deliberation_id)
            .expect("session")
            .limits
            .max_nodes += 1;
        let observation = store
            .record_reasoning_observation(RecordReasoningObservationInput {
                deliberation_id: started.deliberation_id.clone(),
                action_node_id: action.action_node_id.clone(),
                result: Some(json!({"ok": true})),
            })
            .expect("record observation");
        let session = store.get(&started.deliberation_id).expect("session");
        assert!(session.nodes.contains_key(&observation.observation_node_id));
        assert!(matches!(
            session.nodes[&action.action_node_id].node_type,
            ThoughtNodeType::Action {
                status: ActionStatus::Complete,
                ..
            }
        ));
        assert!(
            session.nodes[&action.action_node_id]
                .content
                .contains("status=Complete")
        );
    }

    #[test]
    fn unknown_pipeline_stage_maps_to_invalid_input() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("unknown-pipeline-stage".to_string()),
            mode: Some(ReasoningMode::Reasonkit),
            goal: "Reject misspelled governance stages".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: None,
        });

        let error = store
            .run_pipeline(RunReasonKitPipelineInput {
                deliberation_id: started.deliberation_id,
                stages: Some(vec!["triangulaton".to_string()]),
                profile: None,
                policy_override: None,
            })
            .expect_err("unknown stage must fail closed");
        let envelope = ErrorEnvelope::from_store_error(error);
        assert_eq!(envelope.code, "invalid_input");
    }

    #[test]
    fn rejected_pipeline_call_leaves_session_unchanged() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("rejected-pipeline-transaction".to_string()),
            mode: Some(ReasoningMode::Reasonkit),
            goal: "Reject invalid pipeline requests atomically".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Paranoid),
            limits: None,
            verification_policy: None,
        });
        let before = serde_json::to_value(
            store
                .get(&started.deliberation_id)
                .expect("deliberation session"),
        )
        .expect("serialize session before rejected call");

        let error = store
            .run_pipeline(RunReasonKitPipelineInput {
                deliberation_id: started.deliberation_id.clone(),
                stages: Some(vec!["unknown-stage".to_string()]),
                profile: None,
                policy_override: Some(verification_policy_from_text("relaxed")),
            })
            .expect_err("unknown stage must fail closed");
        assert!(error.contains("invalid pipeline stage"));

        let after = serde_json::to_value(
            store
                .get(&started.deliberation_id)
                .expect("deliberation session"),
        )
        .expect("serialize session after rejected call");
        assert_eq!(after, before, "failed calls must not retain partial state");
    }

    #[test]
    fn pipeline_policy_override_is_call_scoped() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("pipeline-call-scoped-policy".to_string()),
            mode: Some(ReasoningMode::Reasonkit),
            goal: "Keep session verification policy explicit".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Paranoid),
            limits: None,
            verification_policy: None,
        });
        let policy_before = serde_json::to_value(
            &store
                .get(&started.deliberation_id)
                .expect("deliberation session")
                .verification_policy,
        )
        .expect("serialize policy before pipeline call");

        store
            .run_pipeline(RunReasonKitPipelineInput {
                deliberation_id: started.deliberation_id.clone(),
                stages: Some(vec!["causal-modeling".to_string()]),
                profile: None,
                policy_override: Some(verification_policy_from_text("relaxed")),
            })
            .expect("known pipeline stage");

        let policy_after = serde_json::to_value(
            &store
                .get(&started.deliberation_id)
                .expect("deliberation session")
                .verification_policy,
        )
        .expect("serialize policy after pipeline call");
        assert_eq!(
            policy_after, policy_before,
            "pipeline policy overrides must not persist on the session"
        );
    }

    #[test]
    fn audit_export_uses_one_id_for_envelope_and_payload() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("audit-id-integrity".to_string()),
            mode: Some(ReasoningMode::Reasonkit),
            goal: "Export a correlatable audit".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: None,
        });

        let audit = store
            .export_audit(ExportReasoningAuditInput {
                deliberation_id: started.deliberation_id,
                format: AuditFormat::Json,
                include_raw_thoughts: Some(false),
            })
            .expect("audit export");
        assert_eq!(
            audit.payload["audit_id"].as_str(),
            Some(audit.audit_id.as_str())
        );
    }

    #[test]
    fn audit_export_defaults_to_canonical_json_artifact() {
        let (store, deliberation_id) = seeded_audit_store();
        let input: ExportReasoningAuditInput = serde_json::from_value(json!({
            "deliberation_id": deliberation_id,
            "include_raw_thoughts": false
        }))
        .expect("legacy audit input without format");

        let result = serde_json::to_value(store.export_audit(input).expect("JSON audit"))
            .expect("serialize audit result");
        assert_eq!(result["format"], json!("json"));
        assert_eq!(result["content_type"], json!("application/json"));
        let artifact = result["artifact"].as_str().expect("JSON artifact");
        let artifact_payload: Value = serde_json::from_str(artifact).expect("valid JSON artifact");
        assert_eq!(artifact_payload, result["payload"]);
        assert_eq!(result["audit_id"], result["payload"]["audit_id"]);
        assert!(result["payload"].get("nodes").is_none());
        assert!(result["payload"].get("format").is_none());
        assert!(result["payload"].get("artifact").is_none());
    }

    #[test]
    fn markdown_audit_is_complete_sorted_escaped_and_redacted_by_default() {
        let (store, deliberation_id) = seeded_audit_store();
        let input: ExportReasoningAuditInput = serde_json::from_value(json!({
            "deliberation_id": deliberation_id,
            "format": "markdown"
        }))
        .expect("Markdown audit input");

        let result = serde_json::to_value(store.export_audit(input).expect("Markdown audit"))
            .expect("serialize audit result");
        assert_eq!(result["format"], json!("markdown"));
        assert_eq!(
            result["content_type"],
            json!("text/markdown; charset=utf-8")
        );
        let artifact = result["artifact"].as_str().expect("Markdown artifact");
        for required in [
            "# Reasoning Audit",
            "audit-session",
            "reasonkit",
            "GATHER&#95;MORE&#95;EVIDENCE",
            "## Verification matrix",
            "verified",
            "data&#95;deficit",
            "z-source",
            "## Assumptions",
            "unresolved",
            "critical",
            "## Quality checkpoints",
            "checkpoint blocker",
            "## Pipeline gates",
            "pipeline blocker",
            "HEURISTIC OUTPUT",
            "reasonkit-think/heuristic",
            "host&#95;agent",
            "Raw node content omitted",
        ] {
            assert!(
                artifact.contains(required),
                "missing `{required}`\n{artifact}"
            );
        }
        assert!(artifact.contains("Alpha \\| claim<br>next &lt;tag&gt;"));
        assert!(artifact.contains("a\\|source"));
        assert!(artifact.contains("a \\| checkpoint blocker"));
        assert!(artifact.contains("a \\| pipeline blocker"));
        assert!(!artifact.contains("RAW_ALPHA_NODE_CONTENT"));
        assert!(!artifact.contains("RAW_ZETA_NODE_CONTENT"));
        assert!(
            artifact.find("assumption-a").expect("assumption-a")
                < artifact.find("assumption-z").expect("assumption-z")
        );
        assert!(
            artifact.find("checkpoint-a").expect("checkpoint-a")
                < artifact.find("checkpoint-z").expect("checkpoint-z")
        );
        assert!(
            artifact.find("a-stage").expect("a-stage") < artifact.find("z-stage").expect("z-stage")
        );
        assert!(result["payload"].get("nodes").is_none());
    }

    #[test]
    fn markdown_audit_includes_sorted_raw_nodes_only_when_requested() {
        let (store, deliberation_id) = seeded_audit_store();
        let input: ExportReasoningAuditInput = serde_json::from_value(json!({
            "deliberation_id": deliberation_id,
            "format": "markdown",
            "include_raw_thoughts": true
        }))
        .expect("raw Markdown audit input");

        let result = serde_json::to_value(store.export_audit(input).expect("raw Markdown audit"))
            .expect("serialize audit result");
        let artifact = result["artifact"].as_str().expect("Markdown artifact");
        assert!(result["payload"]["nodes"].is_object());
        assert!(
            artifact.contains(
                "RAW&#95;ALPHA&#95;NODE&#95;CONTENT \\| line<br>&lt;script&gt;alert&#40;1&#41;&lt;/script&gt;"
            )
        );
        assert!(artifact.contains("RAW&#95;ZETA&#95;NODE&#95;CONTENT"));
        assert!(
            artifact.find("node-a").expect("node-a") < artifact.find("node-z").expect("node-z")
        );
    }

    #[test]
    fn audit_format_rejects_values_outside_json_and_markdown() {
        let parsed = serde_json::from_value::<ExportReasoningAuditInput>(json!({
            "deliberation_id": "delib-test",
            "format": "html"
        }));
        assert!(
            parsed.is_err(),
            "unsupported formats must fail input parsing"
        );
    }

    #[test]
    fn graph_indexes_track_lineage_and_strict_cycle_rejections() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("graph-indexes".to_string()),
            mode: Some(ReasoningMode::Got),
            goal: "Maintain graph indexes".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: None,
        });
        let root_id = store
            .deliberations
            .get(&started.deliberation_id)
            .and_then(|session| session.frontier.first())
            .cloned()
            .expect("root frontier");

        let expanded = store
            .expand(ExpandThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                from_node_ids: vec![root_id.clone()],
                strategy: Some(ExpandStrategy::Diverse),
                count: Some(3),
            })
            .expect("expand should work");
        let first = expanded.created_nodes[0].node_id.clone();
        let second = expanded.created_nodes[1].node_id.clone();

        let session = store
            .deliberations
            .get(&started.deliberation_id)
            .expect("session");
        assert!(
            session
                .children_by_parent
                .get(&root_id)
                .is_some_and(|children| children.contains(&first))
        );
        assert!(
            session
                .branch_index
                .get("b1")
                .is_some_and(|nodes| nodes.contains(&first))
        );

        let linked = store
            .link_thoughts(LinkThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                links: vec![ThoughtLinkSpec {
                    from_node_id: first.clone(),
                    to_node_id: second.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: None,
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: None,
                }],
            })
            .expect("first link should work");
        assert_eq!(linked.created_edges.len(), 1);

        let rejected = store
            .link_thoughts(LinkThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                links: vec![ThoughtLinkSpec {
                    from_node_id: second.clone(),
                    to_node_id: first.clone(),
                    kind: GraphEdgeKind::DependsOn,
                    note: None,
                    rationale: None,
                    analogy_precision: None,
                    temporal_hard: None,
                    weight: None,
                }],
            })
            .expect("cycle rejection should be reported, not fatal");
        assert_eq!(rejected.cycle_rejections, 1);
        assert_eq!(rejected.rejections.len(), 1);
        assert!(rejected.rejections[0].reason.contains("cycle"));

        let session = store
            .deliberations
            .get(&started.deliberation_id)
            .expect("session");
        assert!(
            session
                .strict_adjacency
                .get(&first)
                .is_some_and(|targets| targets.contains(&second))
        );
        assert!(!session.strict_path_exists(&second, &first));
    }

    #[test]
    fn refine_thoughts_creates_feedback_node_and_is_atomic_on_limit_failure() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("refine-contract".to_string()),
            mode: Some(ReasoningMode::Got),
            goal: "Refine a weak branch".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Paranoid),
            limits: None,
            verification_policy: None,
        });
        let root_id = store
            .deliberations
            .get(&started.deliberation_id)
            .and_then(|session| session.frontier.first())
            .cloned()
            .expect("root frontier");

        let refined = store
            .refine_thoughts(RefineThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                source_node_id: root_id.clone(),
                critique: Some("tighten unsupported claim".to_string()),
                verification_failure: Some("missing tier1 evidence".to_string()),
                refined_content: Some("Corrected refined thought".to_string()),
                branch_id: Some("refined".to_string()),
            })
            .expect("refinement should work");

        assert!(matches!(
            refined.refinement_edge.kind,
            GraphEdgeKind::Refines
        ));
        assert_eq!(refined.refinement_edge.to_node_id, root_id);
        let session = store
            .deliberations
            .get_mut(&started.deliberation_id)
            .expect("session");
        let refined_node = session
            .nodes
            .get(&refined.refined_node_id)
            .expect("refined node");
        assert_eq!(refined_node.content, "Corrected refined thought");
        assert!(refined_node.tags.iter().any(|tag| tag == "feedback-loop"));

        let node_count = session.nodes.len();
        let edge_count = session.edges.len();
        session.limits.max_edges = edge_count as i64;
        let rejected = store.refine_thoughts(RefineThoughtsInput {
            deliberation_id: started.deliberation_id.clone(),
            source_node_id: refined.refined_node_id,
            critique: Some("should not partially mutate".to_string()),
            verification_failure: None,
            refined_content: None,
            branch_id: None,
        });
        assert!(
            rejected
                .expect_err("edge limit should reject")
                .contains("max_edges")
        );
        let session = store
            .deliberations
            .get(&started.deliberation_id)
            .expect("session");
        assert_eq!(session.nodes.len(), node_count);
        assert_eq!(session.edges.len(), edge_count);
    }

    #[test]
    fn skeleton_of_thought_blocks_bad_fit_without_mutation() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("sot-block".to_string()),
            mode: Some(ReasoningMode::Got),
            goal: "What is 2+2? Give a single answer.".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: None,
        });
        let before = store
            .deliberations
            .get(&started.deliberation_id)
            .map(|session| (session.nodes.len(), session.edges.len()))
            .expect("session");

        let blocked = store
            .start_skeleton_of_thought(StartSkeletonOfThoughtInput {
                deliberation_id: started.deliberation_id.clone(),
                source_node_id: None,
                num_skeletons: Some(4),
                skeleton_style: Some(SkeletonStyle::MultiLens),
                suitability_policy: Some(SotSuitabilityPolicy::Conservative),
                force: Some(false),
                branch_labels: None,
                auto_elaborate: None,
            })
            .expect("blocked result should be structured");

        assert!(blocked.phase_id.is_none());
        assert!(blocked.suitability.blocked);
        assert!(matches!(
            blocked.suitability.decision,
            SotSuitabilityDecision::Unsuitable
        ));
        let after = store
            .deliberations
            .get(&started.deliberation_id)
            .map(|session| (session.nodes.len(), session.edges.len()))
            .expect("session");
        assert_eq!(before, after);
    }

    #[test]
    fn skeleton_of_thought_full_heuristic_flow_is_auditable() {
        let mut store = DeliberationStore::new(128);
        let started = store.start(StartDeliberationInput {
            session_id: Some("sot-flow".to_string()),
            mode: Some(ReasoningMode::Got),
            goal: "Compare architecture approaches for an auditable MCP reasoning feature roadmap"
                .to_string(),
            constraints: Some(vec![
                "must preserve graph invariants".to_string(),
                "must expose phase resources".to_string(),
            ]),
            profile: Some(ReasoningProfile::Paranoid),
            limits: None,
            verification_policy: None,
        });

        let start = store
            .start_skeleton_of_thought(StartSkeletonOfThoughtInput {
                deliberation_id: started.deliberation_id.clone(),
                source_node_id: None,
                num_skeletons: Some(4),
                skeleton_style: Some(SkeletonStyle::MultiLens),
                suitability_policy: Some(SotSuitabilityPolicy::Conservative),
                force: Some(false),
                branch_labels: None,
                auto_elaborate: Some(false),
            })
            .expect("SoT start");
        let phase_id = start.phase_id.clone().expect("phase id");
        assert!(!start.suitability.blocked);
        assert_eq!(start.skeleton_node_ids.len(), 4);

        let session = store
            .deliberations
            .get(&started.deliberation_id)
            .expect("session");
        assert_eq!(session.skeleton_phases.len(), 1);
        assert!(start.skeleton_node_ids.iter().all(|node_id| {
            session
                .nodes
                .get(node_id)
                .is_some_and(|node| node.tags.iter().any(|tag| tag == "skeleton"))
        }));

        let model_backed = store
            .run_skeleton_elaboration(RunSkeletonElaborationInput {
                deliberation_id: started.deliberation_id.clone(),
                phase_id: Some(phase_id.clone()),
                skeleton_node_ids: None,
                elaboration_depth: Some(2),
                max_parallel: Some(2),
                mode: Some(SkeletonElaborationMode::ModelBacked),
                score_after: Some(false),
                checkpoint_after: Some(false),
                merge_after: Some(false),
            })
            .expect("model boundary result");
        assert!(matches!(
            model_backed.status,
            SkeletonElaborationStatus::ModelBackedUnavailable
        ));
        assert!(model_backed.elaboration_node_ids_by_skeleton.is_empty());

        let elaborated = store
            .run_skeleton_elaboration(RunSkeletonElaborationInput {
                deliberation_id: started.deliberation_id.clone(),
                phase_id: Some(phase_id.clone()),
                skeleton_node_ids: None,
                elaboration_depth: Some(2),
                max_parallel: Some(4),
                mode: Some(SkeletonElaborationMode::HeuristicScaffold),
                score_after: Some(true),
                checkpoint_after: Some(true),
                merge_after: Some(true),
            })
            .expect("heuristic elaboration");
        assert!(matches!(
            elaborated.status,
            SkeletonElaborationStatus::Complete
        ));
        assert_eq!(
            elaborated
                .elaboration_node_ids_by_skeleton
                .values()
                .map(Vec::len)
                .sum::<usize>(),
            8
        );
        assert!(elaborated.merge_node_id.is_some());
        assert!(elaborated.checkpoint_id.is_some());
        assert_eq!(elaborated.scored_node_ids.len(), 8);

        let phases = read_reasoning_resource_payload(
            &store,
            &format!(
                "reasoning://session/{}/skeleton-phases",
                started.deliberation_id
            ),
            ToolPack::Full,
        )
        .expect("phases resource");
        assert_eq!(phases["phase_count"], json!(1));
        let phase = read_reasoning_resource_payload(
            &store,
            &format!(
                "reasoning://session/{}/skeleton-phase/{}",
                started.deliberation_id, phase_id
            ),
            ToolPack::Full,
        )
        .expect("phase resource");
        assert_eq!(phase["phase"]["state"], json!("MERGED"));

        let audit = store
            .export_audit(ExportReasoningAuditInput {
                deliberation_id: started.deliberation_id,
                format: AuditFormat::Json,
                include_raw_thoughts: Some(false),
            })
            .expect("audit");
        assert!(audit.payload["skeleton_phases"].is_object());
    }

    #[test]
    fn skeleton_first_expand_shortcut_creates_phase() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("sot-shortcut".to_string()),
            mode: Some(ReasoningMode::Got),
            goal: "Plan architecture alternatives for a multi-aspect implementation roadmap"
                .to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: None,
        });
        let root = store
            .get(&started.deliberation_id)
            .and_then(|session| session.frontier.first())
            .cloned()
            .expect("root");

        let expanded = store
            .expand(ExpandThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                from_node_ids: vec![root],
                strategy: Some(ExpandStrategy::SkeletonFirst),
                count: Some(3),
            })
            .expect("skeleton shortcut");

        assert_eq!(expanded.created_nodes.len(), 3);
        assert!(
            expanded
                .created_nodes
                .iter()
                .all(|node| node.tags.iter().any(|tag| tag == "skeleton"))
        );
        let session = store.get(&started.deliberation_id).expect("session");
        assert_eq!(session.skeleton_phases.len(), 1);
    }

    #[test]
    fn assumption_ledger_blocks_consensus_until_resolved() {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: Some("assumption-ledger".to_string()),
            mode: Some(ReasoningMode::Got),
            goal: "Ship only if the critical premise is true".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Paranoid),
            limits: None,
            verification_policy: None,
        });
        let root = store
            .get(&started.deliberation_id)
            .and_then(|session| session.frontier.first())
            .cloned()
            .expect("root");

        let assumption = store
            .record_assumption(RecordAssumptionInput {
                deliberation_id: started.deliberation_id.clone(),
                text: "Critical dependency must be available".to_string(),
                source_node_ids: vec![root.clone()],
                confidence: Some(0.4),
                criticality: Some(AssumptionCriticality::Critical),
                critical: Some(true),
                status: Some(AssumptionStatus::Unresolved),
                verifiable: Some(true),
                depends_on: Vec::new(),
                invalidates: Vec::new(),
                evidence: Vec::new(),
                notes: None,
            })
            .expect("record assumption");
        assert_eq!(assumption.blocking_assumption_ids.len(), 1);

        let blocked = store
            .consensus(ConsensusAnswerInput {
                deliberation_id: started.deliberation_id.clone(),
                method: None,
                policy_override: None,
            })
            .expect("consensus returns policy-blocked result");
        assert!(blocked.policy_blocked);
        assert!(matches!(
            blocked.route_decision,
            RouteDecision::GatherMoreEvidence
        ));

        let rejected = store
            .set_assumption_status(SetAssumptionStatusInput {
                deliberation_id: started.deliberation_id.clone(),
                assumption_id: assumption.assumption.assumption_id.clone(),
                status: AssumptionStatus::Verified,
                confidence: Some(0.95),
                evidence: None,
                notes: Some("unsupported verification attempt".to_string()),
            })
            .expect("unsupported verification remains unresolved");
        assert!(matches!(
            rejected.assumption.status,
            AssumptionStatus::Unresolved
        ));
        assert_eq!(rejected.blocking_assumption_ids.len(), 1);

        let still_blocked = store
            .consensus(ConsensusAnswerInput {
                deliberation_id: started.deliberation_id.clone(),
                method: None,
                policy_override: None,
            })
            .expect("consensus remains policy-blocked");
        assert!(still_blocked.policy_blocked);

        let updated = store
            .set_assumption_status(SetAssumptionStatusInput {
                deliberation_id: started.deliberation_id.clone(),
                assumption_id: assumption.assumption.assumption_id,
                status: AssumptionStatus::Verified,
                confidence: Some(0.95),
                evidence: Some(vec![qualifying_tier1_evidence("official-dependency-check")]),
                notes: Some("verified with qualifying evidence".to_string()),
            })
            .expect("resolve assumption with evidence");
        assert!(updated.blocking_assumption_ids.is_empty());

        store
            .add_thought_node(AddThoughtNodeInput {
                deliberation_id: started.deliberation_id.clone(),
                content:
                    "Proceed because the official dependency check resolved the critical premise."
                        .to_string(),
                parent_node_id: Some(root),
                edge_kind: Some(GraphEdgeKind::Supports),
                edge_note: Some("evidence-backed host conclusion".to_string()),
                tags: None,
                branch_id: None,
                add_to_frontier: Some(true),
            })
            .expect("add evidence-backed host conclusion");

        let unblocked = store
            .consensus(ConsensusAnswerInput {
                deliberation_id: started.deliberation_id,
                method: None,
                policy_override: None,
            })
            .expect("consensus after assumption resolution");
        assert!(!unblocked.policy_blocked);
    }

    #[test]
    fn replay_pattern_checkpoint_convergence_and_memory_boundary_work() {
        let mut store = DeliberationStore::new(128);
        let started = store.start(StartDeliberationInput {
            session_id: Some("roadmap-tools".to_string()),
            mode: Some(ReasoningMode::Got),
            goal: "Evaluate a code fix".to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: Some(verification_policy_from_text("relaxed")),
        });
        let root = store
            .get(&started.deliberation_id)
            .and_then(|session| session.frontier.first())
            .cloned()
            .expect("root");

        let pattern = store
            .apply_reasoning_pattern(ApplyReasoningPatternInput {
                deliberation_id: started.deliberation_id.clone(),
                pattern: ReasoningPattern::Debugging,
                focus: Some("schema regression".to_string()),
                source_node_ids: vec![root],
                create_nodes: Some(true),
            })
            .expect("pattern");
        assert!(!pattern.created_node_ids.is_empty());

        store
            .score(ScoreThoughtsInput {
                deliberation_id: started.deliberation_id.clone(),
                node_ids: pattern.created_node_ids.clone(),
                weights: None,
            })
            .expect("score");

        let checkpoint = store
            .run_reasoning_checkpoint(RunReasoningCheckpointInput {
                deliberation_id: started.deliberation_id.clone(),
                label: Some("unit checkpoint".to_string()),
                fail_threshold: Some(0.0),
            })
            .expect("checkpoint");
        assert!(matches!(
            checkpoint.checkpoint.route_decision,
            RouteDecision::ProceedWithCaveats
        ));

        let replay = store
            .replay_reasoning_session(ReplayReasoningSessionInput {
                deliberation_id: started.deliberation_id.clone(),
                include_nodes: Some(true),
                include_assumptions: Some(true),
            })
            .expect("replay");
        assert!(
            replay
                .steps
                .iter()
                .any(|step| step.item_type == "checkpoint")
        );

        let converge = store
            .converge_reasoning(ConvergeReasoningInput {
                deliberation_id: started.deliberation_id.clone(),
                strategy: Some(ConvergenceStrategy::Fast),
                require_verified_assumptions: Some(true),
            })
            .expect("converge");
        assert!(converge.summary_node_id.is_some());

        let memory = store
            .export_memory_snapshot(ExportMemorySnapshotInput {
                deliberation_id: started.deliberation_id.clone(),
                sink: Some(MemorySinkKind::MemoryMcp),
                include_raw_thoughts: Some(false),
            })
            .expect("memory snapshot");
        assert_eq!(memory.status, "boundary_unavailable");

        let plan = store
            .plan_tool_sequence(PlanToolSequenceInput {
                deliberation_id: Some(started.deliberation_id),
                objective: "converge after verification".to_string(),
                stage: Some("convergence".to_string()),
                available_tools: None,
                include_argument_templates: Some(true),
            })
            .expect("plan");
        assert!(
            plan.steps
                .iter()
                .any(|step| step.tool == "converge_reasoning")
        );
    }

    #[test]
    fn model_backed_boundary_fails_closed_instead_of_fabricating_results() {
        let provider = ModelBackedProvider::new(
            "https://model.invalid".to_string(),
            "test-model".to_string(),
        );
        assert!(
            provider
                .evaluate_node("claim")
                .expect_err("not bound")
                .contains("no HTTP")
        );
        assert!(
            provider
                .verify_claim("claim", &[])
                .expect_err("not bound")
                .contains("no evidence-verifier")
        );
        let capabilities = provider_capabilities();
        assert_eq!(capabilities["active_mode"], json!("heuristic"));
    }

    #[test]
    fn telemetry_records_declared_metric_summaries() {
        let obs = Observability::new();
        obs.record_tool_latency("unit_tool", Duration::from_millis(25));
        obs.record_graph_depth("unit_tool", 3);
        obs.record_pruned_nodes("unit_tool", 2);
        obs.record_verification_outcome("verified");

        let snapshot = obs.snapshot();
        assert_eq!(snapshot["summary"]["tool_calls"]["unit_tool"], json!(1));
        assert_eq!(
            snapshot["summary"]["graph_depth_latest"]["unit_tool"],
            json!(3)
        );
        assert_eq!(snapshot["summary"]["pruned_nodes_total"], json!(2));
        assert_eq!(
            snapshot["summary"]["verification_outcomes"]["verified"],
            json!(1)
        );
    }

    #[test]
    fn poisoned_locks_return_structured_mcp_errors() {
        let server = ThinkServer::new(64);
        let thoughts = server.thoughts.clone();
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let _guard = thoughts.lock().expect("lock before poison");
            panic!("poison thinking store");
        }));

        let result = server.get_thinking_history(Parameters(GetHistoryInput::default()));
        assert_eq!(result.is_error, Some(true));
        let value = serde_json::to_value(&result).expect("result json");
        let text = value["content"][0]["text"].as_str().expect("text payload");
        let error: ErrorEnvelope = serde_json::from_str(text).expect("structured error");
        assert_eq!(error.code, "store_unavailable");
        assert!(error.retryable);
    }
}

#[cfg(test)]
mod got_graph_tests {
    use super::*;

    fn edge(from: &str, to: &str, kind: GraphEdgeKind) -> ThoughtEdge {
        ThoughtEdge {
            edge_id: format!("e-{from}-{to}"),
            from_node_id: from.to_string(),
            to_node_id: to.to_string(),
            kind,
            note: None,
            created_at: String::new(),
            rationale: None,
            analogy_precision: None,
            temporal_hard: None,
            weight: Some(0.7),
        }
    }

    #[test]
    fn self_loop_is_cycle() {
        assert!(would_create_depend_cycle(&[], "x", "x"));
    }

    #[test]
    fn mutual_depend_cycle_detected() {
        let existing = vec![edge("a", "b", GraphEdgeKind::DependsOn)];
        assert!(would_create_depend_cycle(&existing, "b", "a"));
        assert!(!would_create_depend_cycle(&existing, "a", "c"));
    }

    #[test]
    fn supports_edge_does_not_trigger_cycle_guard() {
        let existing = vec![edge("a", "b", GraphEdgeKind::Supports)];
        assert!(!would_create_depend_cycle(&existing, "b", "a"));
    }
}

#[cfg(test)]
mod t1_1b_semantic_scoring {
    use super::*;

    fn make_store_with_session(goal: &str) -> (DeliberationStore, String) {
        let mut store = DeliberationStore::new(64);
        let started = store.start(StartDeliberationInput {
            session_id: None,
            mode: Some(ReasoningMode::Reasonkit),
            goal: goal.to_string(),
            constraints: None,
            profile: Some(ReasoningProfile::Balanced),
            limits: None,
            verification_policy: None,
        });
        let id = started.deliberation_id.clone();
        (store, id)
    }

    fn add_node(store: &mut DeliberationStore, delib_id: &str, content: &str) -> String {
        store
            .add_thought_node(AddThoughtNodeInput {
                deliberation_id: delib_id.to_string(),
                content: content.to_string(),
                parent_node_id: None,
                tags: None,
                edge_kind: None,
                edge_note: None,
                branch_id: None,
                add_to_frontier: Some(false),
            })
            .expect("add_thought_node should succeed")
            .node_id
    }

    // ─── tokenize_lower ──────────────────────────────────────────────────────────

    #[test]
    fn tokenize_lower_filters_stopwords() {
        let tokens = tokenize_lower("the quick brown fox and the lazy dog");
        assert!(!tokens.contains(&"the".to_string()));
        assert!(!tokens.contains(&"and".to_string()));
        assert!(tokens.contains(&"quick".to_string()));
        assert!(tokens.contains(&"brown".to_string()));
    }

    #[test]
    fn tokenize_lower_empty_string_returns_empty() {
        assert!(tokenize_lower("").is_empty());
    }

    #[test]
    fn tokenize_lower_filters_short_tokens() {
        let tokens = tokenize_lower("a b c ok go");
        // Tokens < 2 chars should be excluded
        assert!(!tokens.contains(&"a".to_string()));
        assert!(!tokens.contains(&"b".to_string()));
        assert!(!tokens.contains(&"c".to_string()));
    }

    // ─── compute_correctness_proxy ───────────────────────────────────────────────

    #[test]
    fn correctness_proxy_coherent_continuation_scores_higher() {
        let parent = "The database connection pool is exhausted under concurrent load";
        let coherent =
            "Increase the connection pool size and tune max_connections for the database";
        let tangential = "The user interface requires better accessibility features for navigation";

        let coherent_score =
            compute_correctness_proxy(coherent, &[parent], "fix database performance");
        let tangential_score =
            compute_correctness_proxy(tangential, &[parent], "fix database performance");
        assert!(
            coherent_score > tangential_score,
            "coherent={coherent_score:.3} should beat tangential={tangential_score:.3}"
        );
    }

    #[test]
    fn correctness_proxy_multi_parent_merge_node() {
        let parent_a = "Database queries are slow under heavy concurrent load";
        let parent_b = "Connection pooling configuration affects throughput";
        let synthesis =
            "Increasing pool size and adding query caching addresses both load and configuration";

        let score =
            compute_correctness_proxy(synthesis, &[parent_a, parent_b], "optimize database");
        assert!(
            score > 0.42,
            "synthesis node should have decent coherence: {score:.3}"
        );
    }

    #[test]
    fn correctness_proxy_parentless_scores_against_goal() {
        // Must have token overlap with the goal to differentiate via Jaccard
        let relevant = compute_correctness_proxy(
            "implement user authentication with token validation",
            &[],
            "implement authentication system",
        );
        let irrelevant = compute_correctness_proxy(
            "paint the office walls a vivid blue",
            &[],
            "implement authentication system",
        );
        assert!(
            relevant > irrelevant,
            "relevant={relevant:.3} irrelevant={irrelevant:.3}"
        );
    }

    #[test]
    fn correctness_proxy_empty_content_floor() {
        let score = compute_correctness_proxy("", &["some parent content"], "some goal");
        assert!(
            score <= 0.20,
            "empty content floor should be near-zero: {score:.3}"
        );
    }

    // ─── compute_evidence_quality ────────────────────────────────────────────────

    #[test]
    fn evidence_quality_cited_claim_beats_bare_claim() {
        let bare = "This approach should improve throughput somewhat";
        let cited =
            "BenchmarkX shows 42% throughput improvement; see arxiv:2305.20050 for methodology";

        let bare_eq = compute_evidence_quality(bare);
        let cited_eq = compute_evidence_quality(cited);
        assert!(cited_eq > bare_eq, "cited={cited_eq:.3} bare={bare_eq:.3}");
    }

    #[test]
    fn evidence_quality_has_floor() {
        let score = compute_evidence_quality("just a general statement with no specifics");
        assert!(score >= 0.10, "floor should be 0.10: {score:.3}");
    }

    // ─── compute_novelty ─────────────────────────────────────────────────────────

    #[test]
    fn novelty_decreases_for_near_duplicate_intra_batch() {
        // Two near-identical paraphrases in the same scoring batch must not both claim high novelty
        let content_a = "We should increase the thread pool size to handle concurrent requests";
        let content_b = "We need to increase thread pool size to manage concurrent requests";

        let nov_a = compute_novelty(content_a, &[content_b]);
        let nov_b = compute_novelty(content_b, &[content_a]);

        assert!(
            nov_a < 0.5,
            "near-duplicate A should have low novelty: {nov_a:.3}"
        );
        assert!(
            nov_b < 0.5,
            "near-duplicate B should have low novelty: {nov_b:.3}"
        );
    }

    #[test]
    fn novelty_high_for_truly_different_content() {
        let diverse = "Consider rate limiting at the API gateway level using token buckets";
        let peers: Vec<&str> = vec![
            "Database connection pooling is the main bottleneck for performance",
            "Memory usage spikes during garbage collection cycles on the JVM",
        ];
        let nov = compute_novelty(diverse, &peers);
        assert!(nov > 0.5, "truly different node should be novel: {nov:.3}");
    }

    #[test]
    fn novelty_is_one_with_no_peers() {
        assert!((compute_novelty("any content", &[]) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn novelty_floor_for_empty_content() {
        let nov = compute_novelty("", &["some peer content"]);
        assert!(nov <= 0.15, "empty content novelty floor: {nov:.3}");
    }

    // ─── compute_uncertainty_level ───────────────────────────────────────────────

    #[test]
    fn uncertainty_higher_for_hedged_claims() {
        let confident = "The root cause is definitely the unindexed foreign key column";
        let hedged = "This might possibly be related to the database, but I'm not sure";

        let c_unc = compute_uncertainty_level(confident);
        let h_unc = compute_uncertainty_level(hedged);
        assert!(h_unc > c_unc, "hedged={h_unc:.3} confident={c_unc:.3}");
    }

    // ─── compute_verbosity_penalty ───────────────────────────────────────────────

    #[test]
    fn verbosity_filler_phrases_increase_penalty() {
        let clean = "Rollback the migration and verify data integrity";
        let padded = "it is worth noting that it is important to note that you should rollback the migration and verify data integrity needless to say";

        let clean_cost = compute_verbosity_penalty(clean);
        let padded_cost = compute_verbosity_penalty(padded);
        assert!(
            padded_cost > clean_cost,
            "padded={padded_cost:.3} clean={clean_cost:.3}"
        );
    }

    #[test]
    fn verbosity_does_not_punish_terse_meaningful_content() {
        // A 3-token command should not be harshly penalized
        let terse = "rollback migration first";
        let cost = compute_verbosity_penalty(terse);
        // tokenize_lower("rollback migration first") = ["rollback", "migration", "first"] = 3 tokens → no brevity penalty
        assert!(
            cost < 0.30,
            "3-token command should not be harshly penalized: {cost:.3}"
        );
    }

    // ─── Integration: score() via DeliberationStore ──────────────────────────────

    #[test]
    fn score_differentiates_semantically_different_nodes() {
        let (mut store, delib_id) = make_store_with_session("optimize a slow Postgres query");

        let relevant = add_node(
            &mut store,
            &delib_id,
            "Add composite index on user_id and created_at columns to speed the common query pattern",
        );
        let irrelevant = add_node(
            &mut store,
            &delib_id,
            "Painting office walls with bright colors improves employee mood and creativity",
        );

        let scored = store
            .score(ScoreThoughtsInput {
                deliberation_id: delib_id.clone(),
                node_ids: vec![relevant.clone(), irrelevant.clone()],
                weights: None,
            })
            .expect("score should work");

        let rel_score = scored
            .scores
            .iter()
            .find(|s| s.node_id == relevant)
            .unwrap()
            .total;
        let irr_score = scored
            .scores
            .iter()
            .find(|s| s.node_id == irrelevant)
            .unwrap()
            .total;

        assert!(
            rel_score > irr_score,
            "relevant node (index suggestion) should outscore irrelevant (office painting): {rel_score:.3} vs {irr_score:.3}"
        );
        assert_eq!(
            scored.ranked_node_ids[0], relevant,
            "relevant node should rank first"
        );
    }

    #[test]
    fn score_heuristic_tag_preserved() {
        let (mut store, delib_id) = make_store_with_session("test tag preservation");
        let node = add_node(
            &mut store,
            &delib_id,
            "some test content for scoring purposes here",
        );

        let scored = store
            .score(ScoreThoughtsInput {
                deliberation_id: delib_id,
                node_ids: vec![node],
                weights: None,
            })
            .expect("score should work");

        assert!(
            scored
                .scores
                .iter()
                .all(|s| s.rationale_tags.iter().any(|tag| tag == "heuristic")),
            "heuristic tag must be preserved for backward compat"
        );
    }

    #[test]
    fn score_uses_session_weights_when_no_per_call_weights() {
        let (mut store, delib_id) = make_store_with_session("creative brainstorm");

        // Set creative preset (novelty-heavy: 0.50)
        let rubric = store
            .set_rubric(SetScoringRubricInput {
                deliberation_id: delib_id.clone(),
                preset: Some("creative".to_string()),
                correctness_proxy_weight: None,
                evidence_quality_weight: None,
                certainty_weight: None,
                conciseness_weight: None,
                novelty_weight: None,
                reset: None,
            })
            .expect("set_rubric should work");

        assert!(
            rubric.effective_weights.novelty > 0.40,
            "creative preset should have high novelty weight: {}",
            rubric.effective_weights.novelty
        );
        assert_eq!(rubric.preset_applied.as_deref(), Some("creative"));
        assert!(!rubric.reset);

        // Verify session_weights is persisted
        let session = store.get(&delib_id).expect("session should exist");
        let sw = session
            .session_weights
            .clone()
            .expect("session_weights should be set");
        assert!(
            sw.novelty > 0.40,
            "session_weights.novelty should be high: {}",
            sw.novelty
        );
    }

    #[test]
    fn set_rubric_reset_clears_session_weights() {
        let (mut store, delib_id) = make_store_with_session("test reset");

        store
            .set_rubric(SetScoringRubricInput {
                deliberation_id: delib_id.clone(),
                preset: Some("creative".to_string()),
                correctness_proxy_weight: None,
                evidence_quality_weight: None,
                certainty_weight: None,
                conciseness_weight: None,
                novelty_weight: None,
                reset: None,
            })
            .expect("set creative");

        let result = store
            .set_rubric(SetScoringRubricInput {
                deliberation_id: delib_id.clone(),
                preset: None,
                correctness_proxy_weight: None,
                evidence_quality_weight: None,
                certainty_weight: None,
                conciseness_weight: None,
                novelty_weight: None,
                reset: Some(true),
            })
            .expect("reset should succeed");

        assert!(result.reset, "result.reset should be true");

        let session = store.get(&delib_id).expect("session should exist");
        assert!(
            session.session_weights.is_none(),
            "session_weights should be None after reset"
        );
    }

    #[test]
    fn old_session_json_without_session_weights_deserializes() {
        // Backward compat: old state.json has no session_weights field — must deserialize cleanly
        let old_session_json = r#"{
            "deliberation_id": "delib-old",
            "session_id": "sess-1",
            "mode": "reasonkit",
            "profile": "balanced",
            "goal": "Test backward compat",
            "constraints": [],
            "limits": {"max_depth": 6, "max_nodes": 64, "max_edges": 256, "max_branches_per_expand": 4, "max_verification_questions": 8},
            "verification_policy": {
                "min_independent_groups": 2,
                "allow_tier3_for_independence": false,
                "require_tier1_unambiguous_for_critical": true,
                "fail_closed_on_critical_unresolved": true
            },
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

        let session: DeliberationSession = serde_json::from_str(old_session_json)
            .expect("old state must deserialize without session_weights");
        assert!(
            session.session_weights.is_none(),
            "session_weights should be None for old state"
        );
    }
}

#[cfg(test)]
mod t3_3a_metacognition {
    use super::*;

    fn make_session(id: &str, goal: &str) -> DeliberationSession {
        serde_json::from_value(serde_json::json!({
            "deliberation_id": id,
            "session_id": "sess-test",
            "mode": "got",
            "profile": "deep",
            "goal": goal,
            "constraints": [],
            "limits": {
                "max_nodes": 200,
                "max_frontier_size": 50,
                "max_depth": 10,
                "max_verification_questions": 10,
                "max_branches_per_expand": 5,
                "max_edges": 2048
            },
            "verification_policy": { "mode": "advisory", "fail_closed": false, "min_sources": 2 },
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
        }))
        .unwrap()
    }

    fn add_node(
        session: &mut DeliberationSession,
        id: &str,
        content: &str,
        parents: Vec<&str>,
        branch: Option<&str>,
        score: Option<f64>,
        tags: Vec<&str>,
    ) {
        let node = DeliberationNode {
            node_id: id.to_string(),
            parent_ids: parents.iter().map(|s| s.to_string()).collect(),
            content: content.to_string(),
            branch_id: branch.map(|s| s.to_string()),
            created_at: chrono::Utc::now().to_rfc3339(),
            score,
            tags: tags.iter().map(|s| s.to_string()).collect(),
            provenance: heuristic_metadata("test", vec![]),
            node_type: ThoughtNodeType::default(),
        };
        session.insert_node(node);
    }

    fn add_frontier(session: &mut DeliberationSession, ids: &[&str]) {
        for id in ids {
            if !session.frontier.contains(&id.to_string()) {
                session.frontier.push(id.to_string());
            }
        }
    }

    fn run_eval(session: &DeliberationSession) -> ReasoningQualityReport {
        let mut store = DeliberationStore::new(100);
        store
            .deliberations
            .insert(session.deliberation_id.clone(), session.clone());
        store
            .evaluate_reasoning_quality(EvaluateReasoningQualityInput {
                deliberation_id: session.deliberation_id.clone(),
                include_recommendations: Some(true),
                bias_detection_level: Some("full".to_string()),
            })
            .unwrap()
    }

    #[test]
    fn empty_session_returns_zero_quality() {
        let session = make_session("test-empty", "What should we build?");
        let report = run_eval(&session);
        assert_eq!(report.total_nodes, 0);
        assert_eq!(report.coverage_score, 0.0);
        assert!(report.cognitive_bias_flags.is_empty());
        assert!(matches!(report.quality_tier, QualityTier::Inadequate));
    }

    #[test]
    fn anchoring_bias_detected_when_one_branch_dominates() {
        let mut session = make_session("test-anchor", "Architecture decision");
        add_node(
            &mut session,
            "root-a",
            "Option A approach",
            vec![],
            Some("branch-a"),
            None,
            vec![],
        );
        add_node(
            &mut session,
            "root-b",
            "Option B approach",
            vec![],
            Some("branch-b"),
            None,
            vec![],
        );
        // 6 nodes under root-a, 1 under root-b → 7/8 = 87.5% anchoring
        for i in 0..6 {
            add_node(
                &mut session,
                &format!("a-child-{i}"),
                &format!("Option A sub-thought {i}"),
                vec!["root-a"],
                Some("branch-a"),
                None,
                vec![],
            );
        }
        let report = run_eval(&session);
        let anchoring = report
            .cognitive_bias_flags
            .iter()
            .find(|f| matches!(f.bias_type, BiasType::AnchoringBias));
        assert!(anchoring.is_some(), "Expected anchoring bias flag");
        assert!(matches!(anchoring.unwrap().severity, BiasSeverity::High));
    }

    #[test]
    fn no_anchoring_when_branches_balanced() {
        let mut session = make_session("test-balanced", "Decision");
        for branch in ["a", "b", "c"] {
            add_node(
                &mut session,
                &format!("root-{branch}"),
                &format!("Root {branch}"),
                vec![],
                Some(&format!("branch-{branch}")),
                None,
                vec![],
            );
            add_node(
                &mut session,
                &format!("{branch}-child"),
                &format!("Child {branch}"),
                vec![&format!("root-{branch}")],
                Some(&format!("branch-{branch}")),
                None,
                vec![],
            );
        }
        let report = run_eval(&session);
        let anchoring = report
            .cognitive_bias_flags
            .iter()
            .any(|f| matches!(f.bias_type, BiasType::AnchoringBias));
        assert!(!anchoring, "Balanced branches should not trigger anchoring");
    }

    #[test]
    fn confirmation_bias_detected_when_top_nodes_share_tag() {
        let mut session = make_session("test-confirm", "Research question");
        let tag = "microservices";
        for i in 0..5 {
            add_node(
                &mut session,
                &format!("n{i}"),
                &format!("Microservices benefit {i}"),
                vec![],
                None,
                Some(0.80 - i as f64 * 0.02),
                vec![tag],
            );
        }
        let report = run_eval(&session);
        let conf = report
            .cognitive_bias_flags
            .iter()
            .find(|f| matches!(f.bias_type, BiasType::ConfirmationBias));
        assert!(conf.is_some(), "Expected confirmation bias flag");
    }

    #[test]
    fn false_dichotomy_detected_with_exactly_two_roots() {
        let mut session = make_session("test-dichotomy", "Choose approach");
        for id in ["root-x", "root-y"] {
            add_node(
                &mut session,
                id,
                &format!("Option {id}"),
                vec![],
                None,
                None,
                vec![],
            );
        }
        // Add children to reach node count >= 4
        add_node(
            &mut session,
            "x-c",
            "X child",
            vec!["root-x"],
            None,
            None,
            vec![],
        );
        add_node(
            &mut session,
            "y-c",
            "Y child",
            vec!["root-y"],
            None,
            None,
            vec![],
        );
        let report = run_eval(&session);
        let dichotomy = report
            .cognitive_bias_flags
            .iter()
            .any(|f| matches!(f.bias_type, BiasType::FalseDichotomy));
        assert!(dichotomy, "Expected false dichotomy flag for 2 roots");
    }

    #[test]
    fn overconfidence_detected_for_high_scored_unverified_nodes() {
        let mut session = make_session("test-overconf", "Analysis");
        for i in 0..3 {
            add_node(
                &mut session,
                &format!("high-{i}"),
                &format!("High confidence claim {i}"),
                vec![],
                None,
                Some(0.85),
                vec![],
            );
        }
        let report = run_eval(&session);
        let overconf = report
            .cognitive_bias_flags
            .iter()
            .any(|f| matches!(f.bias_type, BiasType::OverconfidenceBias));
        assert!(
            overconf,
            "Expected overconfidence bias for high-scored + no verification"
        );
    }

    #[test]
    fn clean_session_produces_no_bias_flags() {
        let mut session = make_session("test-clean", "Clean deliberation");
        // 3 balanced branches, scored, some verifications
        for branch in ["x", "y", "z"] {
            let root_id = format!("root-{branch}");
            add_node(
                &mut session,
                &root_id,
                &format!("Root approach {branch}: detailed exploration of {branch} axis"),
                vec![],
                Some(&format!("branch-{branch}")),
                Some(0.55),
                vec![branch],
            );
            for j in 0..2 {
                add_node(
                    &mut session,
                    &format!("{branch}-c{j}"),
                    &format!("Sub-point {j} of {branch}: specific evidence supporting"),
                    vec![&root_id],
                    Some(&format!("branch-{branch}")),
                    Some(0.50),
                    vec![branch],
                );
            }
        }
        add_frontier(&mut session, &["root-x", "root-y", "root-z"]);
        // Add a verification entry
        session.verification_matrix.push(VerificationEntry {
            claim: "Root approach x: detailed".to_string(),
            critical: false,
            status: VerificationStatus::Verified,
            evidence: vec![],
            notes: "Verified by test".to_string(),
            analysis: heuristic_metadata("test", vec![]),
        });
        let report = run_eval(&session);
        // With balanced branches, no single branch dominates
        let anchoring = report
            .cognitive_bias_flags
            .iter()
            .any(|f| matches!(f.bias_type, BiasType::AnchoringBias));
        assert!(!anchoring, "Balanced session should not trigger anchoring");
    }

    #[test]
    fn quality_tier_thresholds_correct() {
        assert!(matches!(compute_quality_tier(0.90), QualityTier::Excellent));
        assert!(matches!(compute_quality_tier(0.86), QualityTier::Excellent));
        // boundary: 0.85 is NOT > 0.85, so it falls into Good
        assert!(matches!(compute_quality_tier(0.85), QualityTier::Good));
        assert!(matches!(compute_quality_tier(0.75), QualityTier::Good));
        assert!(matches!(compute_quality_tier(0.70), QualityTier::Good));
        assert!(matches!(compute_quality_tier(0.60), QualityTier::Adequate));
        assert!(matches!(compute_quality_tier(0.55), QualityTier::Adequate));
        assert!(matches!(compute_quality_tier(0.45), QualityTier::Poor));
        assert!(matches!(compute_quality_tier(0.40), QualityTier::Poor));
        assert!(matches!(
            compute_quality_tier(0.35),
            QualityTier::Inadequate
        ));
        assert!(matches!(
            compute_quality_tier(0.00),
            QualityTier::Inadequate
        ));
    }

    #[test]
    fn verification_ratio_computed_correctly() {
        let mut session = make_session("test-verif", "Verify ratio");
        add_node(
            &mut session,
            "n1",
            "Claim A details here",
            vec![],
            None,
            Some(0.7),
            vec![],
        );
        session.verification_matrix.push(VerificationEntry {
            claim: "Claim A".to_string(),
            critical: true,
            status: VerificationStatus::Verified,
            evidence: vec![],
            notes: String::new(),
            analysis: heuristic_metadata("test", vec![]),
        });
        session.verification_matrix.push(VerificationEntry {
            claim: "Claim B".to_string(),
            critical: false,
            status: VerificationStatus::DataDeficit,
            evidence: vec![],
            notes: String::new(),
            analysis: heuristic_metadata("test", vec![]),
        });
        let report = run_eval(&session);
        assert_eq!(report.total_verifications, 2);
        assert_eq!(report.verified_count, 1);
        let expected = 0.5f64;
        assert!(
            (report.verification_ratio - expected).abs() < 1e-9,
            "expected {expected}, got {}",
            report.verification_ratio
        );
    }

    #[test]
    fn blind_spot_unscored_nodes_detected() {
        let mut session = make_session("test-blind", "Detect blind");
        for i in 0..4 {
            add_node(
                &mut session,
                &format!("n{i}"),
                &format!("Unscored node {i}"),
                vec![],
                None,
                None,
                vec![],
            );
        }
        let report = run_eval(&session);
        let no_score_blind = report
            .blind_spots
            .iter()
            .any(|b| b.description.contains("scored"));
        assert!(no_score_blind, "Expected blind spot for unscored nodes");
    }

    #[test]
    fn unknown_deliberation_id_returns_error() {
        let store = DeliberationStore::new(100);
        let result = store.evaluate_reasoning_quality(EvaluateReasoningQualityInput {
            deliberation_id: "does-not-exist".to_string(),
            include_recommendations: None,
            bias_detection_level: None,
        });
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("unknown deliberation_id"));
    }
}

#[cfg(test)]
mod thinking_mode_contract_tests {
    use super::*;

    fn run_input(mode: ThinkingMode, intent: &str) -> RunThinkingModeInput {
        RunThinkingModeInput {
            intent: intent.to_string(),
            mode: Some(mode),
            session_id: Some(format!("test-{}", thinking_mode_id(mode))),
            goal: None,
            constraints: None,
            profile: None,
            expand_count: Some(4),
            beam_width: Some(2),
            claims: None,
            policy_override: None,
            force: Some(true),
        }
    }

    #[test]
    fn thinking_mode_deserializer_accepts_memorable_aliases() {
        let cases = [
            ("Autopilot", ThinkingMode::Auto),
            ("Sprint", ThinkingMode::Quick),
            ("Brainstorm", ThinkingMode::Explore),
            ("Architect", ThinkingMode::Map),
            ("Blueprint", ThinkingMode::Sketch),
            ("Red Team", ThinkingMode::Test),
        ];
        for (raw, expected) in cases {
            let actual: ThinkingMode = serde_json::from_value(json!(raw)).expect("alias");
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn run_thinking_mode_explore_generates_scores_and_pruning() {
        let server = ThinkServer::new(64);
        let out = server
            .run_thinking_mode_inner(run_input(
                ThinkingMode::Explore,
                "Compare implementation options, score tradeoffs, and prune weak paths.",
            ))
            .expect("Explore mode should run");
        let explore = out.explore.expect("explore result");
        assert!(matches!(out.user_mode, ThinkingMode::Explore));
        assert!(matches!(out.executed_mode, ThinkingMode::Explore));
        assert!(!explore.branch_node_ids.is_empty());
        assert!(explore.scored_node_count >= explore.kept_node_ids.len());
        assert!(!explore.pruned_node_ids.is_empty());
        assert!(
            out.executed_tools
                .iter()
                .any(|tool| tool == "prune_thoughts")
        );
    }

    #[test]
    fn run_thinking_mode_map_links_merges_and_synthesizes_graph() {
        let server = ThinkServer::new(64);
        let out = server
            .run_thinking_mode_inner(run_input(
                ThinkingMode::Map,
                "Map dependencies, conflicts, and merged implementation plan.",
            ))
            .expect("Map mode should run");
        let map = out.map.expect("map result");
        assert!(matches!(out.executed_mode, ThinkingMode::Map));
        assert!(!map.graph_node_ids.is_empty());
        assert!(map.edge_count > 0);
        assert!(!map.merge_node_ids.is_empty());
        assert!(!map.synthesis_node_ids.is_empty());
        assert!(
            out.executed_tools
                .iter()
                .any(|tool| tool == "link_thoughts")
        );
    }

    #[test]
    fn run_thinking_mode_sketch_creates_skeleton_then_elaboration() {
        let server = ThinkServer::new(64);
        let out = server
            .run_thinking_mode_inner(run_input(
                ThinkingMode::Sketch,
                "Sketch a multi-aspect rollout with independent architecture, docs, tests, and release sections.",
            ))
            .expect("Sketch mode should run");
        let sketch = out.sketch.expect("sketch result");
        assert!(matches!(out.executed_mode, ThinkingMode::Sketch));
        assert!(sketch.phase_id.is_some());
        assert!(!sketch.skeleton_node_ids.is_empty());
        assert!(!sketch.elaboration_node_ids.is_empty());
        assert!(
            out.executed_tools
                .iter()
                .any(|tool| tool == "run_skeleton_elaboration")
        );
    }

    #[test]
    fn run_thinking_mode_test_marks_missing_evidence_as_data_deficit() {
        let server = ThinkServer::new(64);
        let out = server
            .run_thinking_mode_inner(run_input(
                ThinkingMode::Test,
                "The release is safe because all critical claims have independent evidence.",
            ))
            .expect("Test mode should run");
        let test = out.test.expect("test result");
        assert!(matches!(out.executed_mode, ThinkingMode::Test));
        assert!(test.claim_status_summary.data_deficit > 0);
        assert!(!test.evidence_gaps.is_empty());
        assert!(matches!(
            test.route_decision,
            RouteDecision::GatherMoreEvidence | RouteDecision::DeferToHuman
        ));
    }

    #[test]
    fn native_resource_catalog_includes_modes_and_templates() {
        let resources = native_reasoning_resources();
        assert!(resources.iter().any(|resource| {
            resource.uri == "reasoning://thinking-modes"
                && resource.mime_type.as_deref() == Some("application/json")
        }));
        let templates = native_reasoning_resource_templates();
        assert!(
            templates
                .iter()
                .any(|template| template.uri_template == "reasoning://session/{id}/graph")
        );
    }
}

#[cfg(test)]
mod add_thought_node_tests {
    use super::*;

    fn make_session(id: &str, goal: &str) -> DeliberationSession {
        serde_json::from_value(serde_json::json!({
            "deliberation_id": id,
            "session_id": "sess-test",
            "mode": "got",
            "profile": "deep",
            "goal": goal,
            "constraints": [],
            "limits": {
                "max_depth": 20,
                "max_nodes": 200,
                "max_branches_per_expand": 3,
                "max_verification_questions": 50,
                "max_edges": 500
            },
            "verification_policy": {
                "min_independent_groups": 2,
                "allow_tier3_for_independence": false,
                "require_tier1_unambiguous_for_critical": true,
                "fail_closed_on_critical_unresolved": true
            },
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
        }))
        .unwrap()
    }

    #[test]
    fn add_thought_node_basic_node_creation() {
        let mut store = DeliberationStore::new(1000);
        let session = make_session("test-deliberation", "Test goal");
        store
            .deliberations
            .insert("test-deliberation".to_string(), session);

        let input = AddThoughtNodeInput {
            deliberation_id: "test-deliberation".to_string(),
            content: "This is my reasoning step".to_string(),
            parent_node_id: None,
            edge_kind: None,
            edge_note: None,
            tags: Some(vec!["test-tag".to_string()]),
            branch_id: None,
            add_to_frontier: Some(true),
        };

        let result = store.add_thought_node(input);
        assert!(result.is_ok(), "Failed to add thought node: {:?}", result);

        let out = result.unwrap();
        assert!(!out.node_id.is_empty(), "Node ID should not be empty");
        assert_eq!(out.deliberation_id, "test-deliberation");
        assert_eq!(out.parent_node_id, None);
        assert!(out.edge_created.is_none());
    }

    #[test]
    fn add_thought_node_with_parent_creates_edge() {
        let mut store = DeliberationStore::new(1000);
        let mut session = make_session("test-deliberation", "Test goal");

        // Create parent node
        let parent_id = "parent-node";
        let parent = DeliberationNode {
            node_id: parent_id.to_string(),
            parent_ids: vec![],
            content: "Parent reasoning".to_string(),
            branch_id: None,
            created_at: chrono::Utc::now().to_rfc3339(),
            score: None,
            tags: vec![],
            provenance: heuristic_metadata("test", vec![]),
            node_type: ThoughtNodeType::default(),
        };
        session.nodes.insert(parent_id.to_string(), parent);
        store
            .deliberations
            .insert("test-deliberation".to_string(), session);

        let input = AddThoughtNodeInput {
            deliberation_id: "test-deliberation".to_string(),
            content: "This builds on parent".to_string(),
            parent_node_id: Some(parent_id.to_string()),
            edge_kind: Some(GraphEdgeKind::Supports),
            edge_note: Some("extends the argument".to_string()),
            tags: Some(vec!["agent-authored".to_string()]),
            branch_id: Some("b1".to_string()),
            add_to_frontier: Some(true),
        };

        let result = store.add_thought_node(input);
        assert!(result.is_ok());

        let out = result.unwrap();
        assert!(
            out.edge_created.is_some(),
            "Edge should be created when parent is provided"
        );
        assert_eq!(out.parent_node_id, Some(parent_id.to_string()));
    }

    #[test]
    fn add_thought_node_auto_tags_with_agent_authored() {
        let mut store = DeliberationStore::new(1000);
        let session = make_session("test-deliberation", "Test goal");
        store
            .deliberations
            .insert("test-deliberation".to_string(), session);

        let input = AddThoughtNodeInput {
            deliberation_id: "test-deliberation".to_string(),
            content: "Agent-supplied content".to_string(),
            parent_node_id: None,
            edge_kind: None,
            edge_note: None,
            tags: Some(vec!["custom-tag".to_string()]),
            branch_id: None,
            add_to_frontier: Some(true),
        };

        let result = store.add_thought_node(input);
        assert!(result.is_ok());

        let out = result.unwrap();
        // Check that the node has both the custom tag and agent-authored tag
        let session = store.get(&out.deliberation_id).unwrap();
        let node = session.nodes.get(&out.node_id).unwrap();
        assert!(
            node.tags.contains(&"agent-authored".to_string()),
            "Node should be tagged with 'agent-authored'"
        );
        assert!(
            node.tags.contains(&"custom-tag".to_string()),
            "Node should retain custom tags"
        );
    }

    #[test]
    fn add_thought_node_rejects_empty_content() {
        let mut store = DeliberationStore::new(1000);
        let session = make_session("test-deliberation", "Test goal");
        store
            .deliberations
            .insert("test-deliberation".to_string(), session);

        let input = AddThoughtNodeInput {
            deliberation_id: "test-deliberation".to_string(),
            content: "".to_string(),
            parent_node_id: None,
            edge_kind: None,
            edge_note: None,
            tags: None,
            branch_id: None,
            add_to_frontier: Some(true),
        };

        let result = store.add_thought_node(input);
        assert!(result.is_err(), "Should reject empty content");
        assert!(
            result.unwrap_err().contains("empty"),
            "Error should mention empty content"
        );
    }

    #[test]
    fn add_thought_node_rejects_unknown_parent() {
        let mut store = DeliberationStore::new(1000);
        let session = make_session("test-deliberation", "Test goal");
        store
            .deliberations
            .insert("test-deliberation".to_string(), session);

        let input = AddThoughtNodeInput {
            deliberation_id: "test-deliberation".to_string(),
            content: "Valid content".to_string(),
            parent_node_id: Some("nonexistent-parent".to_string()),
            edge_kind: Some(GraphEdgeKind::Supports),
            edge_note: None,
            tags: None,
            branch_id: None,
            add_to_frontier: Some(true),
        };

        let result = store.add_thought_node(input);
        assert!(result.is_err(), "Should reject unknown parent");
        assert!(
            result.unwrap_err().contains("unknown parent"),
            "Error should mention unknown parent"
        );
    }

    #[test]
    fn add_thought_node_can_skip_frontier() {
        let mut store = DeliberationStore::new(1000);
        let session = make_session("test-deliberation", "Test goal");
        store
            .deliberations
            .insert("test-deliberation".to_string(), session);

        let input = AddThoughtNodeInput {
            deliberation_id: "test-deliberation".to_string(),
            content: "Background reasoning".to_string(),
            parent_node_id: None,
            edge_kind: None,
            edge_note: None,
            tags: None,
            branch_id: None,
            add_to_frontier: Some(false),
        };

        let result = store.add_thought_node(input);
        assert!(result.is_ok());

        let out = result.unwrap();
        assert!(
            !out.frontier_nodes.contains(&out.node_id),
            "Node should not be in frontier when add_to_frontier is false"
        );
    }

    #[test]
    fn add_thought_node_with_branch_id() {
        let mut store = DeliberationStore::new(1000);
        let session = make_session("test-deliberation", "Test goal");
        store
            .deliberations
            .insert("test-deliberation".to_string(), session);

        let input = AddThoughtNodeInput {
            deliberation_id: "test-deliberation".to_string(),
            content: "Branched reasoning".to_string(),
            parent_node_id: None,
            edge_kind: None,
            edge_note: None,
            tags: None,
            branch_id: Some("branch-alpha".to_string()),
            add_to_frontier: Some(true),
        };

        let result = store.add_thought_node(input);
        assert!(result.is_ok());

        let out = result.unwrap();
        let session = store.get(&out.deliberation_id).unwrap();
        let node = session.nodes.get(&out.node_id).unwrap();
        assert_eq!(node.branch_id, Some("branch-alpha".to_string()));
    }

    #[test]
    fn add_thought_node_cycle_detection_for_depends_on() {
        let mut store = DeliberationStore::new(1000);
        let mut session = make_session("test-deliberation", "Test goal");

        // Create a chain: A -> B -> C
        let a_id = "node-a";
        let b_id = "node-b";
        let c_id = "node-c";

        let node_a = DeliberationNode {
            node_id: a_id.to_string(),
            parent_ids: vec![],
            content: "Node A".to_string(),
            branch_id: None,
            created_at: chrono::Utc::now().to_rfc3339(),
            score: None,
            tags: vec![],
            provenance: heuristic_metadata("test", vec![]),
            node_type: ThoughtNodeType::default(),
        };
        let node_b = DeliberationNode {
            node_id: b_id.to_string(),
            parent_ids: vec![a_id.to_string()],
            content: "Node B".to_string(),
            branch_id: None,
            created_at: chrono::Utc::now().to_rfc3339(),
            score: None,
            tags: vec![],
            provenance: heuristic_metadata("test", vec![]),
            node_type: ThoughtNodeType::default(),
        };
        let node_c = DeliberationNode {
            node_id: c_id.to_string(),
            parent_ids: vec![b_id.to_string()],
            content: "Node C".to_string(),
            branch_id: None,
            created_at: chrono::Utc::now().to_rfc3339(),
            score: None,
            tags: vec![],
            provenance: heuristic_metadata("test", vec![]),
            node_type: ThoughtNodeType::default(),
        };

        session.nodes.insert(a_id.to_string(), node_a);
        session.nodes.insert(b_id.to_string(), node_b);
        session.nodes.insert(c_id.to_string(), node_c);

        store
            .deliberations
            .insert("test-deliberation".to_string(), session);

        // Try to create a new node that depends on C
        let input = AddThoughtNodeInput {
            deliberation_id: "test-deliberation".to_string(),
            content: "New node depending on C".to_string(),
            parent_node_id: Some(c_id.to_string()),
            edge_kind: Some(GraphEdgeKind::DependsOn),
            edge_note: None,
            tags: None,
            branch_id: None,
            add_to_frontier: Some(true),
        };

        let result = store.add_thought_node(input);
        // This should be OK since we're creating a new node and linking it to C
        // The cycle detection only prevents cycles where the new node would create a loop
        assert!(result.is_ok(), "Adding new node with parent should work");
    }

    #[test]
    fn add_thought_node_respects_capacity_limits() {
        let mut store = DeliberationStore::new(10); // Very small limit
        let mut session = make_session("test-deliberation", "Test goal");
        session.limits.max_nodes = 5;

        // Fill session to limit
        for i in 0..5 {
            let node = DeliberationNode {
                node_id: format!("node-{}", i),
                parent_ids: vec![],
                content: format!("Node {}", i),
                branch_id: None,
                created_at: chrono::Utc::now().to_rfc3339(),
                score: None,
                tags: vec![],
                provenance: heuristic_metadata("test", vec![]),
                node_type: ThoughtNodeType::default(),
            };
            session.nodes.insert(format!("node-{}", i), node);
        }

        store
            .deliberations
            .insert("test-deliberation".to_string(), session);

        let input = AddThoughtNodeInput {
            deliberation_id: "test-deliberation".to_string(),
            content: "Over capacity".to_string(),
            parent_node_id: None,
            edge_kind: None,
            edge_note: None,
            tags: None,
            branch_id: None,
            add_to_frontier: Some(true),
        };

        let result = store.add_thought_node(input);
        assert!(
            result.is_err(),
            "Should reject node creation when at capacity"
        );
        assert!(
            result.unwrap_err().contains("capacity"),
            "Error should mention capacity"
        );
    }

    #[test]
    fn add_thought_node_returns_analysis_metadata() {
        let mut store = DeliberationStore::new(1000);
        let session = make_session("test-deliberation", "Test goal");
        store
            .deliberations
            .insert("test-deliberation".to_string(), session);

        let input = AddThoughtNodeInput {
            deliberation_id: "test-deliberation".to_string(),
            content: "Test content with analysis".to_string(),
            parent_node_id: None,
            edge_kind: None,
            edge_note: None,
            tags: None,
            branch_id: None,
            add_to_frontier: Some(true),
        };

        let result = store.add_thought_node(input);
        assert!(result.is_ok());

        let out = result.unwrap();
        assert!(
            !out.analysis.method.is_empty(),
            "Should include analysis method"
        );
        assert!(
            !out.analysis.generated_at.is_empty(),
            "Should include generated_at timestamp"
        );
    }

    #[test]
    fn test_jaccard_similarity_identical_content() {
        let text = "machine learning is awesome";
        let sim = DeliberationStore::jaccard_similarity(text, text);
        assert_eq!(sim, 1.0, "Identical content should have similarity 1.0");
    }

    #[test]
    fn test_jaccard_similarity_no_overlap() {
        let sim = DeliberationStore::jaccard_similarity("foo bar", "baz qux");
        assert_eq!(sim, 0.0, "No overlapping words should have similarity 0.0");
    }

    #[test]
    fn test_jaccard_similarity_partial_overlap() {
        let a = "machine learning is great";
        let b = "machine learning is awesome";
        let sim = DeliberationStore::jaccard_similarity(a, b);
        // Intersection: {machine, learning, is} = 3 words
        // Union: {machine, learning, is, great, awesome} = 5 words
        // Similarity: 3/5 = 0.6
        assert!((sim - 0.6).abs() < 0.01, "Partial overlap should be ~0.6");
    }

    #[test]
    fn test_jaccard_similarity_empty_strings() {
        let sim = DeliberationStore::jaccard_similarity("", "");
        assert_eq!(
            sim, 1.0,
            "Two empty strings should have similarity 1.0 (both empty)"
        );
    }

    #[test]
    fn test_jaccard_similarity_one_empty() {
        let sim = DeliberationStore::jaccard_similarity("hello world", "");
        assert_eq!(
            sim, 0.0,
            "One empty string should have similarity 0.0 (no overlap)"
        );
    }

    #[test]
    fn test_compute_similarities_matrix() {
        let node1 = DeliberationNode {
            node_id: "node1".to_string(),
            parent_ids: vec![],
            content: "machine learning algorithms".to_string(),
            score: Some(0.8),
            branch_id: Some("branch1".to_string()),
            tags: vec!["test".to_string()],
            created_at: "2025-01-01".to_string(),
            provenance: heuristic_metadata("test", vec![]),
            node_type: ThoughtNodeType::default(),
        };

        let node2 = DeliberationNode {
            node_id: "node2".to_string(),
            parent_ids: vec![],
            content: "machine learning algorithms".to_string(),
            score: Some(0.7),
            branch_id: Some("branch2".to_string()),
            tags: vec!["test".to_string()],
            created_at: "2025-01-01".to_string(),
            provenance: heuristic_metadata("test", vec![]),
            node_type: ThoughtNodeType::default(),
        };

        let node3 = DeliberationNode {
            node_id: "node3".to_string(),
            parent_ids: vec![],
            content: "deep reasoning thinking".to_string(),
            score: Some(0.6),
            branch_id: Some("branch3".to_string()),
            tags: vec!["test".to_string()],
            created_at: "2025-01-01".to_string(),
            provenance: heuristic_metadata("test", vec![]),
            node_type: ThoughtNodeType::default(),
        };

        let nodes = vec![
            ("node1".to_string(), &node1),
            ("node2".to_string(), &node2),
            ("node3".to_string(), &node3),
        ];

        let matrix = DeliberationStore::compute_similarities(&nodes);

        assert_eq!(matrix.len(), 3, "Should have 3 nodes");
        assert_eq!(
            matrix[0][0], 1.0,
            "Diagonal should be 1.0 (self-similarity)"
        );
        assert_eq!(matrix[1][1], 1.0, "Diagonal should be 1.0");
        assert_eq!(matrix[2][2], 1.0, "Diagonal should be 1.0");

        // Nodes 0 and 1 have identical content (100% overlap)
        assert_eq!(
            matrix[0][1], 1.0,
            "Identical content nodes should have similarity 1.0"
        );
        assert_eq!(matrix[1][0], 1.0, "Matrix should be symmetric");

        // Nodes 0 and 2 have no overlap
        assert_eq!(
            matrix[0][2], 0.0,
            "No-overlap nodes should have similarity 0.0"
        );
    }
}

#[cfg(test)]
mod tool_pack_contract_tests {
    use super::*;

    const CORE: &[&str] = &[
        "add_thought_node",
        "consensus_answer",
        "export_reasoning_audit",
        "get_reasoning_coaching",
        "reasoning_intent_router",
        "record_assumption",
        "run_reasoning_checkpoint",
        "run_reasonkit_pipeline",
        "run_thinking_mode",
        "set_assumption_status",
        "set_verification_policy",
        "start_deliberation",
        "verify_thoughts",
    ];

    const STANDARD: &[&str] = &[
        "add_thought_node",
        "apply_reasoning_pattern",
        "consensus_answer",
        "converge_reasoning",
        "distill_thought_cluster",
        "evaluate_reasoning_quality",
        "expand_thoughts",
        "export_memory_snapshot",
        "export_reasoning_audit",
        "get_reasoning_coaching",
        "get_thinking_history",
        "link_thoughts",
        "list_reasoning_resources",
        "merge_thought_branches",
        "plan_tool_sequence",
        "prune_thoughts",
        "read_reasoning_resource",
        "reasoning_intent_router",
        "record_assumption",
        "refine_thoughts",
        "replay_reasoning_session",
        "run_reasoning_checkpoint",
        "run_reasonkit_pipeline",
        "run_skeleton_elaboration",
        "run_thinking_mode",
        "score_thoughts",
        "set_assumption_status",
        "set_reasoning_aliases",
        "set_scoring_rubric",
        "set_verification_policy",
        "start_deliberation",
        "start_skeleton_of_thought",
        "verify_thoughts",
    ];

    const FULL: &[&str] = &[
        "add_thought_node",
        "apply_algorithm_template",
        "apply_reasoning_pattern",
        "clear_thinking_history",
        "consensus_answer",
        "converge_reasoning",
        "distill_thought_cluster",
        "evaluate_reasoning_quality",
        "expand_thoughts",
        "export_memory_snapshot",
        "export_reasoning_audit",
        "get_reasoning_coaching",
        "get_thinking_history",
        "link_thoughts",
        "list_reasoning_resources",
        "mcts_select_path",
        "merge_thought_branches",
        "plan_tool_sequence",
        "prune_thoughts",
        "query_failure_memory",
        "read_reasoning_resource",
        "reasoning_autopilot",
        "reasoning_intent_router",
        "record_assumption",
        "record_reasoning_action",
        "record_reasoning_observation",
        "refine_thoughts",
        "replay_reasoning_session",
        "run_reasoning_checkpoint",
        "run_reasonkit_pipeline",
        "run_skeleton_elaboration",
        "run_thinking_mode",
        "score_thoughts",
        "sequentialthinking_tools",
        "set_assumption_status",
        "set_reasoning_aliases",
        "set_scoring_rubric",
        "set_verification_policy",
        "start_deliberation",
        "start_skeleton_of_thought",
        "think_query",
        "verify_thoughts",
        "web_research_enqueue",
        "web_research_fetch",
        "web_research_task_status",
        "web_research_triangulate",
        "web_research_verify",
    ];

    fn router_names(server: &ThinkServer) -> Vec<String> {
        server
            .tool_router
            .list_all()
            .into_iter()
            .map(|tool| tool.name.into_owned())
            .collect()
    }

    #[test]
    fn tool_pack_members_match_the_adoption_contract() {
        assert_eq!(ToolPack::Core.members(), CORE);
        assert_eq!(ToolPack::Standard.members(), STANDARD);
        assert_eq!(ToolPack::Full.members(), FULL);
        assert_eq!(ThinkServer::tool_router().list_all().len(), FULL.len());
        assert!(CORE.iter().all(|tool| STANDARD.contains(tool)));
        assert!(STANDARD.iter().all(|tool| FULL.contains(tool)));
    }

    #[test]
    fn tool_pack_resolution_defaults_and_falls_back_to_core() {
        assert_eq!(ToolPack::resolve(None), (ToolPack::Core, None));
        assert_eq!(ToolPack::resolve(Some("")), (ToolPack::Core, None));
        assert_eq!(ToolPack::resolve(Some("core")), (ToolPack::Core, None));
        assert_eq!(
            ToolPack::resolve(Some("standard")),
            (ToolPack::Standard, None)
        );
        assert_eq!(ToolPack::resolve(Some("full")), (ToolPack::Full, None));
        let (pack, warning) = ToolPack::resolve(Some("everything"));
        assert_eq!(pack, ToolPack::Core);
        assert_eq!(
            warning,
            Some(
                "invalid REASONKIT_TOOL_PACK; expected core, standard, or full; using safe core fallback"
            )
        );
    }

    #[test]
    fn stored_router_advertises_exact_tools_for_each_pack() {
        let core = ThinkServer::new_with_tool_pack(20, ToolPack::Core);
        let standard = ThinkServer::new_with_tool_pack(20, ToolPack::Standard);
        let full = ThinkServer::new_with_tool_pack(20, ToolPack::Full);
        assert_eq!(router_names(&core), CORE);
        assert_eq!(router_names(&standard), STANDARD);
        assert_eq!(router_names(&full), FULL);
    }

    #[test]
    fn tool_pack_resource_reports_active_and_exact_memberships() {
        let resource = tool_pack_resource(ToolPack::Standard);
        assert_eq!(resource["default"], "core");
        assert_eq!(resource["active"], "standard");
        assert_eq!(resource["active_tool_count"], 33);
        assert_eq!(resource["restart_required"], true);
        assert_eq!(resource["packs"]["core"]["tools"], json!(CORE));
        assert_eq!(resource["packs"]["standard"]["tools"], json!(STANDARD));
        assert_eq!(resource["packs"]["full"]["tools"], json!(FULL));
    }

    #[test]
    fn core_guidance_marks_hidden_tools_instead_of_silently_recommending_them() {
        let server = ThinkServer::new_with_tool_pack(20, ToolPack::Core);
        let info = server.get_info();
        let instructions = info.instructions.expect("server instructions");
        assert!(instructions.contains("active tool pack: core (13 tools)"));
        assert!(instructions.contains("REASONKIT_TOOL_PACK=full"));

        let prompt = server.sequential_thinking_guidance(Parameters(GuidancePromptInput {
            problem: Some("small task".to_string()),
        }));
        let prompt_json = serde_json::to_value(prompt).expect("prompt json");
        let prompt_text = prompt_json["messages"][0]["content"]["text"]
            .as_str()
            .expect("prompt text");
        assert!(prompt_text.contains("sequentialthinking_tools requires the full tool pack"));
        assert!(prompt_text.contains("run_thinking_mode"));

        let modes = thinking_modes_resource(&ReasoningAliases::default(), ToolPack::Core);
        assert_eq!(modes["active_tool_pack"], "core");
        for mode in modes["modes"].as_array().expect("mode array") {
            for tool in mode["primary_tools"].as_array().expect("primary tools") {
                assert!(CORE.contains(&tool.as_str().expect("tool name")));
            }
        }
        assert_eq!(modes["compatibility_default_tool"], Value::Null);
    }

    #[test]
    fn json_tool_results_are_dual_format_and_fail_closed() {
        let payload = json!({"answer": 42, "status": "ok"});
        let success = serde_json::to_value(json_tool_success(&payload)).expect("success wire json");
        assert_eq!(success["structuredContent"], payload);
        assert_eq!(success["isError"], false);
        let success_text = success["content"][0]["text"]
            .as_str()
            .expect("success text");
        assert_eq!(
            serde_json::from_str::<Value>(success_text).unwrap(),
            payload
        );

        let failure = serde_json::to_value(json_tool_error(&payload)).expect("error wire json");
        assert_eq!(failure["structuredContent"], payload);
        assert_eq!(failure["isError"], true);
        let failure_text = failure["content"][0]["text"].as_str().expect("error text");
        assert_eq!(
            serde_json::from_str::<Value>(failure_text).unwrap(),
            payload
        );

        struct BrokenSerialize;
        impl Serialize for BrokenSerialize {
            fn serialize<S>(&self, _serializer: S) -> Result<S::Ok, S::Error>
            where
                S: serde::Serializer,
            {
                Err(serde::ser::Error::custom(
                    "intentional serialization failure",
                ))
            }
        }

        let broken =
            serde_json::to_value(json_tool_success(&BrokenSerialize)).expect("fallback wire json");
        assert_eq!(broken["isError"], true);
        assert_eq!(broken["structuredContent"]["code"], "serialization_error");
        let broken_text = broken["content"][0]["text"]
            .as_str()
            .expect("fallback text");
        assert_eq!(
            serde_json::from_str::<Value>(broken_text).unwrap(),
            broken["structuredContent"]
        );
    }
}

#[cfg(test)]
mod cli_contract_tests {
    use super::*;

    #[test]
    fn cli_actions_preserve_stdio_default_and_reject_unknown_arguments() {
        assert_eq!(parse_cli_action(&[]).unwrap(), CliAction::ServeStdio);
        assert_eq!(
            parse_cli_action(&["--version".to_string()]).unwrap(),
            CliAction::Version
        );
        assert_eq!(
            parse_cli_action(&["--help".to_string()]).unwrap(),
            CliAction::Help
        );
        assert_eq!(
            parse_cli_action(&["doctor".to_string(), "--json".to_string()]).unwrap(),
            CliAction::DoctorJson
        );
        assert!(parse_cli_action(&["--unknown".to_string()]).is_err());
    }

    #[test]
    fn doctor_report_is_pack_aware_and_exposes_no_secret_values() {
        let report = doctor_report(Some("standard"), BackendMode::resolve(None));
        assert_eq!(report["status"], "ok");
        assert_eq!(report["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(report["transport"], "stdio");
        assert_eq!(report["active_tool_pack"], "standard");
        assert_eq!(report["tool_count"], 33);
        assert_eq!(report["semantic_engine"], "host_agent");
        assert_eq!(report["backend_mode"], "agent");
        assert_eq!(report["external_provider_bound"], false);
        assert_eq!(report["retrieval_provider_bound"], false);
        let rendered = serde_json::to_string(&report).expect("doctor JSON");
        for forbidden in ["TOKEN", "API_KEY", "BEARER", "password"] {
            assert!(!rendered.contains(forbidden));
        }

        let fallback = doctor_report(Some("misspelled"), BackendMode::resolve(None));
        assert_eq!(fallback["status"], "warning");
        assert_eq!(fallback["active_tool_pack"], "core");
        assert_eq!(fallback["tool_count"], 13);
        assert!(
            fallback["warnings"][0]
                .as_str()
                .expect("warning")
                .contains("invalid REASONKIT_TOOL_PACK")
        );
    }

    #[test]
    fn doctor_report_accepts_unset_and_agent_backend_modes() {
        for raw_backend_mode in [None, Some("agent")] {
            let report = doctor_report(None, BackendMode::resolve(raw_backend_mode));
            assert_eq!(report["status"], "ok");
            assert_eq!(report["backend_mode"], "agent");
            assert_eq!(report["external_provider_bound"], false);
            assert_eq!(report["warnings"], json!([]));
        }
    }

    #[test]
    fn doctor_report_warns_and_falls_back_for_invalid_backend_mode_without_echoing_it() {
        let invalid = "external-with-secret-7f3a9c";
        let report = doctor_report(None, BackendMode::resolve(Some(invalid)));

        assert_eq!(report["status"], "warning");
        assert_eq!(report["backend_mode"], "agent");
        assert_eq!(report["external_provider_bound"], false);
        assert!(
            report["warnings"][0]
                .as_str()
                .expect("warning")
                .contains("invalid BACKEND_MODE")
        );
        assert!(!serde_json::to_string(&report).unwrap().contains(invalid));
    }

    #[test]
    fn doctor_report_warns_and_falls_back_when_external_provider_is_unbound() {
        let report = doctor_report(None, BackendMode::resolve(Some("external")));

        assert_eq!(report["status"], "warning");
        assert_eq!(report["backend_mode"], "agent");
        assert_eq!(report["external_provider_bound"], false);
        assert!(
            report["warnings"][0]
                .as_str()
                .expect("warning")
                .contains("no external provider is bound")
        );
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match parse_cli_action(&args).map_err(anyhow::Error::msg)? {
        CliAction::Version => {
            println!("reasonkit-think-mcp {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        CliAction::Help => {
            println!("{CLI_HELP}");
            return Ok(());
        }
        CliAction::DoctorJson => {
            let configured_pack = std::env::var("REASONKIT_TOOL_PACK").ok();
            println!(
                "{}",
                serde_json::to_string_pretty(&doctor_report(
                    configured_pack.as_deref(),
                    BackendMode::resolve_env()
                ))?
            );
            return Ok(());
        }
        CliAction::ServeStdio => {}
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    let max_history_size = parse_int_env("MAX_HISTORY_SIZE", DEFAULT_MAX_HISTORY_SIZE);

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        max_history_size,
        "reasonkit-think-mcp starting (stdio)"
    );

    let service = ThinkServer::new(max_history_size)
        .serve(stdio())
        .await
        .inspect_err(|e| tracing::error!(?e, "failed to start MCP stdio service"))?;

    service.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod reasoning_loop_integration_tests {
    use super::*;
    use tokio::runtime::Runtime;

    #[test]
    fn think_query_fails_closed_without_a_bound_provider() {
        let runtime = Runtime::new().expect("tokio runtime");
        runtime.block_on(async {
            let server = ThinkServer::new_with_tool_pack(100, ToolPack::Full);
            let query_res = server.think_query(Parameters(ThinkQueryInput {
                query: "fast cache".to_string(),
                query_embedding: Some(vec![0.5; 1536]),
                limit: Some(5),
                min_score: Some(0.1),
            }));

            assert_eq!(query_res.is_error, Some(true));
            let value = serde_json::to_value(query_res).expect("result json");
            assert_eq!(
                value["structuredContent"]["code"],
                "experimental_memory_unavailable"
            );
            assert_eq!(value["structuredContent"]["retryable"], false);
            assert!(
                value["structuredContent"]["error"]
                    .as_str()
                    .expect("error message")
                    .contains("no retrieval was performed")
            );
            let text = value["content"][0]["text"].as_str().expect("text payload");
            assert_eq!(
                serde_json::from_str::<Value>(text).expect("text JSON"),
                value["structuredContent"]
            );

            let description = server
                .tool_router
                .list_all()
                .into_iter()
                .find(|tool| tool.name == "think_query")
                .expect("think_query route")
                .description
                .expect("think_query description");
            assert!(description.contains("unavailable"));
        });
    }
}
