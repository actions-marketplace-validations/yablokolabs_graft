# Graft specification

A working name only. A program form built for agents, with a thin view for people.

## What it is not

Not a new syntax. Not a visual language. Not a standard.

It is a canonical form. The program is stored as typed units with stable ids. Text and diagrams are renderings of it.

## The unit

The only building block. A unit has:

- `id`: chosen once, never derived from content
- `iface`: hash of `in`, `out`, `contract` and `effects`, written by the emitter
- `in` and `out`: fully typed
- `contract`: promises about values, readable by a checker
- `effects`: everything it touches outside itself
- `body`: other units, or calls into the host
- `holes`: the parts not yet known
- `checks`: examples and properties it must pass
- `meta`: who wrote it, from what prompt, when

No free statements. No global scope. No import order.

## Canonical form rules

Block style only, no flow style. Two spaces, never a tab. Keys sorted at every level. No anchors, no aliases, no comments. One final newline. Any scalar that could load as another type is quoted.

The author types free YAML. The emitter writes the canonical form. Only the emitter's bytes are hashed. Same meaning, same bytes.

Keep the loader strict. YAML reads `no` as false and `2:30` as a number. Every field is typed, so a strict loader catches drift.

## Example 1: a pure unit

```yaml
body:
  args:
    text: $.text
    zone: UTC
  call: host/datetime.parse
checks:
  - in:
      text: "2026-12-13T00:47:00Z"
    out:
      at: "2026-12-13T00:47:00Z"
  - expect: "at.year >= 1970"
    for_all:
      text: String<iso8601>
contract:
  - "at.year >= 1970"
effects:
  clock: false
  cost:
    time: 1us
  llm: none
  money: false
  net: false
  random: false
  read: []
  write: []
holes: []
id: yabloko/parse-ts
iface: "sha256:9f2c..."
in:
  text: String
meta:
  at: "2026-12-13T00:53:00Z"
  by: agent/codex
  prompt: "sha256:41ab..."
out:
  at: Time<UTC>
```

Human view:

```
parse-ts  text: String -> at: Time<UTC>
  promises  at.year >= 1970
  effects   none, ~1us
  body      host datetime.parse(text, "UTC")
  checks    1 example, 1 property
```

This first example is kept as it was written, and it is wrong on purpose: `datetime.parse` accepts any year from 0 to 9999, so the promise `at.year >= 1970` does not hold. `graft test` finds a counterexample within a few random inputs. The working version in [`examples/intent/units/parse-ts.yaml`](../examples/intent/units/parse-ts.yaml) promises `at.second == text.second` instead.

## Effects, not contracts

"No wall-clock read" is an effect, not a promise about values. The split is strict:

- `effects` answer: what does this unit touch? `clock`, `cost`, `llm`, `money`, `net`, `random`, `read`, `write`.
- `contract` answers: what is true of the values it returns?

A unit may only call units whose effects are a subset of its own. A caller with `money: false` cannot reach anything that spends.

## Uncertain<T>

An `llm` effect always yields `Uncertain<T>`, never `T`.

The checker refuses to pass `Uncertain<T>` where `T` is expected. Only a unit marked `unwraps` can turn it into a plain value, and an `unwraps` unit must have checks. This puts the verifier into the type system: a model's guess cannot reach a decision, a payment or a write until something checked it.

## Example 2: an LLM unit with a hole

```yaml
body:
  - args:
      labels:
        - cancel
        - other
        - refund
      text: $.text
    as: guess
    call: host/llm.classify
  - args:
      min_confidence: $hole.threshold
      value: $guess
    as: label
    call: yabloko/confirm-label
checks:
  - in:
      text: "Please stop my subscription"
    out:
      label: cancel
contract:
  - "label in (cancel, other, refund)"
effects:
  clock: false
  cost:
    usd: 0.0002
  llm:
    model: openai/gpt-oss-120b
    yields: Uncertain<Label>
  money: false
  net: true
  random: false
  read: []
  write: []
holes:
  - id: threshold
    options:
      - 0.7
      - 0.9
    reason: "no data yet on the cost of a wrong label"
    type: Confidence
id: yabloko/classify-intent
iface: "sha256:c1d7..."
in:
  text: String
meta:
  at: "2026-12-13T00:53:00Z"
  by: agent/codex
  prompt: "sha256:7e03..."
out:
  label: Label
```

`yabloko/confirm-label` is an `unwraps` unit: below the threshold it returns `other` and flags the case for review.

Human view:

```
classify-intent  text: String -> label: Label
  promises  label in (cancel, other, refund)
  effects   llm gpt-oss-120b -> Uncertain<Label>, net, ~$0.0002
  body      guess = llm.classify(text, [cancel, other, refund])
            label = confirm-label(guess, min_confidence = HOLE threshold)
  HOLE      threshold: 0.7 or 0.9 (no data yet on the cost of a wrong label)
```

## The hole

A hole is a typed gap with a reason and a set of options.

A unit with a hole compiles. It cannot be marked done and cannot ship. The build lists every hole it depends on, directly or through other units.

A guess hides inside working code. A hole asks. Thresholds, defaults and policy choices are holes until a person or an eval fills them.

## Interface and versions

The `id` never moves. The `iface` hash changes when `in`, `out`, `contract` or `effects` change.

When a unit's `iface` changes, every caller is re-checked. A narrower contract or wider effects is a breaking change and the build names each caller it breaks. A body-only change keeps the `iface`, so callers do not care.

## Provenance

`meta` records the agent, a hash of the prompt and the time. The full prompt and trace live outside the unit, keyed by that hash.

This answers "who wrote this, and why?" for every unit, which reviews and audits need.

## Checks

Two kinds:

- example: `in` and expected `out`
- property: `for_all` inputs of a type, an `expect` that must hold

Properties catch what three examples miss.

## Human view

A rendering, never the source. Round trip: view to canonical to view must give identical bytes. If not, the renderer is the bug.

## Why merge is clean

Ids do not move. Two agents adding units A and B produce two adds and no conflict. Two agents editing one unit conflict on that unit only, and the diff names fields, not lines.

## How it ships

1. As an emit target. Agents write canonical units. A thin adapter writes TypeScript or Python into the existing repo. Nothing in that repo changes.
2. Round trip from day one. Read the generated code back into units. If it cannot round trip, the adapter lost too much, and you find out in week one.
3. Then the checker, in this order: holes, effects, `Uncertain<T>`, checks, contracts. Each one is useful on its own.

## Four honest problems

1. Contracts are hard. Most real code has no clean promise. Start with holes, effects and `Uncertain<T>`. Add contracts where they cost little.
2. Review. A person cannot read a graph. A good renderer comes before anything else.
3. Cost models lie. A declared 1us or $0.0002 is a guess. Treat it as a hint and measure the real one.
4. Confidence is not calibration. A model saying 0.9 does not mean it is right 90% of the time. `unwraps` units should be tuned on evals, not on the model's own score.
