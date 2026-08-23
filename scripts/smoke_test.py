#!/usr/bin/env python3
"""End-to-end MCP stdio smoke test for the complete full tool pack."""

import json
import os
import subprocess
import sys
from pathlib import Path


def send(proc: subprocess.Popen, payload: dict) -> None:
    proc.stdin.write(json.dumps(payload) + "\n")
    proc.stdin.flush()


def recv(proc: subprocess.Popen) -> dict:
    line = proc.stdout.readline()
    if not line:
        raise RuntimeError("EOF from MCP server")
    return json.loads(line)


def call_tool(proc: subprocess.Popen, request_id: int, name: str, arguments: dict) -> dict:
    send(
        proc,
        {
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
        },
    )
    return recv(proc)


def parse_text_result(response: dict) -> dict:
    return json.loads(response["result"]["content"][0]["text"])


def parse_resource_text(response: dict) -> dict:
    return json.loads(response["result"]["contents"][0]["text"])


def main() -> int:
    root = Path(__file__).resolve().parent.parent
    contract = json.loads((root / "evals" / "tool-packs.json").read_text())
    expected_tools = contract["toolPacks"]["full"]
    for example in root.glob("examples/*.json"):
        json.loads(example.read_text())

    env = os.environ.copy()
    env.setdefault("CARGO_TARGET_DIR", str(root / "target"))
    # The comprehensive smoke exercises every compatibility route. The product
    # default is the 13-tool core; full is the explicit 47-tool rollback pack.
    env["REASONKIT_TOOL_PACK"] = "full"

    # Drain neither stderr here; a full `cargo run` build can fill PIPE and deadlock the child.
    proc = subprocess.Popen(
        ["cargo", "run", "--quiet"],
        cwd=str(root),
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )

    try:
        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {"name": "smoke-test", "version": "2.0.0"},
                },
            },
        )
        initialize = recv(proc)
        send(proc, {"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}})

        send(proc, {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        tools_resp = recv(proc)
        tools = [t.get("name") for t in tools_resp.get("result", {}).get("tools", [])]

        send(proc, {"jsonrpc": "2.0", "id": 3, "method": "prompts/list", "params": {}})
        prompts_resp = recv(proc)
        prompts = [p.get("name") for p in prompts_resp.get("result", {}).get("prompts", [])]

        send(proc, {"jsonrpc": "2.0", "id": 301, "method": "resources/list", "params": {}})
        native_resources_resp = recv(proc)
        native_resources = [
            r.get("uri")
            for r in native_resources_resp.get("result", {}).get("resources", [])
        ]

        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 302,
                "method": "resources/read",
                "params": {"uri": "reasoning://thinking-modes"},
            },
        )
        native_thinking_modes = recv(proc)

        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 303,
                "method": "resources/read",
                "params": {"uri": "reasoning://workflows/feature-triage"},
            },
        )
        native_feature_triage = recv(proc)

        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 304,
                "method": "resources/read",
                "params": {"uri": "reasoning://config/tool-packs"},
            },
        )
        native_tool_packs = recv(proc)

        think_query_unavailable = call_tool(
            proc,
            305,
            "think_query",
            {"query": "must not simulate retrieval"},
        )

        # v1 checks
        v1_ok = call_tool(
            proc,
            4,
            "sequentialthinking_tools",
            {
                "session_id": "smoke-v1",
                "thought": "Check v1 path.",
                "thought_number": 1,
                "total_thoughts": 2,
                "next_thought_needed": True,
                "available_tools": ["rg"],
                "recommended_tools": [{"tool_name": "rg"}],
            },
        )
        v1_clear = call_tool(proc, 5, "clear_thinking_history", {"session_id": "smoke-v1"})

        invalid = call_tool(
            proc,
            6,
            "sequentialthinking_tools",
            {
                "session_id": "smoke-invalid",
                "thought": "Invalid recommendation check.",
                "thought_number": 1,
                "total_thoughts": 1,
                "next_thought_needed": False,
                "available_tools": ["rg"],
                "recommended_tools": [{"tool_name": "ReadFile"}],
            },
        )
        invalid_hist = call_tool(
            proc,
            7,
            "get_thinking_history",
            {"session_id": "smoke-invalid"},
        )

        # v2 workflow
        started = call_tool(
            proc,
            8,
            "start_deliberation",
            {
                "session_id": "smoke-v2",
                "mode": "tot",
                "goal": "Design a safe implementation path",
                "profile": "balanced",
                "constraints": ["must be auditable", "must be incremental"],
            },
        )
        started_payload = parse_text_result(started)
        deliberation_id = started_payload["deliberation_id"]

        exported_boot = call_tool(
            proc,
            9,
            "export_reasoning_audit",
            {"deliberation_id": deliberation_id},
        )
        export_boot_payload = parse_text_result(exported_boot)
        frontier = export_boot_payload["payload"]["frontier"]
        expanded = call_tool(
            proc,
            10,
            "expand_thoughts",
            {
                "deliberation_id": deliberation_id,
                "from_node_ids": frontier,
                "strategy": "diverse",
                "count": 3,
            },
        )

        expanded_payload = parse_text_result(expanded)
        node_ids = [n["node_id"] for n in expanded_payload["created_nodes"]]

        scored = call_tool(
            proc,
            11,
            "score_thoughts",
            {"deliberation_id": deliberation_id, "node_ids": node_ids},
        )

        pruned = call_tool(
            proc,
            12,
            "prune_thoughts",
            {
                "deliberation_id": deliberation_id,
                "beam_width": 2,
                "diversity_floor": 0.3,
            },
        )

        pruned_payload = parse_text_result(pruned)
        kept = pruned_payload["kept_node_ids"]

        verified = call_tool(
            proc,
            13,
            "verify_thoughts",
            {
                "deliberation_id": deliberation_id,
                "node_ids": kept,
                "method": "hybrid",
                "claims": [
                    {
                        "text": "Implementation is auditable",
                        "critical": True,
                        "evidence": [
                            {
                                "source": "official-spec",
                                "tier": "tier1",
                                "independence_group": "spec",
                                "supports": True,
                                "contradictory": False,
                                "unambiguous": True,
                            }
                        ],
                    },
                    {
                        "text": "All critical claims are verified",
                        "critical": True,
                        "evidence": [
                            {
                                "source": "audit-log",
                                "tier": "tier1",
                                "independence_group": "audit",
                                "supports": True,
                                "contradictory": False,
                                "unambiguous": True,
                            }
                        ],
                    },
                ],
            },
        )

        pipeline = call_tool(
            proc,
            14,
            "run_reasonkit_pipeline",
            {"deliberation_id": deliberation_id, "profile": "balanced"},
        )

        consensus = call_tool(
            proc,
            15,
            "consensus_answer",
            {"deliberation_id": deliberation_id, "method": "self_consistency"},
        )

        exported = call_tool(
            proc,
            16,
            "export_reasoning_audit",
            {"deliberation_id": deliberation_id, "include_raw_thoughts": "true"},
        )
        graph_history = call_tool(
            proc,
            17,
            "get_thinking_history",
            {"deliberation_id": deliberation_id, "limit": "20"},
        )
        # fail-closed check on critical unresolved claim
        harden_start = call_tool(
            proc,
            19,
            "start_deliberation",
            {"session_id": "smoke-harden", "mode": "reasonkit", "goal": "hard fail check"},
        )
        harden_id = parse_text_result(harden_start)["deliberation_id"]
        harden_boot = call_tool(
            proc,
            20,
            "export_reasoning_audit",
            {"deliberation_id": harden_id},
        )
        harden_frontier = parse_text_result(harden_boot)["payload"]["frontier"]
        harden_expand = call_tool(
            proc,
            21,
            "expand_thoughts",
            {
                "deliberation_id": harden_id,
                "from_node_ids": harden_frontier,
                "count": 1,
            },
        )
        harden_scaffold_id = parse_text_result(harden_expand)["created_nodes"][0]["node_id"]
        harden_verify = call_tool(
            proc,
            22,
            "verify_thoughts",
            {
                "deliberation_id": harden_id,
                "node_ids": harden_frontier,
                "claims": [
                    {
                        "text": "Critical claim without enough independent evidence",
                        "critical": True,
                        "evidence": [
                            {
                                "source": "single-blog",
                                "tier": "tier2",
                                "independence_group": "blog-a",
                                "supports": True,
                                "contradictory": False,
                                "unambiguous": False,
                            }
                        ],
                    }
                ],
            },
        )
        harden_consensus = call_tool(
            proc,
            23,
            "consensus_answer",
            {"deliberation_id": harden_id},
        )
        harden_policy_set = call_tool(
            proc,
            24,
            "set_verification_policy",
            {
                "deliberation_id": harden_id,
                "verification_policy": {
                    "min_independent_groups": 1,
                    "allow_tier3_for_independence": True,
                    "require_tier1_unambiguous_for_critical": False,
                    "fail_closed_on_critical_unresolved": False,
                },
            },
        )
        harden_action_spoof = call_tool(
            proc,
            250,
            "record_reasoning_action",
            {
                "deliberation_id": harden_id,
                "tool_name": "rg",
                "parameters": {"pattern": "release"},
                "tags": ["agent-authored"],
                "add_to_frontier": True,
            },
        )
        harden_scaffold_consensus = call_tool(
            proc,
            25,
            "consensus_answer",
            {"deliberation_id": harden_id},
        )
        harden_agent_node = call_tool(
            proc,
            251,
            "add_thought_node",
            {
                "deliberation_id": harden_id,
                "content": "Agent-authored assessment accepts the residual claim risk under the explicitly relaxed policy.",
                "parent_node_id": harden_scaffold_id,
                "edge_kind": "refines",
                "edge_note": "replace scaffold with host-authored assessment",
                "tags": ["smoke", "governance-authorship"],
                "add_to_frontier": True,
            },
        )
        harden_consensus_relaxed = call_tool(
            proc,
            252,
            "consensus_answer",
            {"deliberation_id": harden_id},
        )
        alias_set = call_tool(
            proc,
            26,
            "set_reasoning_aliases",
            {
                "merge": True,
                "aliases": {
                    "cot": ["rapid reasoning"],
                    "tot": [],
                    "got": [],
                    "verification": [],
                    "governance": [],
                    "auditability": [],
                    "cleanup": []
                },
            },
        )
        resources_list = call_tool(proc, 27, "list_reasoning_resources", {})
        resources_read = call_tool(
            proc,
            28,
            "read_reasoning_resource",
            {"uri": f"reasoning://session/{deliberation_id}/frontier"},
        )
        aliases_resource = call_tool(
            proc,
            29,
            "read_reasoning_resource",
            {"uri": "reasoning://config/aliases"},
        )
        providers_resource = call_tool(
            proc,
            291,
            "read_reasoning_resource",
            {"uri": "reasoning://config/providers"},
        )
        telemetry_resource = call_tool(
            proc,
            292,
            "read_reasoning_resource",
            {"uri": "reasoning://telemetry/summary"},
        )
        graph_read = call_tool(
            proc,
            30,
            "read_reasoning_resource",
            {"uri": f"reasoning://session/{deliberation_id}/graph"},
        )
        got_start = call_tool(
            proc,
            31,
            "start_deliberation",
            {
                "session_id": "smoke-got",
                "mode": "got",
                "goal": "GoT merge and edge smoke",
                "profile": "balanced",
            },
        )
        got_id = parse_text_result(got_start)["deliberation_id"]
        got_boot = call_tool(proc, 32, "export_reasoning_audit", {"deliberation_id": got_id})
        got_frontier = parse_text_result(got_boot)["payload"]["frontier"]
        rubric = call_tool(
            proc,
            321,
            "set_scoring_rubric",
            {"deliberation_id": got_id, "preset": "analytical"},
        )
        added_node = call_tool(
            proc,
            322,
            "add_thought_node",
            {
                "deliberation_id": got_id,
                "content": "Direct smoke-test node for explicit graph mutation coverage.",
                "parent_node_id": got_frontier[0],
                "edge_kind": "supports",
                "edge_note": "smoke explicit add",
                "tags": ["smoke", "direct-add"],
                "add_to_frontier": False,
            },
        )
        added_payload = parse_text_result(added_node)
        coaching = call_tool(
            proc,
            3221,
            "get_reasoning_coaching",
            {"deliberation_id": got_id},
        )
        coaching_payload = parse_text_result(coaching)
        assert coaching_payload.get("next_action"), "get_reasoning_coaching must return next_action"
        react_action = call_tool(
            proc,
            3222,
            "record_reasoning_action",
            {
                "deliberation_id": got_id,
                "tool_name": "smoke_probe",
                "parameters": {"probe": True},
                "parent_node_id": added_payload["node_id"],
            },
        )
        action_payload = parse_text_result(react_action)
        call_tool(
            proc,
            3223,
            "record_reasoning_observation",
            {
                "deliberation_id": got_id,
                "action_node_id": action_payload["action_node_id"],
                "result": {"ok": True},
            },
        )
        call_tool(
            proc,
            3224,
            "query_failure_memory",
            {"limit": 5},
        )
        algorithm = call_tool(
            proc,
            323,
            "apply_algorithm_template",
            {
                "deliberation_id": got_id,
                "root_node_id": got_frontier[0],
                "template": {
                    "type": "binary_search",
                    "params": {
                        "predicate": "risk decreases after each bounded test",
                        "lower_bound": "unvalidated approach",
                        "upper_bound": "fully validated approach",
                        "midpoint_probe": "run the smallest representative compatibility test",
                    },
                },
                "auto_expand": True,
            },
        )
        expanded_got = call_tool(
            proc,
            33,
            "expand_thoughts",
            {
                "deliberation_id": got_id,
                "from_node_ids": got_frontier,
                "strategy": "diverse",
                "count": 2,
            },
        )
        exp_got = parse_text_result(expanded_got)
        created_ids = [n["node_id"] for n in exp_got.get("created_nodes", [])]
        n1 = got_frontier[0]
        n2 = created_ids[0]
        refined_got = call_tool(
            proc,
            34,
            "refine_thoughts",
            {
                "deliberation_id": got_id,
                "source_node_id": n2,
                "critique": "smoke-test feedback refinement",
                "verification_failure": "original branch has not been independently checked",
            },
        )
        link_got = call_tool(
            proc,
            35,
            "link_thoughts",
            {
                "deliberation_id": got_id,
                "links": [
                    {
                        "from_node_id": n1,
                        "to_node_id": n2,
                        "kind": "refines",
                        "note": "smoke-test",
                    }
                ],
            },
        )
        merge_got = call_tool(
            proc,
            36,
            "merge_thought_branches",
            {
                "deliberation_id": got_id,
                "source_node_ids": [n1, n2],
                "synthesis_hint": "smoke-merge",
            },
        )
        distill_got = call_tool(
            proc,
            37,
            "distill_thought_cluster",
            {
                "deliberation_id": got_id,
                "source_node_ids": parse_text_result(merge_got)["frontier_nodes"],
                "max_bullets": 4,
            },
        )
        got_frontier_after_distill = parse_text_result(distill_got)["frontier_nodes"]
        assumption = call_tool(
            proc,
            38,
            "record_assumption",
            {
                "deliberation_id": got_id,
                "text": "Smoke-test critical assumption is intentionally verified by the test harness",
                "source_node_ids": got_frontier_after_distill,
                "criticality": "critical",
                "status": "unresolved",
                "verifiable": True,
            },
        )
        assumption_payload = parse_text_result(assumption)
        assumption_update = call_tool(
            proc,
            39,
            "set_assumption_status",
            {
                "deliberation_id": got_id,
                "assumption_id": assumption_payload["assumption"]["assumption_id"],
                "status": "verified",
                "confidence": 0.95,
                "evidence": [
                    {
                        "source": "smoke-test-harness",
                        "tier": "tier1",
                        "independence_group": "smoke-test-harness",
                        "supports": True,
                        "contradictory": False,
                        "unambiguous": True,
                    }
                ],
                "notes": "smoke-test confirmation",
            },
        )
        pattern = call_tool(
            proc,
            40,
            "apply_reasoning_pattern",
            {
                "deliberation_id": got_id,
                "pattern": "debugging",
                "focus": "smoke-test graph reasoning",
                "source_node_ids": got_frontier_after_distill,
                "create_nodes": True,
            },
        )
        checkpoint = call_tool(
            proc,
            41,
            "run_reasoning_checkpoint",
            {
                "deliberation_id": got_id,
                "label": "smoke checkpoint",
                "fail_threshold": 0.0,
            },
        )
        replay = call_tool(
            proc,
            42,
            "replay_reasoning_session",
            {"deliberation_id": got_id},
        )
        convergence = call_tool(
            proc,
            43,
            "converge_reasoning",
            {
                "deliberation_id": got_id,
                "strategy": "fast",
                "require_verified_assumptions": True,
            },
        )
        memory_snapshot = call_tool(
            proc,
            44,
            "export_memory_snapshot",
            {
                "deliberation_id": got_id,
                "sink": "memory_mcp",
                "include_raw_thoughts": False,
            },
        )
        tool_plan = call_tool(
            proc,
            45,
            "plan_tool_sequence",
            {
                "deliberation_id": got_id,
                "objective": "converge and export an auditable result",
                "stage": "convergence",
                "include_argument_templates": True,
            },
        )
        quality = call_tool(
            proc,
            451,
            "evaluate_reasoning_quality",
            {
                "deliberation_id": got_id,
                "include_recommendations": True,
                "bias_detection_level": "full",
            },
        )
        assumptions_resource = call_tool(
            proc,
            46,
            "read_reasoning_resource",
            {"uri": f"reasoning://session/{got_id}/assumptions"},
        )
        checkpoints_resource = call_tool(
            proc,
            47,
            "read_reasoning_resource",
            {"uri": f"reasoning://session/{got_id}/checkpoints"},
        )
        patterns_resource = call_tool(
            proc,
            48,
            "read_reasoning_resource",
            {"uri": "reasoning://patterns"},
        )
        memory_resource = call_tool(
            proc,
            49,
            "read_reasoning_resource",
            {"uri": "reasoning://memory/sinks"},
        )
        transports_resource = call_tool(
            proc,
            50,
            "read_reasoning_resource",
            {"uri": "reasoning://config/transports"},
        )
        sot_start = call_tool(
            proc,
            60,
            "start_deliberation",
            {
                "session_id": "smoke-sot",
                "mode": "got",
                "goal": "Compare architecture approaches for a multi-aspect MCP reasoning feature",
                "profile": "paranoid",
            },
        )
        sot_id = parse_text_result(sot_start)["deliberation_id"]
        sot_phase = call_tool(
            proc,
            61,
            "start_skeleton_of_thought",
            {
                "deliberation_id": sot_id,
                "num_skeletons": 4,
                "skeleton_style": "multi_lens",
                "suitability_policy": "conservative",
            },
        )
        sot_phase_payload_pre = parse_text_result(sot_phase)
        sot_phase_id = sot_phase_payload_pre["phase_id"]
        sot_elaboration = call_tool(
            proc,
            62,
            "run_skeleton_elaboration",
            {
                "deliberation_id": sot_id,
                "phase_id": sot_phase_id,
                "elaboration_depth": 2,
                "max_parallel": 4,
                "mode": "heuristic_scaffold",
                "score_after": True,
                "checkpoint_after": True,
                "merge_after": True,
            },
        )
        sot_phases_resource = call_tool(
            proc,
            63,
            "read_reasoning_resource",
            {"uri": f"reasoning://session/{sot_id}/skeleton-phases"},
        )
        sot_phase_resource = call_tool(
            proc,
            64,
            "read_reasoning_resource",
            {"uri": f"reasoning://session/{sot_id}/skeleton-phase/{sot_phase_id}"},
        )
        sot_audit = call_tool(
            proc,
            65,
            "export_reasoning_audit",
            {"deliberation_id": sot_id, "include_raw_thoughts": "false"},
        )
        sot_router = call_tool(
            proc,
            66,
            "reasoning_intent_router",
            {"intent": "Use skeleton-of-thought parallel branches for a multi-aspect architecture answer"},
        )
        run_mode = call_tool(
            proc,
            67,
            "run_thinking_mode",
            {
                "session_id": "smoke-run-mode-sketch",
                "mode": "Sketch",
                "intent": "Execute Sketch mode for a multi-lens architecture spec and checkpoint the result",
                "constraints": "[\"maintain cryptographic invariants\", \"mark evidence gaps\"]",
                "profile": "deep",
                "expand_count": "4",
                "beam_width": "2",
                "force": "true",
            },
        )
        feature_router = call_tool(
            proc,
            68,
            "reasoning_intent_router",
            {
                "intent": "Use Auto first and then Map mode for @reasonkit-think/features/todo to rank highest feasibility and potential impact."
            },
        )
        autopilot_map = call_tool(
            proc,
            69,
            "reasoning_autopilot",
            {
                "session_id": "smoke-autopilot-map",
                "mode": "Map",
                "intent": "Map supplied feature excerpts for feasibility and impact; do not inspect files.",
                "constraints": "- use supplied excerpts only\n- mark missing data as DATA_DEFICIT",
                "expand_count": "3",
                "beam_width": "2",
            },
        )

        expected_prompts = {
            "sequential-thinking-guidance",
            "tot-planner-guidance",
            "skeleton-of-thought-pack",
            "diverse-lens-pack",
            "verification-pack",
            "triangulation-pack",
            "decision-routing-pack",
            "hypothesis-rivalry-pack",
            "causal-modeling-pack",
            "tradeoff-analysis-pack",
            "feature-triage-workflow",
        }

        invalid_payload = parse_text_result(invalid)
        invalid_hist_payload = parse_text_result(invalid_hist)
        scored_payload = parse_text_result(scored)
        verified_payload = parse_text_result(verified)
        pipeline_payload = parse_text_result(pipeline)
        consensus_payload = parse_text_result(consensus)
        export_payload = parse_text_result(exported)
        graph_history_payload = parse_text_result(graph_history)
        harden_verify_payload = parse_text_result(harden_verify)
        harden_action_spoof_payload = parse_text_result(harden_action_spoof)
        harden_scaffold_consensus_payload = parse_text_result(harden_scaffold_consensus)
        harden_consensus_relaxed_payload = parse_text_result(harden_consensus_relaxed)
        refined_got_payload = parse_text_result(refined_got)
        resource_list_payload = parse_text_result(resources_list)
        provider_payload = parse_text_result(providers_resource)
        telemetry_payload = parse_text_result(telemetry_resource)
        rubric_payload = parse_text_result(rubric)
        added_node_payload = parse_text_result(added_node)
        algorithm_payload = parse_text_result(algorithm)
        assumption_update_payload = parse_text_result(assumption_update)
        pattern_payload = parse_text_result(pattern)
        checkpoint_payload = parse_text_result(checkpoint)
        replay_payload = parse_text_result(replay)
        convergence_payload = parse_text_result(convergence)
        memory_snapshot_payload = parse_text_result(memory_snapshot)
        tool_plan_payload = parse_text_result(tool_plan)
        quality_payload = parse_text_result(quality)
        assumptions_resource_payload = parse_text_result(assumptions_resource)
        checkpoints_resource_payload = parse_text_result(checkpoints_resource)
        patterns_resource_payload = parse_text_result(patterns_resource)
        memory_resource_payload = parse_text_result(memory_resource)
        transports_resource_payload = parse_text_result(transports_resource)
        sot_phase_payload = sot_phase_payload_pre
        sot_elaboration_payload = parse_text_result(sot_elaboration)
        sot_phases_resource_payload = parse_text_result(sot_phases_resource)
        sot_phase_resource_payload = parse_text_result(sot_phase_resource)
        sot_audit_payload = parse_text_result(sot_audit)
        sot_router_payload = parse_text_result(sot_router)
        native_thinking_modes_payload = parse_resource_text(native_thinking_modes)
        native_feature_triage_payload = parse_resource_text(native_feature_triage)
        native_tool_packs_payload = parse_resource_text(native_tool_packs)
        think_query_unavailable_payload = parse_text_result(think_query_unavailable)
        run_mode_payload = parse_text_result(run_mode)
        feature_router_payload = parse_text_result(feature_router)
        autopilot_map_payload = parse_text_result(autopilot_map)

        ok = (
            "result" in initialize
            and tools == expected_tools
            and expected_prompts.issubset(set(prompts))
            and "reasoning://thinking-modes" in native_resources
            and "reasoning://config/tool-packs" in native_resources
            and "reasoning://workflows/feature-triage" in native_resources
            and native_thinking_modes_payload.get("default_tool") == "run_thinking_mode"
            and native_thinking_modes_payload.get("default_mode") == "auto"
            and native_thinking_modes_payload.get("active_tool_pack") == "full"
            and native_tool_packs_payload.get("active") == "full"
            and native_tool_packs_payload.get("default") == "core"
            and native_tool_packs_payload.get("active_tool_count") == 47
            and think_query_unavailable.get("result", {}).get("isError", False)
            and think_query_unavailable_payload.get("code")
            == "experimental_memory_unavailable"
            and think_query_unavailable.get("result", {}).get("structuredContent")
            == think_query_unavailable_payload
            and "recommended_sequence" in native_feature_triage_payload
            and "does not read local files" in native_feature_triage_payload.get("critical_boundary", "")
            and not v1_ok.get("result", {}).get("isError", False)
            and v1_ok.get("result", {}).get("structuredContent") == parse_text_result(v1_ok)
            and not v1_clear.get("result", {}).get("isError", False)
            and invalid.get("result", {}).get("isError", False)
            and invalid_payload.get("history_length") == 0
            and len(invalid_hist_payload.get("thoughts", [])) == 0
            and len(scored_payload.get("scores", [])) > 0
            and "claim_status_summary" in verified_payload
            and "refined_node_id" in refined_got_payload
            and "route_decision" in pipeline_payload
            and "route_decision" in consensus_payload
            and "payload" in export_payload
            and graph_history_payload.get("deliberation_id") == deliberation_id
            and graph_history_payload.get("node_count", 0) >= 1
            and graph_history_payload.get("frontier")
            and "resources" in resource_list_payload
            and "reasoning://config/providers" in resource_list_payload["resources"]
            and "reasoning://config/transports" in resource_list_payload["resources"]
            and "reasoning://patterns" in resource_list_payload["resources"]
            and "reasoning://memory/sinks" in resource_list_payload["resources"]
            and "reasoning://telemetry/summary" in resource_list_payload["resources"]
            and "frontier" in parse_text_result(resources_read)
            and "edges" in parse_text_result(graph_read)
            and provider_payload.get("active_mode") == "heuristic"
            and "model_backed" in provider_payload.get("provider_boundaries", {})
            and "tool_calls" in telemetry_payload
            and telemetry_payload.get("graph_depth_max", 0) >= 1
            and rubric_payload["preset_applied"] == "analytical"
            and added_node_payload["edge_created"]["kind"] == "supports"
            and len(algorithm_payload["generated_node_ids"]) >= 1
            and not link_got.get("result", {}).get("isError", False)
            and not merge_got.get("result", {}).get("isError", False)
            and not distill_got.get("result", {}).get("isError", False)
            and assumption_payload["blocking_assumption_ids"]
            and assumption_update_payload["blocking_assumption_ids"] == []
            and pattern_payload["created_node_ids"]
            and checkpoint_payload["checkpoint"]["label"] == "smoke checkpoint"
            and replay_payload["steps"]
            and "route_decision" in convergence_payload
            and memory_snapshot_payload["status"] == "boundary_unavailable"
            and any(step["tool"] == "converge_reasoning" for step in tool_plan_payload["steps"])
            and quality_payload["total_nodes"] >= 1
            and "assumptions" in assumptions_resource_payload
            and "checkpoints" in checkpoints_resource_payload
            and "patterns" in patterns_resource_payload
            and memory_resource_payload["active_sink"] == "local_json_payload"
            and transports_resource_payload["active_transport"] == "stdio"
            and sot_phase_payload["phase_id"] == sot_phase_id
            and not sot_phase_payload["suitability"]["blocked"]
            and len(sot_phase_payload["skeleton_node_ids"]) == 4
            and sot_elaboration_payload["status"] == "COMPLETE"
            and sot_elaboration_payload["merge_node_id"]
            and sot_phases_resource_payload["phase_count"] >= 1
            and sot_phase_resource_payload["phase"]["state"] == "MERGED"
            and "skeleton_phases" in sot_audit_payload["payload"]
            and "start_skeleton_of_thought" in sot_router_payload["tool_plan"]
            and run_mode_payload["executed_mode"] == "sketch"
            and "start_skeleton_of_thought" in run_mode_payload["executed_tools"]
            and run_mode_payload["sketch"]["skeleton_node_ids"]
            and "reasoning://workflows/feature-triage" in feature_router_payload["resource_plan"]
            and "feature-triage-workflow" in feature_router_payload["prompt_plan"]
            and autopilot_map_payload["user_mode"] == "map"
            and autopilot_map_payload["verified_summary"]["data_deficit"] >= 1
            and any("run_thinking_mode" in note for note in autopilot_map_payload["notes"])
            and harden_verify_payload["claim_status_summary"]["data_deficit"] >= 1
            and harden_consensus.get("result", {}).get("isError", False)
            and not harden_policy_set.get("result", {}).get("isError", False)
            and harden_action_spoof.get("result", {}).get("isError", False)
            and harden_action_spoof_payload.get("code") == "invalid_input"
            and harden_scaffold_consensus.get("result", {}).get("isError", False)
            and harden_scaffold_consensus_payload.get("code") == "consensus_blocked"
            and "final_answer" not in harden_scaffold_consensus_payload
            and not harden_agent_node.get("result", {}).get("isError", False)
            and not alias_set.get("result", {}).get("isError", False)
            and not harden_consensus_relaxed.get("result", {}).get("isError", False)
            and "Agent-authored assessment" in harden_consensus_relaxed_payload["final_answer"]
            and "SCAFFOLD" not in harden_consensus_relaxed_payload["final_answer"]
            and "hard fail check" not in harden_consensus_relaxed_payload["final_answer"]
            and "aliases" in parse_text_result(aliases_resource)
        )

        summary = {
            "initialize_ok": "result" in initialize,
            "tools": tools,
            "prompts": prompts,
            "native_resources": native_resources,
            "native_thinking_modes_default_tool": native_thinking_modes_payload.get("default_tool"),
            "native_tool_pack": native_tool_packs_payload.get("active"),
            "think_query_error": think_query_unavailable_payload.get("code"),
            "native_feature_triage_steps": len(native_feature_triage_payload.get("recommended_sequence", [])),
            "providers_active_mode": provider_payload.get("active_mode"),
            "telemetry_graph_depth_max": telemetry_payload.get("graph_depth_max"),
            "v1_ok": not v1_ok.get("result", {}).get("isError", False),
            "invalid_v1_error": invalid.get("result", {}).get("isError"),
            "v2_deliberation_id": deliberation_id,
            "v2_scored_nodes": len(scored_payload.get("scores", [])),
            "v2_verified": verified_payload.get("claim_status_summary"),
            "v2_pipeline_route": pipeline_payload.get("route_decision"),
            "v2_consensus_route": consensus_payload.get("route_decision"),
            "v2_graph_history_nodes": graph_history_payload.get("node_count"),
            "got_rubric_preset": rubric_payload.get("preset_applied"),
            "got_added_node": added_node_payload.get("node_id"),
            "got_algorithm_nodes": len(algorithm_payload.get("generated_node_ids", [])),
            "got_quality_score": quality_payload.get("overall_quality_score"),
            "harden_data_deficit": harden_verify_payload["claim_status_summary"]["data_deficit"],
            "harden_consensus_error": harden_consensus.get("result", {}).get("isError"),
            "harden_policy_set": not harden_policy_set.get("result", {}).get("isError", False),
            "harden_action_spoof_error": harden_action_spoof.get("result", {}).get(
                "isError"
            ),
            "harden_scaffold_consensus_error": harden_scaffold_consensus.get(
                "result", {}
            ).get("isError"),
            "harden_agent_node": not harden_agent_node.get("result", {}).get("isError", False),
            "aliases_set": not alias_set.get("result", {}).get("isError", False),
            "harden_relaxed_consensus_error": harden_consensus_relaxed.get("result", {}).get("isError"),
            "harden_relaxed_consensus_route": harden_consensus_relaxed_payload.get(
                "route_decision"
            ),
            "harden_relaxed_consensus_answer": harden_consensus_relaxed_payload.get(
                "final_answer"
            ),
            "sot_phase_id": sot_phase_id,
            "sot_elaboration_status": sot_elaboration_payload.get("status"),
            "sot_router_tools": sot_router_payload.get("tool_plan"),
            "run_mode_executed_mode": run_mode_payload.get("executed_mode"),
            "run_mode_tools": run_mode_payload.get("executed_tools"),
            "run_mode_skeleton_count": len(run_mode_payload.get("sketch", {}).get("skeleton_node_ids", [])),
            "feature_router_resources": feature_router_payload.get("resource_plan"),
            "autopilot_map_mode": autopilot_map_payload.get("user_mode"),
            "status": "ok" if ok else "failed",
        }
        print(json.dumps(summary, indent=2))
        return 0 if ok else 1
    except Exception as exc:  # pragma: no cover - smoke test diagnostics
        print(
            json.dumps(
                {
                    "status": "failed",
                    "error": str(exc),
                    "server_stderr": "(stderr not captured; use RUST_LOG=file or run cargo manually)",
                },
                indent=2,
            ),
            file=sys.stderr,
        )
        return 1
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=2)


if __name__ == "__main__":
    sys.exit(main())
