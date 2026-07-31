<p align="center">
  <img src=".brand/assets/ReasonKit-think_logo_banner.png" alt="ReasonKit-think — Advanced Reasoning MCP for AI Coding Agents" width="100%"/>
</p>

# 🧠 ReasonKit Think MCP

<p align="center">
  <strong>Advanced Reasoning MCP for AI Coding Agents</strong><br/>
  <i>CoT + ToT + GoT + Verification + Governance Routing</i>
</p>

<p align="center">
  <a href="https://github.com/reasonkit/ReasonKit-think/actions/workflows/ci.yml">
    <img src="https://badges.reasonkit.sh/github/actions/workflow/status/reasonkit/ReasonKit-think/ci.yml?branch=main&logo=github&label=CI&color=accent" alt="CI Status" />
  </a>
  <a href="https://crates.io/crates/reasonkit-think">
    <img src="https://badges.reasonkit.sh/crates/v/reasonkit-think?logo=rust&color=ok" alt="Crates.io Version" />
  </a>
  <a href="https://docs.rs/reasonkit-think">
    <img src="https://badges.reasonkit.sh/docsrs/reasonkit-think?logo=docs.rs&color=accent" alt="docs.rs" />
  </a>
  <a href="https://crates.io/crates/reasonkit-think">
    <img src="https://badges.reasonkit.sh/crates/d/reasonkit-think?color=signal&logo=rust" alt="Downloads" />
  </a>
  <a href="LICENSE">
    <img src="https://badges.reasonkit.sh/static/v1?label=license&message=Apache%202.0&color=pro" alt="License" />
  </a>
  <a href="https://github.com/reasonkit/ReasonKit-think">
    <img src="https://badges.reasonkit.sh/static/v1?label=status&message=v1%20%2B%20v2%20live&color=lease" alt="Status" />
  </a>
  <a href="https://modelcontextprotocol.io">
    <img src="https://badges.reasonkit.sh/static/v1?label=MCP&message=rmcp%201.6&color=ok&logo=data:image/svg%2Bxml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIyNCIgaGVpZ2h0PSIyNCIgdmlld0JveD0iMCAwIDI0IDI0IiBmaWxsPSJub25lIiBzdHJva2U9IiNmOWZhZmIiIHN0cm9rZS13aWR0aD0iMiIgc3Ryb2tlLWxpbmVjYXA9InJvdW5kIiBzdHJva2UtbGluZWpvaW49InJvdW5kIj48cGF0aCBkPSJNMTIgMnYyME0yIDEyaDIwIi8+PC9zdmc+" alt="MCP" />
  </a>
  <a href="https://www.rust-lang.org/">
    <img src="https://badges.reasonkit.sh/static/v1?label=rust&message=1.95%2B&color=ember&logo=rust" alt="Rust 1.95+" />
  </a>
</p>

<p align="center">
  <a href="https://github.com/reasonkit/reasonkit-think"><strong>GitHub</strong></a>
  ·
  <a href="https://crates.io/crates/reasonkit-think-mcp"><strong>Crates.io</strong></a>
  ·
  <a href="https://reasonkit.sh"><strong>reasonkit.sh</strong></a>
</p>

---

## 🎯 Why ReasonKit Think?

Most AI agents today either reason shallowly and move too fast (causing costly mistakes) or reason deeply but become hard to debug, blindly trusting their own hallucinations.

**ReasonKit Think** bridges this gap. It provides a structured, auditable, and mathematically grounded reasoning engine directly to your favorite MCP-compatible AI clients (Cursor, Claude Code, Gemini CLI, Copilot).

We transform abstract AI "thinking" into concrete, inspectable, and governable **Protocols**.

