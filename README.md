<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.png">
    <img src="assets/logo.png" alt="graft: a program form for code that AI writes" width="600">
  </picture>
</p>

<p align="center"><b>Programming languages were built by humans, to instruct machines.<br>
Now AI writes the code. So the code needs a form of its own.</b></p>

<p align="center">
  <a href="docs/media/graft-demo.mp4"><img src="docs/media/graft-demo-preview.gif" alt="44-second demo of Graft (click for the narrated video)" width="720"></a><br>
  <sub>Silent preview. <a href="docs/media/graft-demo.mp4">Watch the narrated video (MP4, 44 s)</a>.</sub>
</p>

Graft is that form. A program is a set of small units. Each unit is plain YAML with exactly one canonical spelling, its effects written out in full, and a hash of its interface. People read a thin view of it; agents write the units; a checker in Rust enforces the rules before the program runs, and an interpreter enforces them again while it runs.

Three ideas carry it:

- **A model's answer is typed `Uncertain<T>`.** Use it as a plain fact and the checker stops you. Only a unit marked `unwraps`, backed by an example check, may turn a guess into a decision.
- **Open choices stay visible as holes.** A threshold nobody has data for is written down as a hole with its options and reason. `graft ship` refuses any unit that depends on one.
- **Same meaning, same bytes.** The emitter writes one canonical form, so two agents editing the same program merge field by field instead of fighting over lines.

## Proof

A reproducible benchmark lives in [`examples/bench.rs`](examples/bench.rs). Every number here comes from [`bench/RESULTS.md`](bench/RESULTS.md), which the script writes.

```sh
cargo run --release --example bench   # seed 20261212; needs git, and python3 + mypy + PyYAML for part 3
```

**Two agents edit the same program at once** (1000 simulated edit pairs on a 12-function program):

| Form | Pairs that conflict |
|---|---:|
| Python, one module, git line merge | 154 (15.4%) |
| Python, one file per function, git line merge | 29 (2.9%) |
| Graft canonical files, git line merge | 17 (1.7%) |
| Graft, field merge (`graft merge`) | **6 (0.6%)** |

The 6 that remain are real conflicts: both agents set the same constant to different values.

**Seeded bugs** (6 categories, 5 variants each): Graft flagged **30 of 30**, each in the right checker phase, with 0 false alarms on 5 clean controls. The baseline, typed Python with an `Uncertain[T]` class under `mypy --strict` plus PyYAML, flagged 5 of 30 (all in "model guess used as a decision").

**Same meaning, same bytes:** 4500 random spellings of 15 units gave identical canonical bytes and identical interface hashes in 4500 of 4500 cases.

**Human view round trip:** view, back to canonical, back to view gave identical bytes in 345 of 345 cases.

**Limits.** The edits are simulated and small; real agent edits are larger and messier. The Python side uses plain `git merge-file`, and a language-aware merge tool would do better. The seeded bugs were written to match what Graft checks, so they show the checks work, not how often such bugs happen in the wild.

## See it catch a hole and a misused guess

<p align="center"><img src="docs/media/terminal-demo.gif" alt="graft check and graft ship in a terminal" width="720"></p>

```console
$ graft check examples/intent
note[holes] yabloko/classify-intent: builds, but cannot be marked done or shipped until these holes are filled: yabloko/classify-intent#threshold

3 units, 0 errors, 0 warnings, 1 unit waiting on holes

$ graft ship examples/intent yabloko/classify-intent
refused: yabloko/classify-intent depends on 1 open hole:
  yabloko/classify-intent#threshold (no data yet on the cost of a wrong label)

$ graft check examples/bugs | grep -E 'uncertain|units,'
error[uncertain] bad/route-guess: output `label` is Uncertain<Label> but Label is expected; a model's guess cannot be used as a plain value. Route it through an `unwraps` unit that has checks
error[uncertain] bad/sneaky-unwrap: body step 1 (host/uncertain.at_least): `host/uncertain.at_least` turns Uncertain<T> into T; only a unit marked `unwraps: true` may call it
...
8 units, 7 errors, 1 warning, 2 units waiting on holes
```

## Install

