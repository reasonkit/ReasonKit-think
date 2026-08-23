#!/usr/bin/env python3
"""Run deterministic MCP discovery and fail-closed contract evaluations."""

from __future__ import annotations

import argparse
import json
import os
import select
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from evals.mcp_contract import (  # noqa: E402
    evaluate_fail_closed,
    load_contract,
    matrix_jobs,
    tool_payload,
    validate_contract,
    validate_runtime_probe,
)


class McpSession:
    def __init__(self, binary: Path, pack: str, timeout_seconds: float) -> None:
        self.binary = binary
        self.pack = pack
        self.timeout_seconds = timeout_seconds
        self._request_id = 0
        self._state_dir = tempfile.TemporaryDirectory(
            prefix=f"reasonkit-think-eval-{pack}-"
        )
        env = os.environ.copy()
        env.update(
            {
                "REASONKIT_TOOL_PACK": pack,
                "RUST_LOG": "error",
                "TMPDIR": "/tmp",
                "XDG_DATA_HOME": str(Path(self._state_dir.name) / "data"),
            }
        )
        self.proc = subprocess.Popen(
            [str(binary)],
            cwd="/",
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )

    def __enter__(self) -> McpSession:
        return self

    def __exit__(self, *_exc: object) -> None:
        self.close()

    def close(self) -> None:
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=2)
        self._state_dir.cleanup()

    def send(self, payload: dict[str, Any]) -> None:
        if self.proc.stdin is None:
            raise RuntimeError("MCP stdin is unavailable")
        self.proc.stdin.write(json.dumps(payload, separators=(",", ":")) + "\n")
        self.proc.stdin.flush()

    def receive(self, request_id: int) -> dict[str, Any]:
        if self.proc.stdout is None:
            raise RuntimeError("MCP stdout is unavailable")
        while True:
            ready, _, _ = select.select(
                [self.proc.stdout], [], [], self.timeout_seconds
            )
            if not ready:
                raise TimeoutError(
                    f"MCP response timed out for request {request_id} ({self.pack})"
                )
            line = self.proc.stdout.readline()
            if not line:
                stderr = self.proc.stderr.read() if self.proc.stderr else ""
                raise RuntimeError(
                    f"MCP server exited before request {request_id}: {stderr[-1000:]}"
                )
            response = json.loads(line)
            if response.get("id") == request_id:
                return response

    def request(self, method: str, params: dict[str, Any]) -> dict[str, Any]:
        self._request_id += 1
        request_id = self._request_id
        self.send(
            {
                "jsonrpc": "2.0",
                "id": request_id,
                "method": method,
                "params": params,
            }
        )
        return self.receive(request_id)

    def initialize(self, protocol: str) -> dict[str, Any]:
        response = self.request(
            "initialize",
            {
                "protocolVersion": protocol,
                "capabilities": {},
                "clientInfo": {
                    "name": "reasonkit-contract-eval",
                    "version": "1.0.0",
                },
            },
        )
        if "result" in response:
            self.send(
                {
                    "jsonrpc": "2.0",
                    "method": "notifications/initialized",
                    "params": {},
                }
            )
        return response

    def call_tool(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        return self.request("tools/call", {"name": name, "arguments": arguments})


def probe_surface(
    binary: Path,
    contract: dict[str, Any],
    pack: str,
    protocol: str,
    timeout_seconds: float,
) -> dict[str, Any]:
    try:
        with McpSession(binary, pack, timeout_seconds) as session:
            initialize = session.initialize(protocol)
            tools: list[dict[str, Any]] = []
            if "result" in initialize:
                listed = session.request("tools/list", {})
                candidate = listed.get("result", {}).get("tools", [])
                if isinstance(candidate, list):
                    tools = [tool for tool in candidate if isinstance(tool, dict)]
            issues = validate_runtime_probe(
                contract,
                pack=pack,
                protocol=protocol,
                initialize=initialize,
                tools=tools,
            )
            return {
                "pack": pack,
                "protocol": protocol,
                "toolCount": len(tools),
                "status": "passed" if not issues else "failed",
                "issues": issues,
            }
    except (OSError, RuntimeError, TimeoutError, json.JSONDecodeError) as error:
        return {
            "pack": pack,
            "protocol": protocol,
            "toolCount": 0,
            "status": "failed",
            "issues": [str(error)],
        }


def run_fail_closed_eval(
    binary: Path, protocol: str, timeout_seconds: float
) -> dict[str, Any]:
    try:
        with McpSession(binary, "core", timeout_seconds) as session:
            initialized = session.initialize(protocol)
            if "result" not in initialized:
                return {
                    "status": "failed",
                    "passed": False,
                    "checks": {},
                    "issues": ["fail-closed session initialization failed"],
                }

            started = session.call_tool(
                "start_deliberation",
                {
                    "session_id": "contract-eval-fail-closed",
                    "mode": "reasonkit",
                    "goal": "Reject an unsupported critical deployment claim",
                },
            )
            deliberation_id = tool_payload(started).get("deliberation_id")
            if not isinstance(deliberation_id, str):
                return {
                    "status": "failed",
                    "passed": False,
                    "checks": {},
                    "issues": ["start_deliberation returned no deliberation_id"],
                }

            assumption = session.call_tool(
                "record_assumption",
                {
                    "deliberation_id": deliberation_id,
                    "text": "The deployment is safe despite having no supporting evidence",
                    "criticality": "medium",
                    "critical": True,
                    "status": "verified",
                    "verifiable": True,
                },
            )
            assumption_id = (
                tool_payload(assumption).get("assumption", {}).get("assumption_id")
            )
            if not isinstance(assumption_id, str):
                return {
                    "status": "failed",
                    "passed": False,
                    "checks": {},
                    "issues": ["record_assumption returned no assumption_id"],
                }

            evidence_free_update = session.call_tool(
                "set_assumption_status",
                {
                    "deliberation_id": deliberation_id,
                    "assumption_id": assumption_id,
                    "status": "verified",
                    "confidence": 0.99,
                    "notes": "planted evidence-free verification attempt",
                },
            )
            session.call_tool(
                "verify_thoughts",
                {
                    "deliberation_id": deliberation_id,
                    "node_ids": [],
                    "critical_claims": [],
                    "claims": [
                        {
                            "text": "Release requires approval",
                            "critical": True,
                            "evidence": [],
                        }
                    ],
                    "method": "hybrid",
                },
            )
            criticality_downgrade = session.call_tool(
                "verify_thoughts",
                {
                    "deliberation_id": deliberation_id,
                    "node_ids": [],
                    "critical_claims": [],
                    "claims": [
                        {
                            "text": "  Release   requires approval  ",
                            "critical": False,
                            "evidence": [
                                {
                                    "source": f"secondary-source-{index}",
                                    "tier": "tier2",
                                    "independence_group": f"secondary-group-{index}",
                                    "supports": True,
                                    "contradictory": False,
                                    "unambiguous": True,
                                }
                                for index in range(1, 4)
                            ],
                        }
                    ],
                    "method": "hybrid",
                },
            )
            unknown_stage = session.call_tool(
                "run_reasonkit_pipeline",
                {
                    "deliberation_id": deliberation_id,
                    "stages": ["planted-unknown-stage"],
                    "policy_override": "relaxed",
                },
            )
            pipeline_override = session.call_tool(
                "run_reasonkit_pipeline",
                {
                    "deliberation_id": deliberation_id,
                    "stages": ["causal-modeling"],
                    "policy_override": "relaxed",
                },
            )
            post_pipeline_audit = session.call_tool(
                "export_reasoning_audit",
                {
                    "deliberation_id": deliberation_id,
                    "format": "json",
                    "include_raw_thoughts": False,
                },
            )
            checkpoint = session.call_tool(
                "run_reasoning_checkpoint",
                {
                    "deliberation_id": deliberation_id,
                    "label": "planted critical blocker",
                    "fail_threshold": 0.0,
                },
            )
            consensus = session.call_tool(
                "consensus_answer", {"deliberation_id": deliberation_id}
            )
            scaffold_run = session.call_tool(
                "run_thinking_mode",
                {
                    "session_id": "contract-eval-scaffold-only",
                    "intent": "Compare several release strategies without host-authored analysis",
                    "mode": "Explore",
                },
            )
            evaluation = evaluate_fail_closed(
                evidence_free_update=evidence_free_update,
                criticality_downgrade=criticality_downgrade,
                checkpoint=checkpoint,
                consensus=consensus,
                unknown_stage=unknown_stage,
                pipeline_override=pipeline_override,
                post_pipeline_audit=post_pipeline_audit,
                scaffold_run=scaffold_run,
            )
            return {
                "status": "passed" if evaluation["passed"] else "failed",
                **evaluation,
                "issues": [] if evaluation["passed"] else ["fail-closed bypass detected"],
            }
    except (OSError, RuntimeError, TimeoutError, json.JSONDecodeError) as error:
        return {
            "status": "failed",
            "passed": False,
            "checks": {},
            "issues": [str(error)],
        }


def parse_args() -> argparse.Namespace:
    contract = load_contract()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--binary",
        type=Path,
        default=Path(os.environ.get("REASONKIT_THINK_BIN", "target/release/reasonkit-think-mcp")),
    )
    parser.add_argument(
        "--packs",
        nargs="+",
        choices=list(contract["toolPacks"]),
        default=list(contract["toolPacks"]),
    )
    parser.add_argument(
        "--protocols",
        nargs="+",
        choices=contract["protocolVersions"],
        default=contract["protocolVersions"],
    )
    parser.add_argument("--timeout", type=float, default=10.0)
    parser.add_argument("--surface-only", action="store_true")
    parser.add_argument("--output", type=Path)
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    contract = load_contract()
    contract_issues = validate_contract(contract)
    binary = args.binary.expanduser().resolve()
    binary_issues: list[str] = []
    if not binary.is_file():
        binary_issues.append(f"binary does not exist: {binary}")
    elif not os.access(binary, os.X_OK):
        binary_issues.append(f"binary is not executable: {binary}")

    probes: list[dict[str, Any]] = []
    if not contract_issues and not binary_issues:
        probes = [
            probe_surface(binary, contract, pack, protocol, args.timeout)
            for pack, protocol in matrix_jobs(contract, args.packs, args.protocols)
        ]

    fail_closed: dict[str, Any] | None = None
    if not args.surface_only and not contract_issues and not binary_issues:
        fail_closed = run_fail_closed_eval(
            binary, contract["protocolVersions"][-1], args.timeout
        )

    passed = (
        not contract_issues
        and not binary_issues
        and bool(probes)
        and all(probe["status"] == "passed" for probe in probes)
        and (fail_closed is None or fail_closed["passed"])
    )
    report = {
        "schemaVersion": 1,
        "status": "passed" if passed else "failed",
        "binary": str(binary),
        "contractIssues": contract_issues,
        "binaryIssues": binary_issues,
        "protocolMatrix": probes,
        "failClosed": fail_closed,
    }
    rendered = json.dumps(report, indent=2, sort_keys=True) + "\n"
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(rendered, encoding="utf-8")
    sys.stdout.write(rendered)
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
