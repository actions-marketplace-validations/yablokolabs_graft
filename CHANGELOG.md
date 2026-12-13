# Changelog

All notable changes to Graft are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and Graft uses
[semantic versioning](https://semver.org/). Before 1.0, a minor version
(0.x) may change the unit format or the CLI; `graft fmt --check` tells you
when a file needs rewriting.

## [0.2.1] - 2026-12-13

### Added

- GitHub Action that installs the release binary and runs `graft check`
  in CI, with `path` and `version` inputs.

## [0.2.0] - 2026-12-12

Process hosts run in a sandbox, and the benchmark uses real agent edits
and bugs we did not choose.

### Added

- Sandbox for `--host-cmd` programs, built from the effects of the host
  functions they serve:
  - a per-call time limit (`--host-timeout-ms`, default 30 s); `--timeout-ms`
    now also stops a host call still running at the deadline. The host and
    every process it started are stopped, and later calls report why;
  - memory and CPU limits (`--host-memory-mb`, default 2048;
    `--host-cpu-secs`, default 60), with the reason reported when a host is
    killed;
  - on Linux, Landlock and seccomp limit file reads to system directories,
    the project and declared `read` paths, file writes to declared `write`
    paths, and block the network unless `net: true` is declared;
  - on macOS, `sandbox-exec` applies the same file and network rules;
  - on Windows, a job object applies the memory and CPU limits. There is no
    network or file sandbox on Windows, and no memory limit on macOS.
- `graft sandbox <project>` prints what this machine will enforce.
- `--require-sandbox` refuses to start if any protection is missing;
  `--no-sandbox` drops the file and network sandbox but keeps the limits;
  `--allow-read` and `--allow-write` add paths by hand.
- Tests that run a misbehaving host (hangs, busy loops, large allocations,
  outbound connections, reads and writes outside the project) and check
  that each is stopped.
- `bench/edits`: 12 pre-registered tasks done by 24 AI agents on separate
  git branches, in Graft and in typed Python, merged pairwise with real
  `git merge` and `graft merge` and checked again. Graft: 28 of 66 pairs
  merge cleanly and pass; Python: 10 of 66.
- `bench/mutants`: seven pre-registered mutation operators applied to both
  versions. Static checkers catch 6 of 36 (Graft) and 6 of 35 (Python);
  with tests, 28 of 36 and 29 of 35.

### Changed

- The README leads with the real-agent and mutation results. The simulated
  benchmark stays in `bench/RESULTS.md`, marked as synthetic.
- On Windows the `--host-cmd` command line is passed to `cmd.exe` as
  written; before, quoted paths in it were mangled.

## [0.1.0] - 2026-12-12

First version that runs programs, not only checks them.

### Added

- `graft run`: an interpreter. Inputs, every host result and every output
  are checked against their declared types. A call that needs an effect
  the caller does not declare is refused, `unwraps` host functions only
  run inside `unwraps` units, open holes stop the run, and contracts are
  evaluated on every call.
- Money limits: `--budget-usd` refuses a call before it starts if it would
  take spending past the budget; a unit's declared `cost.usd` is a ceiling
  on what it and its callees spend. The checker also adds up the declared
  cost of a unit's steps and rejects a unit that declares less.
- `--timeout-ms`: a wall-clock deadline, checked between steps.
- Host functions from three sources, tried in order: recorded calls in
  `fixtures.yaml`, Rust built-ins (`std/host.yaml` lists them), and any
  program that speaks the JSON-lines protocol (`--host-cmd`).
- `graft test`: runs example checks once for each combination of hole
  options (up to 16), and property checks on 100 seeded random inputs
  each, reporting the seed and the failing input. Checks whose host has no
  implementation are reported as skipped, never as passed.
- Calls to units with several outputs; read one with `$step.field`.
- `Map<T>`, `Option<T>` and `null`.
- Contracts and properties are type-checked: `.year` on an Int, or a field
  a record does not have, is an error.
- `$$` writes a literal string that starts with `$`.
- `graft --version`.
- Property-based tests of the canonical form, the view, the parsers and the
  merge; CI on Linux, macOS and Windows, plus a minimum Rust version
  check (1.88).

### Changed

- The crate is published as `graft-lang`, because `graft` on crates.io is
  an unrelated project. The command is still `graft` and the library is
  still imported as `graft`.
- Releases come from a `v*` tag: CI checks the tag against Cargo.toml,
  publishes to crates.io and makes a GitHub release with binaries for
  Linux, macOS (Intel and Apple silicon) and Windows.
- Dates are validated per month (no 31 April, 29 February only in leap
  years).
- The `parse-ts` example took `String` and promised `at.year >= 1970`.
  `graft test` showed that promise is false for older dates. It now takes
  `String<iso8601>` and promises `at.second == text.second`.

### Fixed

- `null` in canonical files is accepted where a value can be null, and
  other spellings of null (`~`, `Null`, empty) are rejected with a message
  that says to write `null`.
