# Mutation operators

Written and committed before any mutant was run. The bugs in this benchmark
are not chosen by hand: `mutate.py` applies every operator below at every
site where it fits, in the shared desk corpus (`bench/corpus`), and counts
how many of the resulting mutants each toolchain catches.

## What is mutated

Only the program logic that exists on both sides:

- Graft: the `body` of every unit in `bench/corpus/graft/units`.
- Python: the function bodies in `desk/text.py`, `desk/timing.py`,
  `desk/intent.py`, `desk/priority.py` and `desk/triage.py`.

Not mutated, on either side: tests and example checks, contracts and
asserts, type declarations, the host layer (Graft's `host.yaml`,
`fixtures.yaml` and built-ins; Python's `host.py` and `uncertain.py`).

## Operators

| id | name | Graft | Python |
|----|------|-------|--------|
| M1 | int constant | an integer argument becomes n + 1 | an integer literal becomes n + 1 |
| M2 | string constant | a string argument that is not a reference or a label gets `x` appended | a string literal that is not a docstring or a label gets `x` appended |
| M3 | label | a label argument becomes the next label in `cancel, outage, refund, other` | the same, for a string literal that is a label |
| M4 | swap arguments | the first two arguments of a call (in key order) swap values | the first two positional arguments of a call, or the two operands of `+`, `*` or `in`, swap |
| M5 | swap callee | a call target becomes another host function or unit with the same input names, input types and output type | a call becomes another function or method in the corpus with the same signature, or `+` and `*` swap |
| M6 | skip a step | in a multi-step body, a step with one argument is removed and its output is replaced by that argument | a call with one argument, or a method call with none, is replaced by its argument or receiver |
| M7 | swap input | a reference to one input becomes another input of the same type | a use of one parameter becomes another parameter with the same annotation |

## Measures

For every mutant, on each side:

1. **static**: does the static checker reject it? `graft check` (after
   `graft fmt`, which an agent always runs) against `mypy --strict`.
2. **static + tests**: is it rejected by the checker or by the project's
   own tests? `graft test` against `pytest` (with Hypothesis).

A mutant that no tool rejects survives. Some survivors are equivalent
mutants (for example `a + b` to `b + a`): they change the code but not its
behaviour, and no tool can or should reject them. They are counted as
survivors and listed, not removed.
