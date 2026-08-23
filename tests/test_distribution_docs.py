from __future__ import annotations

import json
import shutil
import subprocess
import tomllib
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parent.parent


class DistributionDocsTests(unittest.TestCase):
    def test_release_metadata_and_crate_boundary_are_synchronized(self) -> None:
        cargo = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        registry = json.loads((ROOT / "server.json").read_text(encoding="utf-8"))
        package = cargo["package"]

        self.assertEqual(package["version"], "0.2.0")
        self.assertEqual(package["version"], registry["version"])
        self.assertNotIn("exclude", package)
        self.assertEqual(
            package["include"],
            [
                "/src/**",
                "/Cargo.toml",
                "/Cargo.lock",
                "/README.md",
                "/CHANGELOG.md",
                "/LICENSE",
            ],
        )

    @unittest.skipUnless(shutil.which("cargo"), "cargo is not installed")
    def test_packaged_file_set_excludes_internal_project_material(self) -> None:
        result = subprocess.run(
            ["cargo", "package", "--list", "--allow-dirty", "--locked"],
            cwd=ROOT,
            check=False,
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

        allowed_root_files = {
            ".cargo_vcs_info.json",
            "CHANGELOG.md",
            "Cargo.lock",
            "Cargo.toml",
            "Cargo.toml.orig",
            "LICENSE",
            "README.md",
        }
        unexpected = [
            path
            for path in result.stdout.splitlines()
            if path not in allowed_root_files and not path.startswith("src/")
        ]
        self.assertEqual(unexpected, [])

    def test_readme_has_truthful_path_first_golden_path(self) -> None:
        readme = (ROOT / "README.md").read_text(encoding="utf-8")
        self.assertIn("## Quick start", readme)
        self.assertNotIn("Five-minute path", readme)
        self.assertNotIn("tracked warnings stay visible", readme)
        self.assertIn("deny vulnerabilities and advisory warnings", readme)
        self.assertIn(
            "mcp-name: io.github.reasonkit/reasonkit-think",
            readme,
        )
        self.assertIn("crates.io/crates/reasonkit-think-mcp", readme)
        self.assertNotIn('crates.io/crates/reasonkit-think"', readme)
        self.assertNotIn("ABSOLUTE PATH", readme)
        self.assertIn('"command": "reasonkit-think-mcp"', readme)
        self.assertIn("compatibility escape hatch", readme)
        self.assertIn("not yet a live Registry record", readme)
        self.assertIn("cargo install --locked --path .", readme)
        self.assertIn("after v0.2.0 publication", readme)
        self.assertIn(
            "cargo install --locked --version 0.2.0 reasonkit-think-mcp",
            readme,
        )

        sequence = [
            "run_thinking_mode",
            "add_thought_node",
            "verify_thoughts",
            "run_reasoning_checkpoint",
            "consensus_answer",
            "export_reasoning_audit",
        ]
        positions = [readme.index(name) for name in sequence]
        self.assertEqual(positions, sorted(positions))

    def test_client_docs_and_examples_use_path_commands(self) -> None:
        client_docs = list((ROOT / "docs" / "clients").glob("*.md"))
        self.assertTrue(client_docs)
        for path in client_docs:
            source = path.read_text(encoding="utf-8")
            self.assertNotIn("/ABSOLUTE/PATH", source, path.name)
            self.assertIn("reasonkit-think-mcp", source, path.name)

        configs = list((ROOT / "examples" / "client-configs").glob("*.json"))
        self.assertTrue(configs)
        for path in configs:
            payload = json.loads(path.read_text(encoding="utf-8"))
            rendered = json.dumps(payload)
            self.assertNotIn("/absolute/path", rendered, path.name)
            self.assertIn("reasonkit-think-mcp", rendered, path.name)

    def test_registry_manifest_targets_the_release_candidate(self) -> None:
        path = ROOT / "server.json"
        if not path.is_file():
            self.fail("server.json must exist")
        manifest = json.loads(path.read_text(encoding="utf-8"))
        self.assertEqual(
            manifest["$schema"],
            "https://static.modelcontextprotocol.io/schemas/2025-12-11/server.schema.json",
        )
        self.assertEqual(manifest["name"], "io.github.reasonkit/reasonkit-think")
        self.assertEqual(manifest["version"], "0.2.0")
        self.assertEqual(
            manifest["packages"],
            [
                {
                    "registryType": "cargo",
                    "identifier": "reasonkit-think-mcp",
                    "version": "0.2.0",
                    "transport": {"type": "stdio"},
                }
            ],
        )

    def test_cargo_dist_bootstrap_is_config_only(self) -> None:
        path = ROOT / "dist-workspace.toml"
        if not path.is_file():
            self.fail("dist-workspace.toml must exist")
        config = tomllib.loads(path.read_text(encoding="utf-8"))
        self.assertEqual(config["dist"]["cargo-dist-version"], "0.32.0")
        self.assertEqual(config["dist"]["ci"], [])
        self.assertEqual(config["dist"]["hosting"], ["github"])
        self.assertFalse((ROOT / ".github" / "workflows" / "release.yml").exists())

    def test_cargo_dist_has_a_buildable_release_profile_and_host_gate(self) -> None:
        cargo = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        self.assertEqual(
            cargo["profile"]["dist"],
            {"inherits": "release", "lto": "thin"},
        )

        justfile = (ROOT / "justfile").read_text(encoding="utf-8")
        self.assertIn("dist-host-check:", justfile)
        self.assertIn("dist build --artifacts=host", justfile)

        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text(
            encoding="utf-8"
        )
        self.assertIn("dist build --artifacts=host", workflow)

    @unittest.skipUnless(shutil.which("dist"), "cargo-dist is not installed")
    def test_cargo_dist_manifest_needs_no_generated_workflow(self) -> None:
        result = subprocess.run(
            [
                "dist",
                "manifest",
                "--artifacts=local",
                "--output-format=json",
                "--no-local-paths",
            ],
            cwd=ROOT,
            check=False,
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse((ROOT / ".github" / "workflows" / "release.yml").exists())

    def test_python_test_caches_are_ignored_repo_wide(self) -> None:
        patterns = {
            line.strip()
            for line in (ROOT / ".gitignore").read_text(encoding="utf-8").splitlines()
        }
        self.assertIn("**/__pycache__/", patterns)
        self.assertIn("*.py[cod]", patterns)


if __name__ == "__main__":
    unittest.main()
