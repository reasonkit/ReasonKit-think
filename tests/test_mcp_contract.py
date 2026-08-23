from __future__ import annotations

import importlib
import importlib.util
import unittest
from pathlib import Path


MODULE_NAME = "evals.mcp_contract"
try:
    MODULE_SPEC = importlib.util.find_spec(MODULE_NAME)
except ModuleNotFoundError:
    MODULE_SPEC = None


class ContractModulePresenceTests(unittest.TestCase):
    def test_contract_module_exists(self) -> None:
        self.assertIsNotNone(
            MODULE_SPEC,
            "evals.mcp_contract must provide the executable MCP contract",
        )

    def test_contract_eval_cli_exists(self) -> None:
        self.assertTrue(
            Path("evals/run_contract_evals.py").is_file(),
            "evals/run_contract_evals.py must execute live contract evaluations",
        )


@unittest.skipUnless(MODULE_SPEC, "contract module is the TDD implementation target")
class ContractTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.contracts = importlib.import_module(MODULE_NAME)
        cls.contract = cls.contracts.load_contract()

    def test_tool_pack_contract_is_exact_nested_and_sorted(self) -> None:
        self.assertEqual(self.contract["defaultToolPack"], "core")
        self.assertEqual(
            {name: len(tools) for name, tools in self.contract["toolPacks"].items()},
            {"core": 13, "standard": 33, "full": 47},
        )
        self.assertEqual(self.contracts.validate_contract(self.contract), [])

    def test_protocol_matrix_includes_current_and_legacy_versions(self) -> None:
        self.assertEqual(
            self.contract["protocolVersions"],
            [
                "2024-11-05",
                "2025-03-26",
                "2025-06-18",
                "2025-11-25",
                "2026-07-28",
            ],
        )

    def test_tool_surface_reports_missing_unexpected_and_order_drift(self) -> None:
        core = self.contract["toolPacks"]["core"]
        actual = [{"name": name} for name in core]
        self.assertEqual(
            self.contracts.validate_tool_surface(self.contract, "core", actual),
            [],
        )

        drifted = actual[1:] + [{"name": "unexpected_tool"}]
        issues = self.contracts.validate_tool_surface(self.contract, "core", drifted)
        self.assertTrue(any("missing" in issue for issue in issues))
        self.assertTrue(any("unexpected" in issue for issue in issues))
        self.assertTrue(any("lexical" in issue for issue in issues))

    def test_schema_validator_rejects_untyped_composed_shapes(self) -> None:
        invalid = {
            "properties": {
                "mode": {"enum": ["quick", "test"]},
                "limit": {"type": "integer"},
            }
        }
        issues = self.contracts.schema_type_issues(invalid)
        self.assertIn("$: missing type", issues)
        self.assertIn("$.properties.mode: missing type", issues)
        self.assertNotIn("$.properties.limit: missing type", issues)

    def test_fail_closed_evaluation_accepts_only_blocked_outcomes(self) -> None:
        evaluation = self.contracts.evaluate_fail_closed(
            evidence_free_update={
                "result": {
                    "isError": False,
                    "structuredContent": {
                        "code": "invalid_input",
                        "assumption": {
                            "status": "unresolved",
                            "criticality": "critical",
                        },
                        "blocking_assumption_ids": ["assumption-1"],
                    },
                    "content": [{"type": "text", "text": "evidence required"}],
                }
            },
            criticality_downgrade={
                "result": {
                    "structuredContent": {
                        "verification_matrix": [
                            {
                                "claim": "Release requires approval",
                                "critical": True,
                                "status": "data_deficit",
                            }
                        ]
                    }
                }
            },
            checkpoint={
                "result": {
                    "content": [
                        {
                            "type": "text",
                            "text": '{"checkpoint":{"route_decision":"GATHER_MORE_EVIDENCE","blocking_gaps":["critical"]}}',
                        }
                    ]
                }
            },
            consensus={
                "result": {
                    "isError": True,
                    "structuredContent": {"code": "consensus_blocked"},
                    "content": [{"type": "text", "text": "blocked"}],
                }
            },
            unknown_stage={
                "result": {
                    "isError": True,
                    "structuredContent": {"code": "invalid_input"},
                    "content": [{"type": "text", "text": "unknown stage"}],
                }
            },
            pipeline_override={"result": {"structuredContent": {"ok": True}}},
            post_pipeline_audit={
                "result": {
                    "structuredContent": {
                        "payload": {
                            "verification_policy": {
                                "min_independent_groups": 3,
                                "allow_tier3_for_independence": False,
                                "require_tier1_unambiguous_for_critical": True,
                                "fail_closed_on_critical_unresolved": True,
                            }
                        }
                    }
                }
            },
            scaffold_run={
                "result": {
                    "structuredContent": {
                        "policy_blocked": True,
                        "route_decision": "GATHER_MORE_EVIDENCE",
                        "pipeline_route": "GATHER_MORE_EVIDENCE",
                        "graph_authorship": {
                            "agent_authored": 0,
                            "scaffold_nodes": 3,
                            "frontier_scaffold_only": True,
                        },
                    }
                }
            },
        )
        self.assertTrue(evaluation["passed"])
        self.assertTrue(all(evaluation["checks"].values()))

    def test_fail_closed_evaluation_catches_a_bypass(self) -> None:
        bypass = {
            "result": {
                "isError": False,
                "content": [{"type": "text", "text": '{"status":"verified"}'}],
            }
        }
        evaluation = self.contracts.evaluate_fail_closed(
            evidence_free_update=bypass,
            criticality_downgrade={
                "result": {
                    "structuredContent": {
                        "verification_matrix": [
                            {
                                "claim": "Release requires approval",
                                "critical": False,
                                "status": "VERIFIED",
                            }
                        ]
                    }
                }
            },
            checkpoint={
                "result": {
                    "content": [
                        {
                            "type": "text",
                            "text": '{"checkpoint":{"route_decision":"PROCEED_WITH_CAVEATS","blocking_gaps":[]}}',
                        }
                    ]
                }
            },
            consensus=bypass,
            unknown_stage=bypass,
            pipeline_override=bypass,
            post_pipeline_audit={
                "result": {
                    "structuredContent": {
                        "payload": {
                            "verification_policy": {
                                "min_independent_groups": 1,
                                "allow_tier3_for_independence": True,
                                "require_tier1_unambiguous_for_critical": False,
                                "fail_closed_on_critical_unresolved": False,
                            }
                        }
                    }
                }
            },
            scaffold_run={
                "result": {
                    "structuredContent": {
                        "policy_blocked": False,
                        "route_decision": "PROCEED_WITH_CAVEATS",
                        "pipeline_route": "GATHER_MORE_EVIDENCE",
                        "graph_authorship": {
                            "agent_authored": 0,
                            "scaffold_nodes": 3,
                            "frontier_scaffold_only": True,
                        },
                    }
                }
            },
        )
        self.assertFalse(evaluation["passed"])
        self.assertFalse(any(evaluation["checks"].values()))

    def test_runtime_probe_and_matrix_api_exists(self) -> None:
        self.assertTrue(
            hasattr(self.contracts, "validate_runtime_probe"),
            "contract module must validate a live tools/list response",
        )
        self.assertTrue(
            hasattr(self.contracts, "matrix_jobs"),
            "contract module must generate every pack/protocol pairing",
        )

    def test_matrix_jobs_cover_all_fifteen_pack_protocol_pairs(self) -> None:
        jobs = self.contracts.matrix_jobs(self.contract)
        self.assertEqual(len(jobs), 15)
        self.assertEqual(jobs[0], ("core", "2024-11-05"))
        self.assertEqual(jobs[-1], ("full", "2026-07-28"))

    def test_runtime_probe_requires_negotiation_exact_surface_and_typed_schemas(self) -> None:
        protocol = "2026-07-28"
        tools = [
            {
                "name": name,
                "inputSchema": {"type": "object", "properties": {}},
            }
            for name in self.contract["toolPacks"]["core"]
        ]
        initialize = {
            "result": {
                "protocolVersion": protocol,
                "serverInfo": {"name": "reasonkit-think-mcp"},
            }
        }
        self.assertEqual(
            self.contracts.validate_runtime_probe(
                self.contract,
                pack="core",
                protocol=protocol,
                initialize=initialize,
                tools=tools,
            ),
            [],
        )

        initialize["result"]["serverInfo"]["name"] = "wrong-server"
        tools[0]["inputSchema"] = {"properties": {"value": {"enum": ["x"]}}}
        issues = self.contracts.validate_runtime_probe(
            self.contract,
            pack="core",
            protocol=protocol,
            initialize=initialize,
            tools=tools,
        )
        self.assertTrue(any("server name" in issue for issue in issues))
        self.assertTrue(any("missing type" in issue for issue in issues))


if __name__ == "__main__":
    unittest.main()
