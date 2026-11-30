#!/usr/bin/env python3
"""Decide whether a change needs the paid fuel (meal tracking) evals.

Usage: python3 scripts/fuel_eval_needed.py <base-ref>

Prints `fuel=true|false  # reason` and appends `fuel=<bool>` to $GITHUB_OUTPUT when set. The evals run
when the diff touches a fuel file, or edits lines between `// fuel-eval: begin` and `// fuel-eval: end`
markers in a shared file (the meal parsing calls in src/recommender.rs), in the old or the new version.
"""

from __future__ import annotations

import fnmatch
import os
import re
import subprocess
import sys
from typing import Callable, Iterable, List, Optional, Set, Tuple

FUEL_PATHS = (
    "src/fuel.rs",
    "src/fuel_*.rs",
    "src/fuel/*",
    "prompts/fuel_*.j2",
    "tests/fuel_evals/*",
    "tests/fuel_evals/**",
    "scripts/fuel_eval_needed.py",
    ".github/workflows/fuel-evals.yml",
)
MARKED_FILES = ("src/recommender.rs",)
BEGIN, END = "// fuel-eval: begin", "// fuel-eval: end"
_HUNK = re.compile(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@")


def marked_spans(source: str) -> List[Tuple[int, int]]:
    spans, start = [], None
    for number, line in enumerate(source.splitlines(), 1):
        if BEGIN in line:
            start = number
        elif END in line and start is not None:
            spans.append((start, number))
            start = None
    return spans


def changed_lines(diff: str) -> Tuple[Set[int], Set[int]]:
    old: Set[int] = set()
    new: Set[int] = set()
    for line in diff.splitlines():
        m = _HUNK.match(line)
        if not m:
            continue
        o_start, o_len, n_start, n_len = int(m.group(1)), int(m.group(2) or 1), int(m.group(3)), int(m.group(4) or 1)
        old.update(range(o_start, o_start + o_len) if o_len else {o_start})
        new.update(range(n_start, n_start + n_len) if n_len else {n_start})
    return old, new


def decide(changed: Iterable[str], diff_of: Callable[[str], str], show: Callable[[str, str], Optional[str]]) -> Tuple[bool, str]:
    changed = [p for p in changed if p]
    for path in changed:
        if any(fnmatch.fnmatch(path, pattern) for pattern in FUEL_PATHS):
            return True, f"{path} is fuel code"
    for path in MARKED_FILES:
        if path not in changed:
            continue
        old_lines, new_lines = changed_lines(diff_of(path))
        for side, lines in (("old", old_lines), ("new", new_lines)):
            source = show(side, path)
            if source and any(a <= n <= b for a, b in marked_spans(source) for n in lines):
                return True, f"{path} changes the fuel calls"
    return False, "no meal tracking code changed"


def _git(*args: str) -> str:
    return subprocess.run(["git", *args], capture_output=True, text=True, check=True).stdout


def decide_git(base: str) -> Tuple[bool, str]:
    merge_base = _git("merge-base", base, "HEAD").strip()
    changed = _git("diff", "--name-only", merge_base, "HEAD").splitlines()

    def show(side: str, path: str) -> Optional[str]:
        try:
            return _git("show", f"{merge_base if side == 'old' else 'HEAD'}:{path}")
        except subprocess.CalledProcessError:
            return None

    return decide(changed, lambda path: _git("diff", "-U0", merge_base, "HEAD", "--", path), show)


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    needed, reason = decide_git(sys.argv[1])
    print(f"fuel={'true' if needed else 'false'}  # {reason}")
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as handle:
            handle.write(f"fuel={'true' if needed else 'false'}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
