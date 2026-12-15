"""Regression checks for the runnable fuzzing setup (Python 3.11+)."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]
FUZZ = ROOT / "fuzz"


class FuzzSetupTests(unittest.TestCase):
    def test_binary_target_is_registered_outside_the_main_workspace(self):
        manifest = tomllib.loads((FUZZ / "Cargo.toml").read_text())
        self.assertTrue(manifest["package"]["metadata"]["cargo-fuzz"])
        self.assertIn("libfuzzer-sys", manifest["dependencies"])
        target = next(bin for bin in manifest["bin"] if bin["name"] == "binary")
        self.assertTrue((FUZZ / target["path"]).is_file())
        self.assertFalse(target["test"])
        self.assertFalse(target["doc"])
        for directory in (ROOT, FUZZ):
            result = subprocess.run(
                ["cargo", "metadata", "--no-deps", "--format-version=1"],
                cwd=directory, capture_output=True, text=True, check=True,
            )
            metadata = json.loads(result.stdout)
            self.assertEqual(Path(metadata["workspace_root"]), directory)
            self.assertEqual(len(metadata["workspace_members"]), 1)

    def seed(self, suite, destination):
        return subprocess.run(
            [sys.executable, str(FUZZ / "seed_corpus.py"), str(suite),
             "--destination", str(destination)],
            capture_output=True, text=True,
        )

    def test_seeding_preserves_all_binary_fixtures_and_existing_discoveries(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            suite = root / "suite"
            fixtures = {
                "synthetic/minimal.cgm": b"\x00\x20",
                "synthetic/truncated.cgm": b"\x00",
                "real/minimal.cgm": b"\x00\x40",
            }
            for name, data in fixtures.items():
                path = suite / "corpus" / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
            (suite / "corpus" / "README.txt").write_text("not a binary seed")
            destination = root / "seeds"
            destination.mkdir()
            (destination / "discovery").write_bytes(b"keep me")
            for _ in range(2):
                result = self.seed(suite, destination)
                self.assertEqual(result.returncode, 0, result.stderr)
                seeds = [path.read_bytes() for path in destination.iterdir()]
                self.assertCountEqual(seeds, [*fixtures.values(), b"keep me"])

    def test_missing_or_empty_corpus_is_an_error(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for create_corpus in (False, True):
                if create_corpus:
                    (root / "corpus").mkdir()
                result = self.seed(root, root / "seeds")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("no .cgm fixtures", result.stderr)

    def test_workflow_runs_seeded_fuzzing_beside_asan_regressions(self):
        workflow = (ROOT / ".github/workflows/fuzz.yml").read_text()
        commands = [
            "cargo install cargo-fuzz --locked",
            "python3 -m unittest discover -s fuzz/tests",
            "python3 fuzz/seed_corpus.py cgm-testsuite",
            "cargo fuzz run binary -- -max_total_time=60",
        ]
        for command in commands:
            self.assertIn(command, workflow)
        self.assertLess(workflow.index(commands[2]), workflow.index(commands[3]))
        self.assertIn("repository: claricle/cgm-testsuite", workflow)
        self.assertIn("RUSTFLAGS: -Zsanitizer=address", workflow)
        self.assertIn("--test hostile_input --test testsuite", workflow)


if __name__ == "__main__":
    unittest.main()
