"""Tests for the paid fuel-eval decider; run with python3 -m unittest discover -s tests -p 'test_*.py'."""

import importlib.util
from pathlib import Path
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts/fuel_eval_needed.py"
spec = importlib.util.spec_from_file_location("fuel_eval_needed", SCRIPT)
decider = importlib.util.module_from_spec(spec)
spec.loader.exec_module(decider)

RECOMMENDER = """fn exercise() {
    plan();
}
// fuel-eval: begin
fn call_fuel() {
    post();
}
// fuel-eval: end
fn other() {}
"""


def run(changed, diffs=None, sources=None):
    diffs = diffs or {}
    sources = sources or {}
    return decider.decide(changed, lambda path: diffs.get(path, ""), lambda side, path: sources.get((side, path)))


class FuelEvalNeededTest(unittest.TestCase):
    def test_fuel_files_need_the_evals(self):
        for path in ("src/fuel.rs", "src/fuel_evals.rs", "prompts/fuel_entry.j2", "tests/fuel_evals/cases.json",
                     "tests/fuel_evals/images/a.jpg", ".github/workflows/fuel-evals.yml"):
            self.assertTrue(run([path])[0], path)

    def test_unrelated_files_do_not(self):
        self.assertEqual(run(["README.md", "src/tui.rs", "prompts/recommendation.j2"]),
                         (False, "no meal tracking code changed"))

    def test_shared_file_only_counts_inside_markers(self):
        sources = {("old", "src/recommender.rs"): RECOMMENDER, ("new", "src/recommender.rs"): RECOMMENDER}
        inside = {"src/recommender.rs": "@@ -6 +6 @@\n-    post();\n+    post_twice();\n"}
        outside = {"src/recommender.rs": "@@ -2 +2 @@\n-    plan();\n+    plan_better();\n"}
        self.assertTrue(run(["src/recommender.rs"], inside, sources)[0])
        self.assertFalse(run(["src/recommender.rs"], outside, sources)[0])

    def test_spans_and_hunks(self):
        self.assertEqual(decider.marked_spans(RECOMMENDER), [(4, 8)])
        self.assertEqual(decider.changed_lines("@@ -3,2 +3,0 @@\n"), ({3, 4}, {3}))


if __name__ == "__main__":
    unittest.main()
