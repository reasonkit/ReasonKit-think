from pathlib import Path
import unittest


class CiContractTests(unittest.TestCase):
    def test_justfile_exposes_unit_eval_and_audit_gates(self) -> None:
        source = Path("justfile").read_text(encoding="utf-8")
        self.assertIn("unit:", source)
        self.assertIn("eval:", source)
        self.assertIn("audit:", source)
        self.assertIn("python3 -m unittest discover", source)
        self.assertIn("evals/run_contract_evals.py", source)
        self.assertIn("    cargo audit\n", source)
        self.assertNotIn("cargo audit --deny", source)

    def test_justfile_exposes_config_only_dist_validation(self) -> None:
        source = Path("justfile").read_text(encoding="utf-8")
        self.assertIn("dist-check:", source)
        self.assertIn(
            "dist manifest --artifacts=local --output-format=json --no-local-paths",
            source,
        )

    def test_ci_runs_explicit_rust_python_and_runtime_contract_gates(self) -> None:
        source = Path(".github/workflows/ci.yml").read_text(encoding="utf-8")
        self.assertIn("cargo test", source)
        self.assertIn("Contract unit tests", source)
        self.assertIn("MCP contract evaluations", source)
        self.assertIn("run: cargo audit\n", source)
        self.assertNotIn("cargo audit --deny", source)

    def test_audit_warning_debt_is_tracked(self) -> None:
        path = Path("docs/dependency-audit.md")
        if not path.is_file():
            self.fail("docs/dependency-audit.md must track allowed warning debt")
        source = path.read_text(encoding="utf-8")
        self.assertIn("reasonkit-mem", source)
        self.assertIn("8 transitive warnings", source)
        self.assertIn("cargo audit", source)


if __name__ == "__main__":
    unittest.main()