### The ReasonKit Advantage:
* **Anti-Hallucination:** Strict evidence-based verification gates. Claims without proof are marked `DATA_DEFICIT` and fail closed.
* **Traceable Auditability:** Every thought, branch, and decision is logged in a stateful DAG (Directed Acyclic Graph) for post-mortem analysis.
* **Dynamic Paradigms:** Seamlessly switch between Chain-of-Thought (CoT), Tree-of-Thoughts (ToT), and Graph-of-Thoughts (GoT) on the fly.
* **Skeleton-of-Thought Phases:** For multi-aspect problems, route into outline-first skeleton branches, elaborate them independently, then merge through GoT checkpoints.
* **Honest Provider Boundaries:** Heuristic outputs are labeled as heuristic; model-backed and retrieval-backed analysis fail closed until real provider bindings are configured and implemented.
* **State Survival & Observability:** Local snapshots survive process restarts, and telemetry resources expose tool latency, verification outcomes, pruning, and graph-depth metrics.
* **Assumption-Led Reasoning:** Critical premises are tracked in an assumption ledger and can block convergence until resolved.
* **Replayable Convergence:** Agents can replay a session timeline, run checkpoints, and converge only after quality, evidence, and assumption gates pass.

---

## 🧠 Thinking Modes

ReasonKit Think now uses accessible user-facing Thinking Modes. The academic method names are still supported internally for compatibility, but most users should start with these names:

| Mode | Internal behavior | Cost | Best for | Aliases |
| --- | --- | --- | --- | --- |
| **Auto** | Hybrid router / adaptive mode selector | Medium | Default entry point for most work | Autopilot, Guided, Smart, Adaptive, Flow, Default |
| **Quick** | CoT-style concise reasoning audit | Low | Fast first pass, simple debugging, concise review | Sprint, Simple, Linear, First Pass, Baseline, Trace |
| **Explore** | Tree-of-Thoughts branching search | High | Options, hypotheses, tradeoffs, comparisons | Branch, Diverse, Brainstorm, Compare, Scenario, Fork |
| **Map** | Graph-of-Thoughts synthesis | High | Dependencies, conflicts, refinements, merged plans | Architect, Synthesis, Weave, Network, Merge, System |
| **Sketch** | Skeleton-of-Thought outline-first expansion | Medium | Multi-section answers, plans, or independent lenses | Outline, Blueprint, Scaffold, Skeleton, Draft, Frame |
| **Test** | CoVe + ReasonKit validation pipeline | Medium to high | Verification, release gates, go/no-go decisions | Verify, Audit, Proof, Guard, Red Team, Check |

**Auto is the default.** Tell ReasonKit what you need; it chooses the right reasoning path and returns an auditable result.

Recommended first tool:

```json
{
  "tool": "run_thinking_mode",
  "arguments": {
    "mode": "Auto",
    "intent": "Compare the migration options, verify risky claims, and return an auditable recommendation."
  }
}
```

`Test` means claim verification and governance; it does not run your project test suite.

Clients can discover the full machine-readable mode contract through the native
MCP resource `reasoning://thinking-modes`, including aliases, internal method
mapping, estimated cost, required behavior, safety rules, and recommended tools.

> **Example Prompt:**
> *"Use Auto mode with reasonkit-think. Compare the migration options, verify risky claims, and return an auditable recommendation with evidence gaps."*

The compatibility mapping is straightforward:

- `Quick` maps to `cot`-style linear audit output.
- `Explore` maps to `tot` branching, scoring, and pruning.
- `Map` maps to `got` graph dependencies and synthesis.
- `Sketch` uses a `got` session plus Skeleton-of-Thought tools.
- `Test` uses the ReasonKit verification and governance pipeline.

---

## 🛡️ The Verification & Governance Engine

Reasoning is useless if it's based on fabricated facts. ReasonKit Think enforces **CoVe (Chain of Verification)** and **Triangulation**.

When you trigger a deep deliberation, the server builds a **Verification Matrix** from claims you supply (or that the **host agent** derives and passes to `verify_thoughts`). The MCP server does not run an LLM to extract claims from thought text.
1. **Registers Claims:** Records factual or architectural assertions with explicit evidence tiers (via `verify_thoughts` / thinking-mode `Test`).
2. **Evaluates Evidence:** Applies tier rules and triangulation heuristics to each claim.
3. **Fails Closed:** If a critical claim has conflicting sources (`SOURCE_CONFLICT`) or missing data (`DATA_DEFICIT`), governance routes return `GATHER_MORE_EVIDENCE` instead of unsafe conclusions.

