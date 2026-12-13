# Phase 1: Foundation

**Goal:** a Cargo workspace with a `refdesk` binary that parses every CLI command, loads and validates config, sets up logging, and creates the data directory.

**Read:** spec §4, §6.2 (data dir layout), §12.1, §13, §17, §18, §19, §26.
**Skills:** `ponytail:ponytail`, `ecc:rust-patterns`, `ecc:error-handling`.

## Tasks

- [ ] Convert the root `Cargo.toml` to a workspace (`resolver = "3"`, edition 2024, shared `[workspace.dependencies]`). Remove the `cargo new` `src/main.rs`.
- [ ] Create `crates/refdesk-core`: `RefDeskError` (thiserror, §17), the shared models (§7), and the `Config` struct with defaults (§13).
- [ ] Create `crates/refdesk-cli`: package `refdesk-cli`, `[[bin]] name = "refdesk"`. Add clap subcommands `add`, `remove`, `sources`, `index`, `refresh`, `search`, `get document|chunk`, `status`, `serve`, `doctor` and `version`, each returning a "not implemented yet" error for now.
- [ ] Config: load `~/.refdesk/config.toml` if it exists, otherwise use the defaults. Validate every value at startup with actionable errors (for example `min_words <= target_words <= max_words`, `overlap_words < min_words`, and limits > 0). Allow a `--data-dir` override for tests.
- [ ] Data dir init: create `index/`, `locks/` and `logs/` under the data dir, idempotently.
- [ ] Logging: `tracing` + `tracing-subscriber` writing to **stderr**, with the level from config or `RUST_LOG`.
- [ ] `version` prints the crate version.

Only create the other crates in the phase that needs them.

## Done when

- [ ] `cargo build` and `cargo clippy --all-targets -- -D warnings` are clean.
- [ ] `cargo test` passes, including the config validation tests (valid defaults and at least one invalid case per rule).
- [ ] `cargo run -p refdesk-cli -- --help` lists all 11 commands.
- [ ] Running `doctor --data-dir <tmp>` twice creates the layout without errors.
- [ ] Commit-and-push checkpoint (CLAUDE.md → Phase completion).