Download a prebuilt binary for Linux, macOS (Intel or Apple silicon) or Windows from the [latest release](https://github.com/yablokolabs/graft/releases/latest), with checksums in `SHA256SUMS`.

Or install from [crates.io](https://crates.io/crates/graft-lang) with Rust 1.88 or newer ([rustup.rs](https://rustup.rs)):

```sh
cargo install graft-lang --locked
graft --version
```

The crate is called `graft-lang` because `graft` on crates.io is an unrelated project. The command it installs is `graft`, and the library is imported as `graft`.

Or build from a clone:

```sh
git clone https://github.com/yablokolabs/graft && cd graft
cargo build --release --locked
./target/release/graft check examples/intent
```

```text
graft fmt [--check] <file|dir>...    rewrite units in canonical form (writes iface)
graft check <dir>                    run every check: holes, effects, Uncertain<T>, checks, contracts
graft run <dir> <unit-id> [options]  run a unit and print its outputs as JSON
graft test <dir> [unit-id] [options] run example and property checks
graft ship <dir> <unit-id>           refuse if the unit has errors or depends on any hole
graft view <file>                    print the human view
graft unview <file>                  turn a human view back into canonical YAML
graft iface <file>                   print the interface hash
graft merge <base> <ours> <theirs>   three-way merge by field; prints the result
```

Exit codes: 0 when everything passed, 1 when checks, tests or a run failed (or `ship` refused), 2 for bad usage.

## Run it

`graft run` executes a unit. Inputs are JSON; open holes must be filled with `--hole`:

```console
$ graft run examples/intent yabloko/classify-intent --input '{"text":"Please stop my subscription"}'
error: open hole error in yabloko/classify-intent: step 2 (yabloko/confirm-label): hole `yabloko/classify-intent#threshold` is open (no data yet on the cost of a wrong label). Fill it with --hole yabloko/classify-intent#threshold=VALUE; options: 0.7, 0.9

$ graft run examples/intent yabloko/classify-intent --input '{"text":"Please stop my subscription"}' \
    --hole 'yabloko/classify-intent#threshold=0.9' --budget-usd 0.01 --trace
call host/llm.classify in yabloko/classify-intent args {"labels":["cancel","other","refund"],"text":"Please stop my subscription"} -> {"confidence":0.93,"value":"cancel"} ($0.00011)
call host/uncertain.at_least in yabloko/classify-intent > yabloko/confirm-label args {"fallback":"other","min_confidence":0.9,"value":{"confidence":0.93,"value":"cancel"}} -> "cancel" ($0)
spent $0.00011
{
  "label": "cancel"
}
```

While it runs, Graft checks again what `graft check` proved, so a project that skipped the checker, or a host that misbehaves, still cannot get past it:

- inputs, every host result and every output must match their declared types. A model host that returns a bare `"cancel"` where `Uncertain<Label>` was declared stops the run;
- a call that needs an effect the caller does not declare is refused, and only `unwraps` units may call `unwraps` host functions;
- contract clauses are evaluated on every call;
- `--budget-usd` refuses a call before it starts if its declared price would take spending past the budget, and stops the run if a host reports a higher real price. A unit's own `cost.usd` is a ceiling on what it and everything it calls may spend;
- `--timeout-ms` sets a wall-clock deadline, checked between steps.

### Host functions

Graft calls code it does not contain through host functions. `host.yaml` declares their signatures and effects; at run time they are answered, in this order, by:

1. **`fixtures.yaml`** in the project: recorded calls matched on exact arguments, with an optional `usd` cost. Use these for tests and for anything slow, costly or random, such as model calls ([example](examples/intent/fixtures.yaml)).
2. **Built-ins** written in Rust: `datetime.parse`, `uncertain.at_least`, and small text, list and math helpers. Their signatures are in [`std/host.yaml`](std/host.yaml); copy the ones you use into your `host.yaml`.
3. **A process** started with `--host-cmd`, in any language. It reads one JSON request per line on stdin and writes one answer per line on stdout:

```json
{"id": 1, "fn": "host/llm.classify", "args": {"labels": ["cancel", "other", "refund"], "text": "I want my money back"}, "effects": {"llm": true, "net": true, "clock": false, "money": false, "random": false, "read": [], "write": []}}
{"id": 1, "ok": {"confidence": 0.9, "value": "refund"}, "usd": 0.00012}
```

An answer is either `ok` (with an optional real `usd` cost) or `{"id": 1, "error": "message"}`; `"error": "missing"` means the process does not implement that function. [`examples/intent/keyword_host.py`](examples/intent/keyword_host.py) is a 30-line host that answers the intent example offline:

```sh
graft run examples/intent yabloko/classify-intent --input '{"text":"I want my money back"}' \
  --hole 'yabloko/classify-intent#threshold=0.7' --host-cmd 'python3 examples/intent/keyword_host.py'
```

## Test it

`graft test` runs every check through the interpreter. Example checks run once for each combination of hole options (up to 16), so an open policy choice is tested on every value it might take. Property checks (`for_all` / `expect`) run on 100 seeded random inputs each; the contract is checked on every call too. A check whose host function has no implementation is reported as skipped, never as passed.

```console
$ graft test examples/intent
pass yabloko/classify-intent check 1 (example) with yabloko/classify-intent#threshold=0.7
pass yabloko/classify-intent check 1 (example) with yabloko/classify-intent#threshold=0.9
pass yabloko/confirm-label check 1 (example)
pass yabloko/confirm-label check 2 (example)
pass yabloko/parse-ts check 1 (example)
pass yabloko/parse-ts check 2 (property `at.length == 20`)

6 passed, 0 failed, 0 skipped
```

Property tests earn their keep. The first version of the `parse-ts` example promised `at.year >= 1970`, and the checker could not see why that was wrong. `graft test` found it on its fifth random input:

```text
FAIL yabloko/parse-ts check 2 (property `at.year >= 1970`)
      case 5 of 100 (base seed 444300617332) on input {"text":"1591-01-15T21:33:05Z"}: contract error in yabloko/parse-ts: contract `at.year >= 1970` is false for {"at":"1591-01-15T21:33:05Z","text":"1591-01-15T21:33:05Z"}
```

Use `--seed` to reproduce a run and `--cases` to run more.

## What a unit looks like

The canonical form an agent writes ([`examples/intent/units/classify-intent.yaml`](examples/intent/units/classify-intent.yaml)):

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
iface: "sha256:8cb07ab9149da32136e1b99949c331b4c6525b4a493c4fc39b4cf136344f3724"
in:
  text: String
meta:
  at: "2026-12-13T00:53:00Z"
  by: agent/codex
  prompt: "sha256:7e03..."
out:
  label: Label
```

And the view a person reads (`graft view`):

```text
yabloko/classify-intent  text: String -> label: Label
  promises  label in (cancel, other, refund)
  effects   llm openai/gpt-oss-120b -> Uncertain<Label>, net, ~$0.0002
  body      guess = host/llm.classify(labels = ["cancel", "other", "refund"], text = text)
            label = yabloko/confirm-label(min_confidence = HOLE threshold, value = guess)
  HOLE      threshold: Confidence = 0.7 | 0.9  (no data yet on the cost of a wrong label)
  checks    text = "Please stop my subscription" -> label = "cancel"
```

The view is invertible: `graft unview` turns it back into the same canonical YAML (minus `meta`).

## Architecture

<p align="center"><img src="docs/diagrams/architecture.png" alt="Graft architecture" width="900"></p>

An agent writes free YAML. `graft fmt` emits the one canonical form and stamps the interface hash. `graft check` runs every rule against the unit files and the host signatures in `host.yaml`. `graft ship` refuses anything with errors or open holes. People read and edit through `graft view` and `graft unview`, and parallel edits meet in `graft merge`, which merges by field. ([SVG](docs/diagrams/architecture.svg), [JPG](docs/diagrams/architecture.jpg))

<p align="center"><img src="docs/diagrams/checker-phases.png" alt="The eight checker phases" width="900"></p>

The checker runs eight phases in order. Holes and Uncertain are the two that exist because AI writes the code. ([SVG](docs/diagrams/checker-phases.svg), [JPG](docs/diagrams/checker-phases.jpg))

Diagrams are made with [diagram-design](https://github.com/cathrynlavery/diagram-design) in its default skin.

## How the checker works

| Phase | What it enforces |
|---|---|
| Load | Strict YAML: no tabs, anchors, aliases, tags or duplicate keys; no unknown fields; any plain scalar that could load as another type (`no`, `2:30`, dates) is an error. |
| Canonical | The file must be byte-identical to what the emitter writes, and `iface` must match. |
| Resolve | Every call names a known unit or host function with the right argument names, every value read is bound earlier (`$step.field` for one output of a unit with several), and there are no call cycles. |
| Holes | Every declared hole is used; units that depend on one, directly or through a callee, are reported and cannot ship. |
| Effects | A caller declares at least every effect of everything it calls (LLM, net, clock, money, random, reads, writes), and its `cost.usd` covers the declared cost of its steps. |
| Uncertain | `Uncertain<T>` never flows where `T` is expected. Only an `unwraps` unit with an example check may call an unwrapping host function. A literal passed as a `Confidence` is a hidden policy and is rejected. |
| Checks | Every unit has checks, properties range over real inputs of the right type, and every name and accessor in a property fits the declared types. |
| Contracts | Contract clauses fit the declared types, each example satisfies them, and each clause is exercised by at least one example. |

## How `iface` works

`iface` is a SHA-256 over the canonical bytes of `in`, `out`, `contract` and `effects` only. Change the body and the hash stays put, so callers are untouched. Change what the unit promises, takes, returns or touches, and the hash moves, so every caller knows to look again. The `id` is chosen once and never derived from content, so a unit keeps its name through any change.

## Status

Version 0.1.0. Graft checks, runs and tests programs, and the format is stable enough to try on real work. It is not 1.0: before 1.0 a minor version may change the unit format (`graft fmt --check` tells you when). See [CHANGELOG.md](CHANGELOG.md).

How it is tested: 41 tests run on Linux, macOS and Windows on every push ([CI](.github/workflows/ci.yml)), plus a build on the minimum Rust version. Six of them are property-based tests of the canonical form, the view, the parsers and the merge; CI runs them with 20,000 random cases each.

## Limits

These are true today, and each is a reason to read the code before trusting it with something that matters:

- **Process hosts are not sandboxed.** Graft enforces effects on every call it makes, but a program started with `--host-cmd` can reach the network or the disk whatever the unit declares. See [SECURITY.md](SECURITY.md).
- **The deadline is checked between steps.** A host call that hangs is not interrupted.
- **`cost.time` is not enforced.** Only `cost.usd` is metered, and only as well as hosts declare and report their prices.
- **Bodies are straight lines of calls.** There are no branches or loops inside a unit; put them in a host function or split the unit.
- **Expressions compare; they do not compute.** Contracts and properties have `== != < <= > >=`, `in`, `and`, `or`, `not` and accessors, but no arithmetic.
- **Property tests do not shrink.** A failure reports the seed and the input it failed on, not a minimal one. Generated named types (such as `Label`) are random words.
- **`datetime.parse` knows UTC and numeric offsets only**, not named zones like `Europe/London`.
- **Young code.** One team wrote it, nobody has audited it, and it has no users in production yet.

The full design is in [`docs/spec.md`](docs/spec.md). The human view differs a little from the sketch in the spec so that it can be turned back into the exact canonical form.

## Four honest problems

1. **Contracts are hard.** Most real code has no clean promise. Start with holes, effects and `Uncertain<T>`, and add contracts where they cost little.
2. **Review.** A person cannot read a graph. A good renderer matters more than anything else here.
3. **Cost models lie.** A declared `1us` or `$0.0002` is a guess. Graft enforces the money you declare, but have hosts report the real price, and measure.
4. **Confidence is not calibration.** A model saying 0.9 does not mean it is right 90% of the time. Tune `unwraps` units on evals, not on the model's own score.

## Credits and licence

Voice, music, fonts and tools used for the demo video and diagrams are listed in [CREDITS.md](CREDITS.md).

MIT. See [LICENSE](LICENSE).
