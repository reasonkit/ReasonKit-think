from pathlib import Path
import unittest


class SmokeContractTests(unittest.TestCase):
    def test_smoke_runs_full_pack_and_checks_exact_inventory(self) -> None:
        source = Path("scripts/smoke_test.py").read_text(encoding="utf-8")
        self.assertIn('env["REASONKIT_TOOL_PACK"] = "full"', source)
        self.assertIn('root / "evals" / "tool-packs.json"', source)
        self.assertIn("tools == expected_tools", source)


if __name__ == "__main__":
    unittest.main()
