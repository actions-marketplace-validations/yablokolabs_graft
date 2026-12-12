#!/usr/bin/env python3
"""Mutation benchmark: apply the operators in OPERATORS.md everywhere they fit.

Usage: python3 bench/mutants/mutate.py [--graft PATH] [--out DIR]

For every mutant of the shared desk corpus (bench/corpus) this records
whether the static checker rejects it (graft check / mypy --strict) and
whether the checker or the project's own tests reject it (graft test /
pytest). Results go to mutants.json and summary.json next to this file.
Deterministic: the same corpus gives the same mutants and the same table.
"""

from __future__ import annotations

import argparse
import ast
import copy
import json
import os
import shutil
import subprocess
import sys
import tempfile
from collections import defaultdict
from pathlib import Path
from typing import Any, Callable

import yaml

HERE = Path(__file__).resolve().parent
CORPUS = HERE.parent / "corpus"
LABELS = ["cancel", "outage", "refund", "other"]
PY_MODULES = ["text.py", "timing.py", "intent.py", "priority.py", "triage.py"]


def next_label(s: str) -> str:
    return LABELS[(LABELS.index(s) + 1) % len(LABELS)]


# ------------------------------------------------------------------ Graft

def load_units(root: Path) -> dict[str, dict[str, Any]]:
    out = {}
    for f in sorted((root / "units").glob("*.yaml")):
        out[f.name] = yaml.safe_load(f.read_text())
    return out


def steps_of(u: dict[str, Any]) -> list[dict[str, Any]]:
    b = u["body"]
    return b if isinstance(b, list) else [b]


def graft_signatures(root: Path, units: dict[str, dict[str, Any]]) -> dict[str, str]:
    sig = {}
    hosts = yaml.safe_load((root / "host.yaml").read_text())
    for name, h in hosts.items():
        sig[name] = json.dumps([sorted(h["in"].items()), h["out"]])
    for u in units.values():
        sig[u["id"]] = json.dumps([sorted(u["in"].items()), sorted(u["out"].items())])
    return sig


Mutant = tuple[str, str, str, Callable[[], None]]  # (op, file, description, apply)


def graft_mutants(root: Path) -> list[tuple[str, str, str, Any]]:
    """Each mutant: (op, file, description, mutated unit dict)."""
    units = load_units(root)
    sig = graft_signatures(root, units)
    by_sig: dict[str, list[str]] = defaultdict(list)
    for name, s in sorted(sig.items()):
        by_sig[s].append(name)
    out = []
    for fname, u in units.items():
        steps = steps_of(u)
        for si, st in enumerate(steps):
            where = f"{u['id']} step {si + 1} ({st['call']})"
            args = st.get("args", {})
            keys = sorted(args)
            for k in keys:
                v = args[k]
                if isinstance(v, bool) or isinstance(v, list):
                    continue
                if isinstance(v, int):
                    m = copy.deepcopy(u)
                    steps_of(m)[si]["args"][k] = v + 1
                    out.append(("M1", fname, f"{where}: {k} {v} -> {v + 1}", m))
                elif isinstance(v, str) and not v.startswith("$"):
                    m = copy.deepcopy(u)
                    if v in LABELS:
                        steps_of(m)[si]["args"][k] = next_label(v)
                        out.append(("M3", fname, f"{where}: {k} {v} -> {next_label(v)}", m))
                    else:
                        steps_of(m)[si]["args"][k] = v + "x"
                        out.append(("M2", fname, f"{where}: {k} {v!r} -> {v + 'x'!r}", m))
                elif isinstance(v, str) and v.startswith("$.") and v[2:] in u["in"]:
                    name = v[2:]
                    for other in sorted(u["in"]):
                        if other != name and u["in"][other] == u["in"][name]:
                            m = copy.deepcopy(u)
                            steps_of(m)[si]["args"][k] = "$." + other
                            out.append(("M7", fname, f"{where}: {k} $.{name} -> $.{other}", m))
            if len(keys) >= 2:
                a, b = keys[0], keys[1]
                m = copy.deepcopy(u)
                sa = steps_of(m)[si]["args"]
                sa[a], sa[b] = sa[b], sa[a]
                out.append(("M4", fname, f"{where}: swap {a} and {b}", m))
            for other in by_sig.get(sig.get(st["call"], ""), []):
                if other != st["call"] and other != u["id"]:
                    m = copy.deepcopy(u)
                    steps_of(m)[si]["call"] = other
                    out.append(("M5", fname, f"{where}: call {other}", m))
            if isinstance(u["body"], list) and len(keys) == 1 and "as" in st:
                m = copy.deepcopy(u)
                body = m["body"]
                gone = body.pop(si)
                repl = gone["args"][keys[0]]
                ref = "$" + gone["as"]
                for later in body:
                    for kk, vv in later.get("args", {}).items():
                        if vv == ref:
                            later["args"][kk] = repl
                        elif isinstance(vv, str) and vv.startswith(ref + "."):
                            later["args"][kk] = repl
                out.append(("M6", fname, f"{where}: skip step `{gone['as']}`", m))
    return out


