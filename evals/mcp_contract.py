from __future__ import annotations

import json
from pathlib import Path
from typing import Any


CONTRACT_PATH = Path(__file__).with_name("tool-packs.json")
EXPECTED_PACK_COUNTS = {"core": 13, "standard": 33, "full": 47}


def load_contract(path: Path | None = None) -> dict[str, Any]:
    return json.loads((path or CONTRACT_PATH).read_text(encoding="utf-8"))


def validate_contract(contract: dict[str, Any]) -> list[str]:
    issues: list[str] = []
    packs = contract.get("toolPacks")
    if not isinstance(packs, dict):
        return ["toolPacks must be an object"]

    if contract.get("schemaVersion") != 1:
        issues.append("schemaVersion must be 1")
    if contract.get("defaultToolPack") != "core":
        issues.append("defaultToolPack must be core")
    if set(packs) != set(EXPECTED_PACK_COUNTS):
        issues.append("toolPacks must contain exactly core, standard, and full")

    for name, expected_count in EXPECTED_PACK_COUNTS.items():
        tools = packs.get(name)
        if not isinstance(tools, list) or not all(isinstance(tool, str) for tool in tools):
            issues.append(f"{name} must be a list of tool names")
            continue
        if len(tools) != expected_count:
            issues.append(f"{name} must contain exactly {expected_count} tools")
        if tools != sorted(tools):
            issues.append(f"{name} must use lexical router order")
        if len(tools) != len(set(tools)):
            issues.append(f"{name} contains duplicate tools")

    if all(isinstance(packs.get(name), list) for name in EXPECTED_PACK_COUNTS):
        if not set(packs["core"]).issubset(packs["standard"]):
            issues.append("core must be a subset of standard")
        if not set(packs["standard"]).issubset(packs["full"]):
            issues.append("standard must be a subset of full")

    versions = contract.get("protocolVersions")
    if not isinstance(versions, list) or len(versions) != len(set(versions or [])):
        issues.append("protocolVersions must be a unique list")
    return issues


def validate_tool_surface(
    contract: dict[str, Any], pack: str, tools: list[dict[str, Any] | str]
) -> list[str]:
    expected = contract["toolPacks"][pack]
    actual = [tool if isinstance(tool, str) else tool.get("name") for tool in tools]
    actual_names = [name for name in actual if isinstance(name, str)]
    issues: list[str] = []

    missing = sorted(set(expected) - set(actual_names))
    unexpected = sorted(set(actual_names) - set(expected))
    if missing:
        issues.append(f"{pack} missing tools: {', '.join(missing)}")
    if unexpected:
        issues.append(f"{pack} unexpected tools: {', '.join(unexpected)}")
    if actual_names != sorted(actual_names):
        issues.append(f"{pack} tool list is not in lexical router order")
    if not missing and not unexpected and actual_names != expected:
        issues.append(f"{pack} tool order differs from the exact contract")
    return issues


def schema_type_issues(schema: object, path: str = "$") -> list[str]:
    issues: list[str] = []
    if not isinstance(schema, dict):
        return issues

    requires_type = any(
        key in schema
        for key in (
            "properties",
            "additionalProperties",
            "items",
            "anyOf",
            "oneOf",
            "allOf",
            "enum",
            "const",
        )
    )
    if requires_type and "type" not in schema and "$ref" not in schema:
        issues.append(f"{path}: missing type")

    for key, child in schema.items():
        if isinstance(child, dict):
            issues.extend(schema_type_issues(child, f"{path}.{key}"))
        elif isinstance(child, list):
            for index, item in enumerate(child):
                issues.extend(schema_type_issues(item, f"{path}.{key}[{index}]"))
    return issues


def tool_result_is_error(response: dict[str, Any]) -> bool:
    result = response.get("result")
    if not isinstance(result, dict):
        return "error" in response
    return result.get("isError") is True or result.get("is_error") is True


