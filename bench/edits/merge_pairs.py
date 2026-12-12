#!/usr/bin/env python3
"""Merge every pair of agent branches with real git merges and count conflicts.

Usage: python3 bench/edits/merge_pairs.py [--graft PATH] [--bundle PATH] [--out DIR]

The bundle holds the base commit (tag base-v1) and 24 branches, graft/T01..T12
and python/T01..T12, each made by a separate agent run from the same base.
For each form and each of the 66 pairs of tasks this script:

  1. checks out branch Ti and runs `git merge --no-commit Tj` (git's default
     ort strategy, line based);
  2. for Graft only, hands every conflicted .yaml file to `graft merge`
     (three-way merge by field) using git's base, ours and theirs stages;
  3. if the merge ended clean, runs the project's own checks on the result:
     `graft fmt`, `graft check`, `graft test` for Graft, and
     `mypy --strict` and `pytest` for Python.

Nothing here is random. Rerunning gives the same table.
"""

from __future__ import annotations

import argparse
import itertools
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
TASKS = [f"T{i:02d}" for i in range(1, 13)]


def sh(args: list[str], cwd: Path, check: bool = False) -> subprocess.CompletedProcess[str]:
    p = subprocess.run(args, cwd=cwd, text=True, capture_output=True)
    if check and p.returncode != 0:
        sys.exit(f"failed: {' '.join(args)}\n{p.stdout}{p.stderr}")
    return p


def conflicted(repo: Path) -> list[str]:
    out = sh(["git", "diff", "--name-only", "--diff-filter=U"], repo).stdout
    return [l for l in out.splitlines() if l]


def field_merge(repo: Path, graft: str, files: list[str]) -> list[str]:
    """Try `graft merge` on each conflicted file. Returns files still in conflict."""
    left = []
    for f in files:
        if not f.endswith(".yaml"):
            left.append(f)
            continue
        with tempfile.TemporaryDirectory() as d:
            paths = []
            for stage in (1, 2, 3):
                p = Path(d) / f"s{stage}.yaml"
                show = sh(["git", "show", f":{stage}:{f}"], repo)
                p.write_text(show.stdout if show.returncode == 0 else "")
                paths.append(str(p))
            m = sh([graft, "merge", *paths], repo)
            if m.returncode == 0:
                (repo / f).write_text(m.stdout)
                sh(["git", "add", f], repo, check=True)
            else:
                left.append(f)
    return left


def run_checks(repo: Path, form: str, graft: str) -> tuple[bool, str]:
    if form == "graft":
        d = repo / "graft"
        steps = [[graft, "fmt", "units"], [graft, "check", "."], [graft, "test", "."]]
    else:
        d = repo / "python"
        steps = [[sys.executable, "-m", "mypy", "--strict", "desk"],
                 [sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider"]]
    for s in steps:
        p = sh(s, d)
        if p.returncode != 0:
            tail = (p.stdout + p.stderr).strip().splitlines()[-3:]
            return False, f"{Path(s[0]).name} {' '.join(s[1:3])}: " + " | ".join(tail)
    return True, ""


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--graft", default=str(HERE.parents[1] / "target" / "release" / "graft"))
    ap.add_argument("--bundle", default=str(HERE / "branches.bundle"))
    ap.add_argument("--out", default=str(HERE))
    a = ap.parse_args()
    graft = os.path.abspath(a.graft)
    with tempfile.TemporaryDirectory() as tmp:
        repo = Path(tmp) / "r"
        sh(["git", "clone", "-q", a.bundle, str(repo)], Path(tmp), check=True)
        for form in ("graft", "python"):
            for t in TASKS:
                sh(["git", "branch", "-q", "-f", f"{form}/{t}", f"origin/{form}/{t}"], repo, check=True)
        sh(["git", "config", "user.name", "bench"], repo)
        sh(["git", "config", "user.email", "bench@example.invalid"], repo)
        rows = []
        for form in ("graft", "python"):
            for a_t, b_t in itertools.combinations(TASKS, 2):
                sh(["git", "reset", "-q", "--hard"], repo)
                sh(["git", "clean", "-qfdx"], repo)
                sh(["git", "checkout", "-q", "--detach", f"{form}/{a_t}"], repo, check=True)
                sh(["git", "merge", "-q", "--no-commit", "--no-ff", f"{form}/{b_t}"], repo)
                files = conflicted(repo)
                row = {"form": form, "a": a_t, "b": b_t, "line_conflict_files": files}
                left = files
                if form == "graft" and files:
                    left = field_merge(repo, graft, files)
                row["field_conflict_files"] = left if form == "graft" else None
                clean = not left
                row["clean"] = clean
                if clean:
                    ok, why = run_checks(repo, form, graft)
                    row["checks_pass"] = ok
                    row["checks_failure"] = why
                else:
                    row["checks_pass"] = None
                    row["checks_failure"] = ""
                rows.append(row)
                sh(["git", "merge", "--abort"], repo)
        out = Path(a.out)
        (out / "pairs.json").write_text(json.dumps(rows, indent=1) + "\n")

    def summary(form: str) -> dict[str, int]:
        r = [x for x in rows if x["form"] == form]
        return {
            "pairs": len(r),
            "line_conflicts": sum(1 for x in r if x["line_conflict_files"]),
            "field_conflicts": sum(1 for x in r if form == "graft" and x["field_conflict_files"]),
            "clean": sum(1 for x in r if x["clean"]),
            "clean_but_checks_fail": sum(1 for x in r if x["clean"] and not x["checks_pass"]),
            "clean_and_pass": sum(1 for x in r if x["clean"] and x["checks_pass"]),
        }

    s = {f: summary(f) for f in ("graft", "python")}
    (Path(a.out) / "summary.json").write_text(json.dumps(s, indent=1) + "\n")
    print(json.dumps(s, indent=1))


if __name__ == "__main__":
    main()
