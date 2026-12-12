# Security

Please report a vulnerability privately through GitHub's
[security advisory form](https://github.com/yablokolabs/graft/security/advisories/new)
rather than in a public issue.

Things to know when you deploy Graft:

- **Process hosts are not sandboxed.** A unit's effects are enforced on
  every call Graft makes, but a program started with `--host-cmd` can do
  anything its operating-system user can. Run it with the least access it
  needs.
- **Fixtures are trusted.** `fixtures.yaml` answers host calls; anyone who
  can edit it controls what those calls return in tests and runs.
- **Units are data.** The loader rejects YAML anchors, aliases and tags,
  and the parsers are covered by property-based tests, but treat units
  from an untrusted source as you would any untrusted input.
