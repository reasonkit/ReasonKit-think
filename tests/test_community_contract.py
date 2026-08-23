from __future__ import annotations

import json
import re
import unittest
from collections import Counter
from pathlib import Path


ROOT = Path(__file__).resolve().parent.parent
FEATURE_ID = re.compile(r"^(T\d+-[A-Z0-9]+)-")


class CommunityContractTests(unittest.TestCase):
    def test_public_contribution_and_security_paths_exist(self) -> None:
        required = [
            "CONTRIBUTING.md",
            "SECURITY.md",
            ".github/ISSUE_TEMPLATE/bug_report.yml",
            ".github/ISSUE_TEMPLATE/feature_request.yml",
            ".github/ISSUE_TEMPLATE/config.yml",
            ".github/pull_request_template.md",
        ]
        for relative in required:
            path = ROOT / relative
            self.assertTrue(path.is_file(), relative)
            self.assertTrue(path.read_text(encoding="utf-8").strip(), relative)

        contributing = (ROOT / "CONTRIBUTING.md").read_text(encoding="utf-8")
        self.assertIn("just check", contributing)
        self.assertIn("evals/tool-packs.json", contributing)
        self.assertIn("Conventional Commits", contributing)

        security = (ROOT / "SECURITY.md").read_text(encoding="utf-8")
        self.assertIn("privately", security)
        self.assertNotIn("public issue", security.lower())

    def test_feature_record_ids_are_unique_and_match_headings(self) -> None:
        records = sorted((ROOT / "features").glob("*/*.md"))
        ids: list[str] = []
        for path in records:
            match = FEATURE_ID.match(path.name)
            if match is None:
                continue
            feature_id = match.group(1)
            heading = path.read_text(encoding="utf-8").splitlines()[0]
            self.assertTrue(heading.startswith(f"# {feature_id}:"), path.name)
            ids.append(feature_id)

        self.assertTrue(ids)
        duplicates = [name for name, count in Counter(ids).items() if count > 1]
        self.assertEqual(duplicates, [])

    def test_feature_manifest_distinguishes_plans_from_runtime_truth(self) -> None:
        source = (ROOT / "features" / "README.md").read_text(encoding="utf-8")
        self.assertIn("planning records", source)
        self.assertIn("evals/tool-packs.json", source)
        self.assertIn("Partial overlap", source)
        self.assertIn("T2-2F", source)

        payload = json.loads(
            (ROOT / "features" / "manifest.json").read_text(encoding="utf-8")
        )
        records = payload["records"]
        manifest_paths = {record["path"] for record in records}
        disk_paths = {
            path.relative_to(ROOT).as_posix()
            for path in (ROOT / "features").glob("*/*.md")
            if FEATURE_ID.match(path.name)
        }
        self.assertEqual(manifest_paths, disk_paths)
        self.assertEqual(len(records), len({record["id"] for record in records}))
        for record in records:
            self.assertEqual(record["record_state"], Path(record["path"]).parent.name)


if __name__ == "__main__":
    unittest.main()
