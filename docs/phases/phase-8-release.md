# Phase 8: Release

**Goal:** v0.1.0 is cross-platform, verified and documented.

**Read:** spec §20, §21, §23 (acceptance criteria), §25, §26.
**Skills:** `ponytail:ponytail-audit`, `ecc:verification-loop`, `/ecc:rust-review`, `ecc:security-review`.

## Tasks

- [ ] Go through §23 line by line and confirm each criterion with a test or a command. List any gaps and fix them.
- [ ] CI (GitHub Actions): fmt, clippy `-D warnings` and tests on ubuntu, windows and macos.
- [ ] README following the §25.2 structure. Don't advertise anything that isn't implemented.
- [ ] LICENSE (MIT or Apache-2.0), CONTRIBUTING.md, SECURITY.md, CHANGELOG.md and `examples/config.toml`.
- [ ] Name checks from §26 (crates.io, GitHub, CLI conflicts). **Report them to the user; don't decide.**
- [ ] Release build and a tag. Publishing is the user's call.

## Done when

- [ ] Every §23 box is ticked with evidence.
- [ ] CI is green on all three operating systems.
- [ ] Commit-and-push checkpoint. Ask before tagging or publishing anything.