def graft_eval(root: Path, graft: str, fname: str, unit: dict[str, Any]) -> tuple[bool, bool, str]:
    with tempfile.TemporaryDirectory() as d:
        g = Path(d) / "graft"
        shutil.copytree(root, g)
        (g / "units" / fname).write_text(yaml.safe_dump(unit, sort_keys=True))
        subprocess.run([graft, "fmt", "units"], cwd=g, capture_output=True, text=True)
        c = subprocess.run([graft, "check", "."], cwd=g, capture_output=True, text=True)
        static = c.returncode != 0
        why = ""
        if static:
            why = next((l for l in c.stdout.splitlines() if l.startswith("error")), c.stdout[-200:])
            return True, True, why
        t = subprocess.run([graft, "test", "."], cwd=g, capture_output=True, text=True)
        tests = t.returncode != 0
        if tests:
            why = next((l.strip() for l in t.stdout.splitlines() if l.startswith("FAIL")), "")
        return False, tests, why


# ------------------------------------------------------------------ Python

class PySite:
    def __init__(self, op: str, module: str, desc: str, index: int, change: str, extra: Any = None):
        self.op, self.module, self.desc, self.index, self.change, self.extra = op, module, desc, index, change, extra


def parents(tree: ast.AST) -> dict[ast.AST, ast.AST]:
    p = {}
    for n in ast.walk(tree):
        for c in ast.iter_child_nodes(n):
            p[c] = n
    return p


def mutable_nodes(tree: ast.Module) -> set[ast.AST]:
    """Nodes inside function bodies, outside asserts, docstrings and annotations."""
    keep: set[ast.AST] = set()
    for fn in ast.walk(tree):
        if not isinstance(fn, ast.FunctionDef):
            continue
        body = fn.body
        if body and isinstance(body[0], ast.Expr) and isinstance(getattr(body[0], "value", None), ast.Constant):
            body = body[1:]
        for stmt in body:
            if isinstance(stmt, ast.Assert):
                continue
            for n in ast.walk(stmt):
                keep.add(n)
            if isinstance(stmt, ast.AnnAssign):
                for n in ast.walk(stmt.annotation):
                    keep.discard(n)
    return keep


def enclosing_params(tree: ast.Module) -> dict[ast.AST, dict[str, str]]:
    out: dict[ast.AST, dict[str, str]] = {}
    for fn in ast.walk(tree):
        if isinstance(fn, ast.FunctionDef):
            params = {a.arg: ast.unparse(a.annotation) if a.annotation else "" for a in fn.args.args}
            for n in ast.walk(fn):
                out[n] = params
    return out


def py_signatures(root: Path) -> dict[str, str]:
    sig = {}
    for m in PY_MODULES:
        tree = ast.parse((root / "desk" / m).read_text())
        for fn in tree.body:
            if isinstance(fn, ast.FunctionDef):
                anns = [ast.unparse(a.annotation) if a.annotation else "" for a in fn.args.args]
                ret = ast.unparse(fn.returns) if fn.returns else ""
                sig[fn.name] = json.dumps([anns, ret])
    return sig


