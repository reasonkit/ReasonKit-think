from __future__ import annotations

import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from scripts import client_compat_check


class ClientCompatConfigTests(unittest.TestCase):
    def _write_binary(self, path: Path, version: str) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(
            "#!/bin/sh\n"
            f"printf '%s\\n' 'reasonkit-think-mcp {version}'\n",
            encoding="utf-8",
        )
        path.chmod(0o755)

    def _write_cursor_config(self, home: Path, command: str) -> None:
        path = home / ".cursor" / "mcp.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(
            json.dumps(
                {
                    "mcpServers": {
                        "reasonkit-think": {
                            "type": "stdio",
                            "command": command,
                            "args": [],
                        }
                    }
                }
            ),
            encoding="utf-8",
        )

    def test_path_command_resolves_the_exact_candidate(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            home = root / "home"
            binary = root / "bin" / "reasonkit-think-mcp"
            self._write_binary(binary, "0.2.0")
            self._write_cursor_config(home, "reasonkit-think-mcp")

            with (
                patch.object(client_compat_check.Path, "home", return_value=home),
                patch.dict(os.environ, {"PATH": str(binary.parent)}),
            ):
                checks = client_compat_check.client_config_checks(root, binary)

            cursor = next(check for check in checks if check["client"] == "cursor")
            self.assertEqual(cursor["status"], "ok")
            self.assertEqual(cursor["configured_command"], "reasonkit-think-mcp")
            self.assertEqual(cursor["resolved_command"], str(binary.resolve()))
            self.assertFalse(cursor["command_matches_release_binary"])
            self.assertTrue(cursor["resolved_matches_release_binary"])
            self.assertEqual(cursor["candidate_version"], "0.2.0")
            self.assertEqual(cursor["resolved_version"], "0.2.0")
            self.assertTrue(cursor["version_matches_release_binary"])

    def test_path_install_with_candidate_version_is_accepted_but_not_exact(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            home = root / "home"
            binary = root / "candidate" / "reasonkit-think-mcp"
            installed = root / "path-bin" / "reasonkit-think-mcp"
            self._write_binary(binary, "0.2.0")
            self._write_binary(installed, "0.2.0")
            self._write_cursor_config(home, "reasonkit-think-mcp")

            with (
                patch.object(client_compat_check.Path, "home", return_value=home),
                patch.dict(os.environ, {"PATH": str(installed.parent)}),
            ):
                checks = client_compat_check.client_config_checks(root, binary)

            cursor = next(check for check in checks if check["client"] == "cursor")
            self.assertEqual(cursor["status"], "ok")
            self.assertEqual(cursor["resolved_command"], str(installed.resolve()))
            self.assertFalse(cursor["resolved_matches_release_binary"])
            self.assertTrue(cursor["version_matches_release_binary"])

    def test_path_install_with_an_old_version_reports_drift(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            home = root / "home"
            binary = root / "candidate" / "reasonkit-think-mcp"
            installed = root / "path-bin" / "reasonkit-think-mcp"
            self._write_binary(binary, "0.2.0")
            self._write_binary(installed, "0.1.1")
            self._write_cursor_config(home, "reasonkit-think-mcp")

            with (
                patch.object(client_compat_check.Path, "home", return_value=home),
                patch.dict(os.environ, {"PATH": str(installed.parent)}),
            ):
                checks = client_compat_check.client_config_checks(root, binary)

            cursor = next(check for check in checks if check["client"] == "cursor")
            self.assertEqual(cursor["status"], "drift")
            self.assertEqual(cursor["resolved_command"], str(installed.resolve()))
            self.assertEqual(cursor["candidate_version"], "0.2.0")
            self.assertEqual(cursor["resolved_version"], "0.1.1")
            self.assertFalse(cursor["version_matches_release_binary"])

    def test_path_install_requires_reasonkit_version_identity(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            home = root / "home"
            binary = root / "candidate" / "reasonkit-think-mcp"
            installed = root / "path-bin" / "reasonkit-think-mcp"
            self._write_binary(binary, "0.2.0")
            installed.parent.mkdir(parents=True, exist_ok=True)
            installed.write_text("#!/bin/sh\nprintf '%s\\n' '0.2.0'\n", encoding="utf-8")
            installed.chmod(0o755)
            self._write_cursor_config(home, "reasonkit-think-mcp")

            with (
                patch.object(client_compat_check.Path, "home", return_value=home),
                patch.dict(os.environ, {"PATH": str(installed.parent)}),
            ):
                checks = client_compat_check.client_config_checks(root, binary)

            cursor = next(check for check in checks if check["client"] == "cursor")
            self.assertEqual(cursor["status"], "drift")
            self.assertIsNone(cursor["resolved_version"])
            self.assertFalse(cursor["version_matches_release_binary"])


if __name__ == "__main__":
    unittest.main()
