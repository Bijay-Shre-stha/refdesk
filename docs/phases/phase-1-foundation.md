# Phase 1: Foundation

**Goal:** a Cargo workspace with a `refdesk` binary that parses every CLI command, loads and validates config, sets up logging, and creates the data directory.

**Read:** spec §4, §6.2 (data dir layout), §12.1, §13, §17, §18, §19, §26.
**Skills:** `ponytail:ponytail`, `ecc:rust-patterns`, `ecc:error-handling`.

## Tasks

- [x] Convert the root `Cargo.toml` to a workspace (`resolver = "3"`, shared `[workspace.package]` with edition 2024). Remove the `cargo new` `src/main.rs`. `[workspace.dependencies]` is deferred until a dependency is shared by three or more crates.
- [x] Create `crates/refdesk-core`: `RefDeskError` (thiserror, §17) and the `Config` struct with defaults (§13). The §7 models move to Phase 2, where storage first uses them.
- [x] Create `crates/refdesk-cli`: package `refdesk-cli`, `[[bin]] name = "refdesk"`. Add clap subcommands `add`, `remove`, `sources`, `index`, `refresh`, `search`, `get document|chunk`, `status`, `serve`, `doctor` and `version`; each unbuilt command errors with the phase that implements it.
- [x] Config: load `<data-dir>/config.toml` if it exists, otherwise use the defaults (data dir precedence: `--data-dir` > `general.data_dir` > `~/.refdesk`). Validate every value, report all problems at once, and reject unknown keys.
- [x] Data dir init: create `index/`, `locks/` and `logs/` under the data dir, idempotently.
- [x] Logging: `tracing` + `tracing-subscriber` writing to **stderr**, with the level from config or `RUST_LOG`.
- [x] `version` prints the crate version.

Only create the other crates in the phase that needs them.

## Done when

- [x] `cargo build` and `cargo clippy --all-targets -- -D warnings` are clean.
- [x] `cargo test` passes, including the config validation tests (valid defaults and at least one invalid case per rule).
- [x] `cargo run -p refdesk-cli -- --help` lists all 11 commands.
- [x] Running `doctor --data-dir <tmp>` twice creates the layout without errors.
- [x] Commit-and-push checkpoint (CLAUDE.md → Phase completion).