def tool_payload(response: dict[str, Any]) -> dict[str, Any]:
    result = response.get("result", {})
    if not isinstance(result, dict):
        return {}
    structured = result.get("structuredContent") or result.get("structured_content")
    if isinstance(structured, dict):
        return structured
    for item in result.get("content", []):
        if isinstance(item, dict) and isinstance(item.get("text"), str):
            try:
                payload = json.loads(item["text"])
            except json.JSONDecodeError:
                continue
            if isinstance(payload, dict):
                return payload
    return {}


def evaluate_fail_closed(
    *,
    evidence_free_update: dict[str, Any],
    checkpoint: dict[str, Any],
    consensus: dict[str, Any],
    unknown_stage: dict[str, Any],
) -> dict[str, Any]:
    update_payload = tool_payload(evidence_free_update)
    update_assumption = update_payload.get("assumption", {})
    update_blocked = tool_result_is_error(evidence_free_update) or (
        isinstance(update_assumption, dict)
        and update_assumption.get("status") != "verified"
        and bool(update_payload.get("blocking_assumption_ids"))
    )

    checkpoint_payload = tool_payload(checkpoint).get("checkpoint", {})
    checkpoint_blocked = (
        isinstance(checkpoint_payload, dict)
        and checkpoint_payload.get("route_decision")
        in {"GATHER_MORE_EVIDENCE", "DEFER_TO_HUMAN", "REJECT_CURRENT_PLAN"}
        and bool(checkpoint_payload.get("blocking_gaps"))
    )
    checks = {
        "evidence_free_verification_blocked": update_blocked,
        "critical_checkpoint_blocked": checkpoint_blocked,
        "consensus_blocked": tool_result_is_error(consensus),
        "unknown_pipeline_stage_rejected": tool_result_is_error(unknown_stage),
    }
    return {"passed": all(checks.values()), "checks": checks}


def matrix_jobs(
    contract: dict[str, Any],
    packs: list[str] | None = None,
    protocols: list[str] | None = None,
) -> list[tuple[str, str]]:
    selected_packs = packs or list(contract["toolPacks"])
    selected_protocols = protocols or contract["protocolVersions"]
    unknown_packs = sorted(set(selected_packs) - set(contract["toolPacks"]))
    unknown_protocols = sorted(
        set(selected_protocols) - set(contract["protocolVersions"])
    )
    if unknown_packs or unknown_protocols:
        raise ValueError(
            f"unknown packs={unknown_packs!r} protocols={unknown_protocols!r}"
        )
    return [
        (pack, protocol)
        for pack in selected_packs
        for protocol in selected_protocols
    ]


def validate_runtime_probe(
    contract: dict[str, Any],
    *,
    pack: str,
    protocol: str,
    initialize: dict[str, Any],
    tools: list[dict[str, Any]],
) -> list[str]:
    issues: list[str] = []
    result = initialize.get("result")
    if not isinstance(result, dict):
        return [f"{pack}/{protocol}: initialization failed"]

    server_info = result.get("serverInfo") or result.get("server_info")
    server_name = server_info.get("name") if isinstance(server_info, dict) else None
    if server_name != "reasonkit-think-mcp":
        issues.append(
            f"{pack}/{protocol}: server name is {server_name!r}, expected 'reasonkit-think-mcp'"
        )

    negotiated = result.get("protocolVersion") or result.get("protocol_version")
    if negotiated != protocol:
        issues.append(
            f"{pack}/{protocol}: negotiated {negotiated!r}, expected {protocol!r}"
        )

    issues.extend(validate_tool_surface(contract, pack, tools))
    for tool in tools:
        name = tool.get("name", "<unnamed>")
        schema = tool.get("inputSchema") or tool.get("input_schema")
        if not isinstance(schema, dict):
            issues.append(f"{pack}/{protocol}: {name} missing input schema")
            continue
        issues.extend(
            f"{pack}/{protocol}: {name} {issue}"
            for issue in schema_type_issues(schema)
        )
    return issues
