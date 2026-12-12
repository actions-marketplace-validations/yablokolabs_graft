# Mutation benchmark: results

Run with `python3 bench/mutants/mutate.py` (needs pyyaml, mypy, pytest,
hypothesis and a release build of graft). The operators were fixed in
[OPERATORS.md](OPERATORS.md) and committed before any mutant was run.
Raw results: [mutants.json](mutants.json), totals: [summary.json](summary.json).

| | Graft | Python |
|---|---|---|
| Mutants | 36 | 35 |
| Caught by the static checker (`graft check` / `mypy --strict`) | 6 (17%) | 6 (17%) |
| Caught by checker or tests (`graft test` / `pytest`) | 28 (78%) | 29 (83%) |
| Survivors | 8 | 6 |
| ...of which equivalent (swapping the operands of `*` or `+`) | 3 | 3 |

By operator (mutants / static / static or tests):

| Operator | Graft | Python |
|---|---|---|
| M1 int constant +1 | 2 / 0 / 2 | 2 / 0 / 2 |
| M2 string constant + "x" | 2 / 0 / 1 | 1 / 0 / 1 |
| M3 label swap | 3 / 0 / 3 | 3 / 0 / 3 |
| M4 swap two arguments | 11 / 3 / 8 | 10 / 3 / 7 |
| M5 swap callee | 5 / 0 / 5 | 5 / 0 / 5 |
| M6 skip a step | 9 / 3 / 5 | 10 / 3 / 7 |
| M7 swap a same-typed input | 4 / 0 / 4 | 4 / 0 / 4 |

## What this says

On bugs we did not choose, Graft and typed Python catch the same share
statically, and with tests Python catches slightly more. The static catches
are the same kind on both sides: a confidence passed where a value belongs,
an argument of the wrong type, a step whose output is never bound.

Survivors that are not equivalent:

- Graft and Python: skipping the `clean` step before a `contains` check in
  `mentions-refund`, `mentions-outage` and `mentions-cancel` (3 each). The
  example inputs are already clean, so no test notices.
- Graft: skipping `clean` before the model call in `guess-intent`. The
  Python test fails here only because its recorded answers are keyed by the
  cleaned text; Graft's fixture lookup is the same, but the unit's example
  input is already clean.
- Graft: the zone string `UTC` changed to `UTCx` in `received`. The parser
  ignores the zone when the timestamp carries its own offset, and the
  example does. In Python the zone lives in the host layer, which is out of
  scope, so this mutant has no Python twin.

## Limits

- The corpus is small (11 units, about 60 lines of Python), so a difference
  of one or two mutants is noise.
- Operators work on a shared list but the two forms are not the same shape:
  Graft's arguments are named, Python's are positional, so M4 and M6 find a
  slightly different number of sites.
- Equivalent mutants count as survivors, as pre-registered.