STR_METHODS = ["lower", "strip"]


def py_sites(root: Path) -> list[PySite]:
    sig = py_signatures(root)
    by_sig: dict[str, list[str]] = defaultdict(list)
    for name, s in sorted(sig.items()):
        by_sig[s].append(name)
    sites: list[PySite] = []
    for m in PY_MODULES:
        tree = ast.parse((root / "desk" / m).read_text())
        nodes = list(ast.walk(tree))
        keep = mutable_nodes(tree)
        par = parents(tree)
        params = enclosing_params(tree)
        for i, n in enumerate(nodes):
            if n not in keep:
                continue
            line = getattr(n, "lineno", 0)
            where = f"{m}:{line}"
            if isinstance(n, ast.Constant) and not isinstance(par.get(n), ast.JoinedStr):
                v = n.value
                if isinstance(v, int) and not isinstance(v, bool):
                    sites.append(PySite("M1", m, f"{where}: {v} -> {v + 1}", i, "int"))
                elif isinstance(v, str):
                    if v in LABELS:
                        sites.append(PySite("M3", m, f"{where}: {v!r} -> {next_label(v)!r}", i, "label"))
                    else:
                        sites.append(PySite("M2", m, f"{where}: {v!r} -> {v + 'x'!r}", i, "str"))
            if isinstance(n, ast.Call):
                if len(n.args) >= 2:
                    sites.append(PySite("M4", m, f"{where}: swap args of {ast.unparse(n.func)}", i, "swapargs"))
                if isinstance(n.func, ast.Name):
                    for other in by_sig.get(sig.get(n.func.id, ""), []):
                        if other != n.func.id:
                            sites.append(PySite("M5", m, f"{where}: call {other} not {n.func.id}", i, "callee", other))
                if isinstance(n.func, ast.Attribute) and n.func.attr in STR_METHODS and not n.args:
                    for other in STR_METHODS:
                        if other != n.func.attr:
                            sites.append(PySite("M5", m, f"{where}: .{other}() not .{n.func.attr}()", i, "method", other))
                if isinstance(n.func, ast.Name) and len(n.args) == 1 and not n.keywords:
                    sites.append(PySite("M6", m, f"{where}: skip {ast.unparse(n.func)}(...)", i, "skipcall"))
                if isinstance(n.func, ast.Attribute) and not n.args and not n.keywords:
                    sites.append(PySite("M6", m, f"{where}: skip .{n.func.attr}()", i, "skipmethod"))
            if isinstance(n, ast.BinOp) and isinstance(n.op, (ast.Add, ast.Mult)):
                sites.append(PySite("M4", m, f"{where}: swap operands of {ast.unparse(n)}", i, "swapbin"))
                sites.append(PySite("M5", m, f"{where}: {'*' if isinstance(n.op, ast.Add) else '+'} in {ast.unparse(n)}", i, "binop"))
            if isinstance(n, ast.Compare) and len(n.ops) == 1 and isinstance(n.ops[0], ast.In):
                sites.append(PySite("M4", m, f"{where}: swap operands of {ast.unparse(n)}", i, "swapin"))
            if isinstance(n, ast.Name) and isinstance(n.ctx, ast.Load):
                ps = params.get(n, {})
                if n.id in ps:
                    for other, ann in ps.items():
                        if other != n.id and ann == ps[n.id]:
                            sites.append(PySite("M7", m, f"{where}: {other} not {n.id}", i, "param", other))
    return sites


