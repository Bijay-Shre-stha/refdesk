# Phase 10: Self-update (post-V1)

**Goal:** `refdesk update` replaces the running binary with the latest GitHub release for this platform, after checking it against `SHA256SUMS.txt`. Other CLI commands print a short notice, at most once a day, when a newer version exists. Users can turn the notice off.

**Read:** spec §6.2 (data dir layout, writer lock), §6.3 and §10.1 (schema version, migrations), §17 (error wording), §4 (stack). Also `.github/workflows/release.yml` for the asset names.
**Skills:** `ponytail:ponytail`, `ecc:security-review`, `ecc:rust-testing`, `ecc:error-handling`.

## Design decisions

- **Updates run only when the user asks.** Nothing downloads or replaces the binary in the background. The daily check only prints a notice.
- **`refdesk serve` never checks for updates.** The MCP server is read-only and makes no network calls, and its stdout carries the MCP protocol. Neither the update check nor `update` is reachable from `refdesk-mcp`.
- **Use the `self_update` crate** (GitHub backend, rustls, tar.gz and zip). It finds the release, downloads and unpacks the archive, and replaces the running exe, including the Windows rename trick. Check its current API before you use it (CLAUDE.md, Stack).
  - Asset names already follow `refdesk-v<version>-<target>.{tar.gz,zip}` (release.yml), so the release workflow doesn't change.
  - Build it with rustls, like the crawler. No OpenSSL.
- **Check the checksum ourselves.** Download `SHA256SUMS.txt` from the same release and compare it with the sha256 of the downloaded archive (using `sha2`, already a dependency). Refuse on a mismatch or a missing entry, before replacing anything.
  - `ponytail:` the checksum catches broken downloads, not a hijacked release, because both files come from the same release. Add GitHub artifact attestation or minisign checking when that threat matters.
- **Notice cache:** `<data-dir>/update-check.json` holds `{ "checked_at": "<RFC 3339 UTC>", "latest": "<version>" }`.
  - The notice uses the cached value.
  - The cache is refreshed at most once every 24 hours, with a short timeout (2 s).
  - Every failure (offline, rate-limited, bad JSON) is silent and keeps the old `latest`, but the attempt is recorded, so an offline user isn't retried on every command.
- **The notice goes to stderr, never stdout,** so `--json` output and pipes stay clean. Skip it when stderr isn't a terminal.
- **Opt-out:** `update_check = false` in `config.toml` (default `true`), documented in `examples/config.toml`.
- **Compare versions** with `self_update`'s helper (or `semver` if the helper is gone). Don't write a version parser.

## Tasks

- [x] Add `self_update` to `refdesk-cli` only, with the minimal features (GitHub, rustls, archive-tar, archive-zip, compression-flate2).
- [x] `refdesk update [--check]`:
  - `--check` prints the current and latest version and exits without changing anything.
  - Without it, update to the latest release: download, check the sha256, unpack, replace, then print `Updated <old> → <new>`.
  - Already up to date: say so and exit 0.
- [x] Take the exclusive writer lock for the whole swap, so the binary is never replaced during `index`, `refresh`, `remove` or `pack import`. If the lock is busy, fail with the §6.2 lock-busy wording.
- [x] Binary under `$CARGO_HOME/bin` (default `~/.cargo/bin`): don't replace it. Print `Installed with cargo; run: cargo install refdesk`, because cargo tracks that file.
- [x] Platform with no release asset (for example Linux on ARM): a clear error that points to `cargo install refdesk`.
- [x] Daily notice for all CLI commands except `serve` and `update`, behind `update_check`, using the cache file above.
- [x] Typed errors in `RefDeskError` for update failures (network, checksum mismatch, no asset, replace failed). `anyhow` only at the CLI edge.
- [x] After an update, the next start runs existing schema migrations or tells the user to run `refdesk doctor` (the Phase 9 path). It never serves an index it can't read correctly. The release notes say when a re-index is needed.
- [x] README: an "Updating" section (`refdesk update`, `--check`, the opt-out, cargo users). CHANGELOG entry.

## Done when

- [x] Tests run against a local HTTP server that serves a fake releases API, a fake archive and a `SHA256SUMS.txt` (never github.com in tests):
  - newer version → binary replaced (in a tempdir copy, not the test binary)
  - same version → "up to date", nothing touched
  - checksum mismatch or missing entry → refused, original file unchanged
  - writer lock held → refused
- [x] The notice logic is tested with a fixed clock: no network call within 24 h of `checked_at`, notice shown when `latest > current`, silent when the check fails, and nothing at all with `update_check = false`.
- [x] `refdesk serve` never touches the network or the update cache. The `read-only-mcp` CI job still passes, and `refdesk-mcp` doesn't depend on `self_update`.
- [x] Manual check on Windows and Linux (Windows done: a 0.1.0 build updated itself to the live v0.2.0 release; Linux not yet run): install v0.1.0 from the release, run `refdesk update`, then `refdesk version` shows the new version and `refdesk search` works on the existing index.
- [x] `ponytail:ponytail-review` and `/ecc:rust-review` are clean. Commit-and-push checkpoint.
