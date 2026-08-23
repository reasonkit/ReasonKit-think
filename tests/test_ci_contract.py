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
        self.assertIn("cargo audit --deny warnings", source)

    def test_justfile_exposes_config_only_dist_validation(self) -> None:
        source = Path("justfile").read_text(encoding="utf-8")
        self.assertIn("dist-check:", source)
        self.assertIn(
            "dist manifest --artifacts=local --output-format=json --no-local-paths",
            source,
        )

    def test_justfile_exposes_package_registry_and_dist_release_gates(self) -> None:
        source = Path("justfile").read_text(encoding="utf-8")
        self.assertIn("package-check:", source)
        self.assertIn(
            'CARGO_TARGET_DIR="{{ justfile_directory() }}/target/package-check" cargo package --locked',
            source,
        )
        self.assertIn("registry-check:", source)
        self.assertIn("uvx --from check-jsonschema==0.38.0", source)
        self.assertIn(
            "ci: check eval audit package-check registry-check dist-check",
            source,
        )

    def test_ci_runs_explicit_rust_python_and_runtime_contract_gates(self) -> None:
        source = Path(".github/workflows/ci.yml").read_text(encoding="utf-8")
        self.assertIn("cargo test", source)
        self.assertIn("Contract unit tests", source)
        self.assertIn("MCP contract evaluations", source)
        self.assertIn("run: cargo audit --deny warnings", source)

    def test_ci_enforces_pinned_package_registry_and_dist_checks(self) -> None:
        source = Path(".github/workflows/ci.yml").read_text(encoding="utf-8")
        self.assertIn(
            "run: CARGO_TARGET_DIR=target/package-check cargo package --locked",
            source,
        )
        self.assertIn(
            "uses: astral-sh/setup-uv@c771a70e6277c0a99b617c7a806ffedaca235ff9",
            source,
        )
        self.assertIn('version: "0.12.1"', source)
        self.assertIn("uvx --from check-jsonschema==0.38.0", source)
        self.assertIn(
            "run: cargo install cargo-dist --version 0.32.0 --locked",
            source,
        )
        self.assertIn(
            "dist manifest --artifacts=local --output-format=json --no-local-paths",
            source,
        )

    def test_audit_warning_cleanup_is_tracked(self) -> None:
        path = Path("docs/dependency-audit.md")
        if not path.is_file():
            self.fail("docs/dependency-audit.md must track the warning-clean boundary")
        source = path.read_text(encoding="utf-8")
        self.assertIn("reasonkit-mem", source)
        self.assertIn("experimental_memory_unavailable", source)
        self.assertIn("cargo audit --deny warnings", source)

    def test_contributor_audit_copy_matches_the_zero_warning_gate(self) -> None:
        source = Path("CONTRIBUTING.md").read_text(encoding="utf-8")
        self.assertNotIn("known warning debt", source)
        self.assertIn("zero-warning baseline", source)


if __name__ == "__main__":
    unittest.main()