def py_apply(src: str, s: PySite) -> str:
    tree = ast.parse(src)
    nodes = list(ast.walk(tree))
    par = parents(tree)
    n = nodes[s.index]

    def replace(old: ast.AST, new: ast.AST) -> None:
        p = par[old]
        for field, value in ast.iter_fields(p):
            if value is old:
                setattr(p, field, new)
                return
            if isinstance(value, list):
                for j, item in enumerate(value):
                    if item is old:
                        value[j] = new
                        return
        raise RuntimeError("parent link not found")

    if s.change == "int":
        n.value = n.value + 1
    elif s.change == "str":
        n.value = n.value + "x"
    elif s.change == "label":
        n.value = next_label(n.value)
    elif s.change == "swapargs":
        n.args[0], n.args[1] = n.args[1], n.args[0]
    elif s.change == "callee":
        n.func.id = s.extra
    elif s.change == "method":
        n.func.attr = s.extra
    elif s.change == "skipcall":
        replace(n, n.args[0])
    elif s.change == "skipmethod":
        replace(n, n.func.value)
    elif s.change == "swapbin":
        n.left, n.right = n.right, n.left
    elif s.change == "binop":
        n.op = ast.Mult() if isinstance(n.op, ast.Add) else ast.Add()
    elif s.change == "swapin":
        n.left, n.comparators[0] = n.comparators[0], n.left
    elif s.change == "param":
        n.id = s.extra
    return ast.unparse(tree) + "\n"


def py_eval(root: Path, s: PySite) -> tuple[bool, bool, str]:
    with tempfile.TemporaryDirectory() as d:
        p = Path(d) / "python"
        shutil.copytree(root, p, ignore=shutil.ignore_patterns("__pycache__", ".*cache*", ".hypothesis"))
        f = p / "desk" / s.module
        f.write_text(py_apply(f.read_text(), s))
        env = dict(os.environ, PYTHONDONTWRITEBYTECODE="1")
        c = subprocess.run([sys.executable, "-m", "mypy", "--strict", "--no-incremental", "desk"],
                           cwd=p, capture_output=True, text=True, env=env)
        if c.returncode != 0:
            why = next((l for l in c.stdout.splitlines() if ": error:" in l), c.stdout[-200:])
            return True, True, why
        t = subprocess.run([sys.executable, "-m", "pytest", "-q", "-x", "-p", "no:cacheprovider"],
                           cwd=p, capture_output=True, text=True, env=env)
        why = ""
        if t.returncode != 0:
            why = next((l for l in t.stdout.splitlines() if l.startswith("FAILED") or "Error" in l), "")
        return False, t.returncode != 0, why


# ------------------------------------------------------------------ main

def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--graft", default=str(HERE.parents[1] / "target" / "release" / "graft"))
    ap.add_argument("--out", default=str(HERE))
    a = ap.parse_args()
    graft = os.path.abspath(a.graft)
    rows = []
    for op, fname, desc, unit in graft_mutants(CORPUS / "graft"):
        st, te, why = graft_eval(CORPUS / "graft", graft, fname, unit)
        rows.append({"form": "graft", "op": op, "site": desc, "static": st, "tests": te, "why": why})
    for s in py_sites(CORPUS / "python"):
        st, te, why = py_eval(CORPUS / "python", s)
        rows.append({"form": "python", "op": s.op, "site": s.desc, "static": st, "tests": te, "why": why})
    out = Path(a.out)
    (out / "mutants.json").write_text(json.dumps(rows, indent=1) + "\n")
    summary: dict[str, Any] = {}
    for form in ("graft", "python"):
        r = [x for x in rows if x["form"] == form]
        per_op = {}
        for op in sorted({x["op"] for x in r}):
            ro = [x for x in r if x["op"] == op]
            per_op[op] = {"mutants": len(ro), "static": sum(x["static"] for x in ro),
                          "tests": sum(x["tests"] for x in ro)}
        summary[form] = {"mutants": len(r), "static": sum(x["static"] for x in r),
                         "static_or_tests": sum(x["tests"] for x in r), "by_operator": per_op}
    (out / "summary.json").write_text(json.dumps(summary, indent=1) + "\n")
    print(json.dumps({f: {k: v for k, v in s.items() if k != "by_operator"} for f, s in summary.items()}, indent=1))
    for f in ("graft", "python"):
        print(f, json.dumps(summary[f]["by_operator"]))


if __name__ == "__main__":
    main()