**Agent-native protocol:** `expand_thoughts` emits labeled **scaffolds**; the host agent must replace them with substantive nodes via `add_thought_node`. Responses include `next_action` coaching, optional ReAct nodes (`record_reasoning_action` / `record_reasoning_observation`), structural `mcts_select_path`, and cross-session `query_failure_memory`.

---

## 🚀 Quickstart & Installation

**Prerequisites:** Rust 1.95+ and an `rmcp`-compatible MCP host.

### Install via Crates.io (Recommended)
```bash
cargo install reasonkit-think-mcp
```

### Build from Source
```bash
git clone https://github.com/reasonkit/reasonkit-think.git
cd reasonkit-think
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build --release
```

To run a quick health check of the server and its tool surface:
```bash
./scripts/smoke_test.py
```

To verify the release binary, protocol handshake, schema compatibility, and
local Copilot/Cursor/Claude config paths:
```bash
./scripts/client_compat_check.py
```

### Docker

The image packages the stdio MCP server for supervised MCP hosts:
```bash
docker build -t reasonkit-think-mcp .
docker run --rm -i reasonkit-think-mcp
```

---

## ⚙️ MCP Client Configuration

Add `reasonkit-think-mcp` to your favorite AI IDE or CLI. **Ensure you provide the ABSOLUTE PATH to the release binary.** If you built from source with the default command above, that path is usually:

```text
/path/to/reasonkit-think/target/release/reasonkit-think-mcp
```

<details>
<summary><strong>Cursor & Cursor Agent</strong></summary>

Add under `mcpServers` in `~/.cursor/mcp.json` or `.cursor/mcp.json`:
```json
{
  "mcpServers": {
    "reasonkit-think": {
      "type": "stdio",
      "command": "/ABSOLUTE/PATH/TO/reasonkit-think-mcp",
      "args": [],
      "env": { "TMPDIR": "/tmp" }
    }
  }
}
```
Reload MCP from Cursor settings.
</details>

<details>
<summary><strong>Claude Code</strong></summary>

Add to your `~/.claude.json`:
```json
"reasonkit-think": {
  "type": "stdio",
  "command": "/ABSOLUTE/PATH/TO/reasonkit-think-mcp",
  "args": [],
  "env": { "TMPDIR": "/tmp" }
}
```
Restart your Claude Code session.
</details>

<details>
<summary><strong>Other Clients (Gemini CLI, Codex, Copilot, OpenCode)</strong></summary>

For other clients, configure a standard `stdio` MCP server pointing to the absolute path of `reasonkit-think-mcp`. See the `docs/clients/` folder for comprehensive setup guides for all major AI coding platforms.
</details>

Reusable JSON snippets are available in `examples/client-configs/`.

Workflow request examples are available in `examples/`:

* `run-thinking-mode-auto.json`
* `run-thinking-mode-explore.json`
* `run-thinking-mode-sketch.json`
* `run-thinking-mode-test.json`
* `feature-triage-auto-map.json`

If a client reports `ENOENT` or "failed to connect", rebuild the release binary and rerun the compatibility check:

```bash
export CARGO_TARGET_DIR="$PWD/target"
cargo build --release
./scripts/client_compat_check.py
```

---

## 🗣️ Natural Wording Triggers

You do not have to remember exact MCP tool names. `run_thinking_mode`,
`reasoning_intent_router`, and `reasoning_autopilot` understand both the new
mode names and legacy method names:

* **Auto:** `"auto"`, `"autopilot"`, `"guided"`, `"choose for me"`, `"default"`
* **Quick:** `"quick"`, `"simple"`, `"sprint"`, `"linear reasoning"`, `"first pass"`
* **Explore:** `"explore options"`, `"branch"`, `"brainstorm"`, `"compare"`, `"fork"`
* **Map:** `"map"`, `"architect"`, `"synthesis"`, `"merge paths"`, `"network"`
* **Sketch:** `"sketch"`, `"outline first"`, `"blueprint"`, `"scaffold"`, `"skeleton"`
* **Test:** `"test"`, `"verify"`, `"audit"`, `"proof"`, `"red team"`, `"check"`
* **Support layer:** `"assumption"`, `"checkpoint"`, `"quality gate"`, `"replay"`, `"memory snapshot"`, `"go/no-go"`

