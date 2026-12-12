# Real agent edits: results

## How the edits were made

1. One small support-desk program was written twice, in Graft
   ([`bench/corpus/graft`](../corpus/graft), 11 units) and in typed Python
   ([`bench/corpus/python`](../corpus/python), the same functions plus 13
   tests), and committed as the base (`base-v1`).
2. Twelve tasks were written down in [TASKS.md](TASKS.md) before any agent
   ran: new inputs, new outputs, a new label, a changed weight, new
   detectors, recorded model answers.
3. Each task was given to two separate AI coding agents (Claude Code
   subagents), one for the Graft form and one for the Python form: 24 runs
   in all. Each agent had its own git worktree on its own branch from
   `base-v1`, could not see any other branch, read the language spec, made
   whatever change it judged right, ran that form's own checks until they
   passed, and made one commit. Nobody edited their work afterwards.
4. Every one of the 66 pairs of tasks was then merged with plain
   `git merge`, once per form. For Graft, any `.yaml` file git could not
   merge was handed to `graft merge` (three-way, by field). A merge that
   ends with no conflict is then checked with that form's own tools:
   `graft fmt`, `graft check` and `graft test`, or `mypy --strict` and
   `pytest`.

All 24 branches are in [branches.bundle](branches.bundle). To rerun the
merges: `python3 bench/edits/merge_pairs.py` (needs git, a release build of
graft, mypy, pytest and hypothesis). Every pair is in
[pairs.json](pairs.json), totals in [summary.json](summary.json).

## Results (66 pairs per form)

| | Graft | Python |
|---|---:|---:|
| Pairs where git finds a line conflict | 43 | 56 |
| ...still conflicting after `graft merge` | 37 | (no field merge) |
| Pairs that merge cleanly | 29 | 10 |
| ...and then fail their checks | 1 | 0 |
| **Pairs that merge cleanly and pass** | **28 (42%)** | **10 (15%)** |

Where the conflicts are:

- **Python:** `tests/test_desk.py` in all 56, because every task added its
  tests to the one test file; `triage.py` in 21.
- **Graft:** `triage.yaml` in 35, `fixtures.yaml` in 3, `priority.yaml` in 1.
  Most are two tasks that both changed the same example check of `triage`
  (for example, both added an expected output to it). `graft merge` treats
  two different changes to the same list element as a conflict.

The one clean Graft merge that failed its checks is T11 + T12: each
side's new example check lacks the other side's new output, and `graft fmt`
reports it. That is a real semantic conflict, and it is caught before
anything runs.

## What this says, and what it doesn't

- With real edits, Graft still merges about three times as often, but the
  gap is far smaller than the old simulated benchmark suggested (0.6%
  against 15.4% conflicting there; here 56% against 85%).
- Much of Python's loss comes from keeping all tests in one file. A layout
  with one test file per module would conflict less. We kept the layout
  the corpus started with rather than tune it after seeing the results.
- Much of Graft's remaining loss is `graft merge` refusing to merge two
  changes inside one list element. A finer merge there would help; it was
  not added for this release, so these numbers are not tuned to this data.
- Twelve tasks on one small program is a small sample.
- Agent quality varied: one Graft agent invented a recorded model answer
  for its test, one Python agent replaced the model call with a stand-in in
  its test, and one Graft agent added an output without a check for it.
  Those are part of the data, as they would be in real work.
