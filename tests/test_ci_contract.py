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

    def test_ci_runs_explicit_rust_python_and_runtime_contract_gates(self) -> None:
        source = Path(".github/workflows/ci.yml").read_text(encoding="utf-8")
        self.assertIn("cargo test", source)
        self.assertIn("Contract unit tests", source)
        self.assertIn("MCP contract evaluations", source)
        self.assertIn("cargo audit --deny unsound --deny yanked", source)


if __name__ == "__main__":
    unittest.main()
