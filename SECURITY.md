# Security

Please report a vulnerability privately through GitHub's
[security advisory form](https://github.com/yablokolabs/graft/security/advisories/new)
rather than in a public issue.

Things to know when you deploy Graft:

- **Process hosts run in a sandbox, but not an equal one everywhere.**
  A program started with `--host-cmd` gets time, memory and CPU limits,
  and on Linux and macOS its network and file access are limited to what
  the units declare. Windows has no network or file sandbox, and macOS has
  no memory limit. `graft sandbox <project>` shows what this machine
  applies, and `--require-sandbox` refuses to start if anything is
  missing. The README's "Sandboxing process hosts" section has the table.
  Still run hosts with the least operating-system access they need.
- **Fixtures are trusted.** `fixtures.yaml` answers host calls; anyone who
  can edit it controls what those calls return in tests and runs.
- **Units are data.** The loader rejects YAML anchors, aliases and tags,
  and the parsers are covered by property-based tests, but treat units
  from an untrusted source as you would any untrusted input.