Use `docs/README.md` for the full vocabulary, mode workflows, and tool map.

Common client argument shapes are accepted: arrays may be passed directly or as
JSON-stringified arrays, numeric fields may be numeric strings, boolean fields
may be boolean-like strings, and graph tools accept friendly node references
such as `frontier`, `root`, and 1-based indexes like `"1"`.

ReasonKit Think does not inspect local files, repositories, URLs, or `@mentions`
by itself. For requests such as “rank features from `features/todo/`”, first use
your client’s filesystem/search tools to read the files, then pass the extracted
feature packet into `run_thinking_mode` Auto and Map mode. The workflow resource
`reasoning://workflows/feature-triage` is built for that pattern.

---

## Production Contract

ReasonKit Think is explicit about what it does and does not do:

* `heuristic` outputs are deterministic structural proxies with provenance and limitations.
* `model_backed` and `retrieval` provider modes are exposed as fail-closed boundaries in `reasoning://config/providers`; the server does not manufacture semantic confidence when no real provider binding exists.
* `record_assumption` and `set_assumption_status` expose a first-class assumption ledger; unresolved high/critical assumptions gate consensus and convergence.
* `run_reasoning_checkpoint`, `replay_reasoning_session`, and `converge_reasoning` make readiness, replayability, and final synthesis explicit MCP operations.
* `apply_reasoning_pattern` gives agents reusable reasoning modes such as debugging, scientific method, systems mapping, dialectical synthesis, and code reasoning.
* `start_skeleton_of_thought` and `run_skeleton_elaboration` implement a routed SoT workflow. Unsuitable tasks are blocked by default, heuristic mode creates scaffolds/prompt packs only, and model-backed mode fails closed until a real provider exists.
* `plan_tool_sequence` returns stage-aware tool call templates; it plans but never executes tools on behalf of the caller.
* `export_memory_snapshot` returns a memory-ready payload. External sinks are explicit `boundary_unavailable` responses unless a caller persists the payload separately.
* `run_thinking_mode` is the primary operational mode runner for Auto, Quick, Explore, Map, Sketch, and Test.
* `reasoning://thinking-modes` exposes the public Thinking Mode contract used by router/autopilot/run outputs.
* Mutable tools persist state to `~/.local/share/sh.reasonkit.think/state.json` after releasing store locks.
* `reasoning://telemetry/summary` reports in-process counters for MCP clients, alongside OpenTelemetry metric instruments.
* The active transport is `stdio`; `reasoning://config/transports` reports streamable HTTP as not active in this build.

---

## 📜 Showcase Prompt (Try this!)

Want to test the full power of ReasonKit Think? Copy and paste this to your agent:

> *"Use the reasonkit-think reasoning system to think this through deeply and transparently. Our production database is experiencing 100% CPU utilization, but traffic hasn't spiked. We have 3 theories: a bad index from yesterday's migration, a runaway background job, or a hardware degradation.
>
> Please approach this in a way that is highly auditable:
> 1. Start with a quick first pass to clarify assumptions (CoT).
> 2. Switch to deeper Tree-of-Thought (ToT) reasoning to generate specific diagnostic strategies for all 3 theories.
> 3. Verify critical claims (e.g., 'we can safely kill the background job') with evidence quality in mind.
> 4. Use Graph-of-Thoughts (GoT) to distill the branches into a single, concrete, prioritized action plan.
> 5. Export a traceable reasoning audit showing why this plan is trustworthy."*

---

<p align="center">
  <img src=".brand/assets/Powered_by_ReasonKit_logo_banner.png" alt="Powered by ReasonKit" width="100%"/>
</p>

**License:** Apache-2.0
*Designed, Not Dreamed. Turn Prompts into Protocols.*
[reasonkit.sh](https://reasonkit.sh)
