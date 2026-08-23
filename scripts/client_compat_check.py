#!/usr/bin/env python3
"""Check release-binary MCP compatibility and local client config drift."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

PROTOCOL_VERSIONS = (
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    "2025-11-25",
    "2026-07-28",
)
EXPECTED_SERVER_NAME = "reasonkit-think-mcp"
TOOL_PACK_COUNTS = {"core": 13, "standard": 33, "full": 47}
VERSION_PROBE_TIMEOUT_SECONDS = 3


def send(proc: subprocess.Popen[str], payload: dict) -> None:
    proc.stdin.write(json.dumps(payload) + "\n")
    proc.stdin.flush()


def recv(proc: subprocess.Popen[str]) -> dict:
    line = proc.stdout.readline()
    if not line:
        raise RuntimeError("EOF from MCP server")
    return json.loads(line)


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
            for idx, item in enumerate(child):
                issues.extend(schema_type_issues(item, f"{path}.{key}[{idx}]"))
    return issues


def probe_protocol(binary: Path, protocol_version: str, tool_pack: str = "core") -> dict:
    env = os.environ.copy()
    env.setdefault("TMPDIR", "/tmp")
    env.setdefault("RUST_LOG", "warn")
    if tool_pack == "core":
        env.pop("REASONKIT_TOOL_PACK", None)
    else:
        env["REASONKIT_TOOL_PACK"] = tool_pack
    proc = subprocess.Popen(
        [str(binary)],
        cwd="/",
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        started = time.perf_counter()
        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": protocol_version,
                    "capabilities": {},
                    "clientInfo": {
                        "name": "reasonkit-client-compat-check",
                        "version": "1.0.0",
                    },
                },
            },
        )
        initialize = recv(proc)
        init_ms = round((time.perf_counter() - started) * 1000, 1)
        send(proc, {"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}})

        send(proc, {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        tools = recv(proc).get("result", {}).get("tools", [])
        send(proc, {"jsonrpc": "2.0", "id": 3, "method": "prompts/list", "params": {}})
        prompts = recv(proc).get("result", {}).get("prompts", [])

        schema_issues: list[str] = []
        for tool in tools:
            schema = tool.get("inputSchema") or tool.get("input_schema")
            if not isinstance(schema, dict):
                schema_issues.append(f"{tool.get('name')}: missing input schema")
            else:
                schema_issues.extend(
                    f"{tool.get('name')} {issue}" for issue in schema_type_issues(schema)
                )

        server_info = initialize.get("result", {}).get("serverInfo", {})
        return {
            "protocol": protocol_version,
            "tool_pack": tool_pack,
            "init_ms": init_ms,
            "server_name": server_info.get("name"),
            "tool_count": len(tools),
            "prompt_count": len(prompts),
            "schema_issue_count": len(schema_issues),
            "schema_issues": schema_issues[:10],
        }
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=2)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=2)


def probe_invalid_tool_pack(binary: Path) -> dict:
    env = os.environ.copy()
    env.setdefault("TMPDIR", "/tmp")
    env["RUST_LOG"] = "warn"
    env["REASONKIT_TOOL_PACK"] = "invalid-pack"
    proc = subprocess.Popen(
        [str(binary)],
        cwd="/",
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    tool_count = 0
    stderr = ""
    try:
        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": {
                        "name": "reasonkit-invalid-pack-check",
                        "version": "1.0.0",
                    },
                },
            },
        )
        recv(proc)
        send(proc, {"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}})
        send(proc, {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        tool_count = len(recv(proc).get("result", {}).get("tools", []))
    finally:
        proc.terminate()
        try:
            _, stderr = proc.communicate(timeout=2)
        except subprocess.TimeoutExpired:
            proc.kill()
            _, stderr = proc.communicate(timeout=2)
    return {
        "requested": "invalid-pack",
        "fallback_tool_count": tool_count,
        "warning_on_stderr": "invalid REASONKIT_TOOL_PACK" in stderr,
    }


def resolve_client_command(command: object) -> Path | None:
    if not isinstance(command, str) or not command.strip():
        return None

    command = command.strip()
    has_path_separator = os.sep in command or bool(os.altsep and os.altsep in command)
    if has_path_separator:
        return Path(command).expanduser().resolve()

    resolved = shutil.which(command)
    return Path(resolved).resolve() if resolved else None


def executable_version(binary: Path | None) -> str | None:
    if binary is None or not binary.is_file() or not os.access(binary, os.X_OK):
        return None
    try:
        result = subprocess.run(
            [str(binary), "--version"],
            check=False,
            capture_output=True,
            text=True,
            timeout=VERSION_PROBE_TIMEOUT_SECONDS,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if result.returncode != 0:
        return None

    first_line = result.stdout.strip().splitlines()
    if not first_line:
        return None
    prefix = f"{EXPECTED_SERVER_NAME} "
    if not first_line[0].startswith(prefix):
        return None
    return first_line[0].removeprefix(prefix).strip() or None


def same_executable(left: Path | None, right: Path) -> bool:
    if left is None or not left.exists() or not right.exists():
        return False
    try:
        return left.samefile(right)
    except OSError:
        return left.resolve() == right.resolve()


def client_config_checks(root: Path, binary: Path) -> list[dict]:
    home = Path.home()
    candidate = binary.expanduser().resolve()
    candidate_version = executable_version(candidate)
    configs = {
        "copilot-user": home / ".copilot" / "mcp-config.json",
        "copilot-workspace": root.parent / ".mcp.json",
        "cursor": home / ".cursor" / "mcp.json",
        "claude-code": home / ".claude.json",
    }
    checks: list[dict] = []
    for name, path in configs.items():
        if not path.exists():
            checks.append({"client": name, "status": "missing_config", "path": str(path)})
            continue
        try:
            data = json.loads(path.read_text())
        except json.JSONDecodeError as exc:
            checks.append({"client": name, "status": "invalid_json", "error": str(exc)})
            continue
        entry = data.get("mcpServers", {}).get("reasonkit-think")
        if not isinstance(entry, dict):
            checks.append({"client": name, "status": "missing_server"})
            continue
        command = entry.get("command")
        type_ok = entry.get("type") in ("stdio", "local")
        resolved = resolve_client_command(command)
        command_exists = bool(resolved and resolved.is_file())
        command_executable = bool(resolved and os.access(resolved, os.X_OK))
        resolved_version = executable_version(resolved)
        resolved_matches_candidate = same_executable(resolved, candidate)
        version_matches_candidate = bool(
            candidate_version
            and resolved_version
            and resolved_version == candidate_version
        )
        checks.append(
            {
                "client": name,
                "status": (
                    "ok"
                    if type_ok
                    and command_executable
                    and (resolved_matches_candidate or version_matches_candidate)
                    else "drift"
                ),
                "type": entry.get("type"),
                "configured_command": command,
                "resolved_command": str(resolved) if resolved else None,
                "command_matches_release_binary": command == str(binary),
                "resolved_matches_release_binary": resolved_matches_candidate,
                "candidate_version": candidate_version,
                "resolved_version": resolved_version,
                "version_matches_release_binary": version_matches_candidate,
                "command_exists": command_exists,
                "command_executable": command_executable,
            }
        )
    return checks


def main() -> int:
    root = Path(__file__).resolve().parent.parent
    binary = Path(os.environ.get("REASONKIT_THINK_BIN", root / "target/release/reasonkit-think-mcp"))

    result = {
        "binary": str(binary),
        "binary_exists": binary.exists(),
        "binary_executable": os.access(binary, os.X_OK),
        "protocols": [],
        "invalid_tool_pack": {},
        "client_configs": client_config_checks(root, binary),
        "status": "failed",
    }

    if result["binary_exists"] and result["binary_executable"]:
        result["protocols"] = [
            probe_protocol(binary, version, tool_pack)
            for version in PROTOCOL_VERSIONS
            for tool_pack in TOOL_PACK_COUNTS
        ]
        result["invalid_tool_pack"] = probe_invalid_tool_pack(binary)

    ok = (
        result["binary_exists"]
        and result["binary_executable"]
        and all(
            protocol["server_name"] == EXPECTED_SERVER_NAME
            and protocol["tool_count"] == TOOL_PACK_COUNTS[protocol["tool_pack"]]
            and protocol["prompt_count"] >= 8
            and protocol["schema_issue_count"] == 0
            for protocol in result["protocols"]
        )
        and all(
            check["status"] in ("ok", "missing_config")
            for check in result["client_configs"]
        )
        and result["invalid_tool_pack"].get("fallback_tool_count") == 13
        and result["invalid_tool_pack"].get("warning_on_stderr") is True
    )
    result["status"] = "ok" if ok else "failed"
    print(json.dumps(result, indent=2))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
