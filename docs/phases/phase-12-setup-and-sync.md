# Phase 12: Easier setup, more sources, better search (post-V1)

**Goal:** close the gap with hosted tools such as Context7 while staying local, read-only over MCP and free of accounts. Docs should be ready in minutes, cover more than crawled HTML, and be found by meaning as well as by exact words.

**Read:** spec §6.2 (writer lock), §6.5 (journal), §9 (database), §10 (search), §11 (MCP contract), §12 (CLI), §14-16 (crawler, extraction, security), §24 (future items). Read only what the current part needs.
**Skills:** `ponytail:ponytail`, `refdesk-index-mutation`, `refdesk-crawler-safety`, `refdesk-mcp-tools`, `ecc:rust-testing`; `ecc:security-review` for parts B and D.

## Parts

This phase is six features in five parts. **Each part is its own branch, review, commit-and-push checkpoint and release.** Finish one before starting the next.

| Part | Feature | Release | Effort | Status |
|---|---|---|---|---|
| A | `refdesk setup`, and `refdesk sync` for `Cargo.lock` | v0.5.0 | medium | 🟨 |
| B | Ready-made packs (`refdesk pack get`), and `sync` for npm and Python | v0.6.0 | large | 🟨 |
| C | `llms.txt` and Markdown pages | v0.7.0 | small to medium | ⬜ |
| D | Local folders and Git repositories | v0.8.0 | medium | ⬜ |
| E | Local semantic search | v0.9.0 | large | ⬜ |

Branches: `phase-12-setup-and-sync` for A, then `phase-12b-packs`, `phase-12c-llms-txt`, `phase-12d-local-sources` and `phase-12e-semantic`, each from the updated `main`.

**Order:** A comes first because B extends its `sync`. C and D share the Markdown handling that C adds. E comes last because it needs real indexed content to measure against.

### Rules for every part

- The MCP server keeps exactly five read-only tools, and never downloads, indexes or writes anything.
- Every index change goes through `Store`: writer lock, journal, recovery.
- Tests use local servers and temporary directories, never the network.
- A part is done when its checks pass, `ponytail:ponytail-review` and `/ecc:rust-review` are clean, and the README, spec and CHANGELOG match. Bump the version last: merging it to `main` publishes the release.

---

## Part A: setup and sync

A Rust project goes from a fresh install to searchable docs in two commands: `refdesk setup --yes` connects the AI clients, and `refdesk sync` indexes the docs for the project's dependencies.

### Design: `refdesk sync`

- **It composes what exists:** `cargo_lock::crates`, `Db::add_source` and `Store::sync`. No new index-write path, journal operation or schema.
- **Finds `Cargo.lock`** in the current directory or the nearest parent; `--lock <path>` overrides.
- **Direct dependencies by default.** `--all` adds transitive ones, `--only a,b` narrows the list. A full lockfile can mean hundreds of crates and an hours-long crawl.
- **It crawls without `--yes`,** unlike `add --cargo-lock`: indexing is what the command is for. `--dry-run` prints the plan and changes nothing.
- **What happens to each crate version depends on its source status:**

  | Status | Action |
  |---|---|
  | not registered | register, then index |
  | `pending`, `failed`, `crawling` (left by an interrupted run) | index |
  | `indexed` | skip: a published crate version doesn't change |
  | `partially_indexed` | skip, and print the `refdesk refresh <id>` command. Retrying every time would re-crawl forever when one page is permanently broken |

- **One `Store`, so one writer lock, for the whole run.** The MCP server keeps answering, and each finished crate is searchable at once. `ponytail:` other writers are refused until the run ends; take the lock per crate if that gets in the way.
- **One bad crate doesn't stop the rest.** Exit codes follow `index`: 0 = all good, 2 = finished but some pages failed, 1 = at least one crate failed.
- **Never removes a source.** Versions no longer in the lockfile stay until `refdesk remove`.

### Design: `refdesk setup`

- **Dry run by default.** It edits other programs' settings, so it prints each command and file change, and applies them only with `--yes`. `--client <names>` limits it to some clients.
- **Use each client's own CLI where there is one,** so its config format stays its problem:

  | Client | MCP server | Rule telling the agent to use RefDesk |
  |---|---|---|
  | Claude Code | `claude mcp add --scope user refdesk -- <exe> serve` | `~/.claude/rules/refdesk.md`, a file of our own (honours `CLAUDE_CONFIG_DIR`) |
  | Codex CLI | `codex mcp add refdesk -- <exe> serve` | marked block in `~/.codex/AGENTS.md` (honours `CODEX_HOME`) |
  | VS Code | `code --add-mcp <json>` | printed, to paste |
  | Cursor | merge into `~/.cursor/mcp.json` | printed, to paste: user rules live in Cursor's settings |

  Checked on 2026-12-20: the `claude`, `codex` and `code` flags against the installed CLIs' `--help`, the Claude and Codex rule paths against their docs. Cursor isn't installed on the dev machine; its path and schema are from cursor.com/docs/mcp.md, which now redirects to docs.grok.com.
- **`<exe>` is the absolute path of the running binary,** because GUI clients often don't share the shell's `PATH`. A `--data-dir` given to `setup` is passed on to `serve`, as an absolute path.
- **Never overwrite.** An existing `refdesk` entry is reported and left alone, so running setup twice is safe.
- **User files are edited safely:** refuse a file that doesn't parse, change only our key or marked block, write to a temporary file in the same directory, then rename it.
- **Strengthen the MCP server's `instructions` too.** It reaches every client with no file edits. The five tools and their schemas don't change.

### Tasks: sync

- [x] ~~Move the registration loop out of `add_cargo_lock` so `add` and `sync` share it.~~ Not needed: `sync` registers each crate just before indexing it, and all they share is `Db::add_source`.
- [x] Find `Cargo.lock` in the current directory or its parents; the error names where it looked and suggests `--lock`.
- [x] A pure function from (lockfile crates, existing sources) to the action for each crate, used by both `--dry-run` and the real run.
- [x] The `sync` command: progress as `[3/12] tokio@1.54.2`, the existing per-source report line, a final summary and the exit code.
- [x] Ctrl-C in the middle of a run: the next `sync` recovers through the journal and continues with the crates that are left.

### Tasks: setup

- [x] Detect clients: a CLI on `PATH`, or `~/.cursor` for Cursor. On Windows resolve `.exe` and `.cmd` explicitly: `codex` and `code` can be `.cmd` shims, which `std::process::Command` doesn't find by bare name.
- [x] Register with Claude Code, Codex and VS Code through their CLIs. Pass arguments as a list, never through a shell string. Test the VS Code JSON argument through a `.cmd` shim, where quoting is fragile.
- [x] Detect an existing `refdesk` entry for each client before adding.
- [x] Merge the Cursor entry into `mcp.json`, keeping every other server and key.
- [x] Write the rule: the Claude file, the Codex block between `<!-- refdesk:start -->` and `<!-- refdesk:end -->`, and the text to paste for the others.
- [x] One client failing doesn't stop the others; the summary lists what was added, already there, or failed with the manual command.
- [x] Update the MCP server `instructions`.

### Tasks: docs and release

- [x] README: a two-command quick start, both commands in the CLI table, and how to undo setup.
- [x] Spec §12: add `sync` and `setup`. `CLAUDE.md` and §6.2: add `sync` to the commands that take the writer lock.
- [x] CHANGELOG entry, and version 0.5.0 in every crate. Merging the version bump to `main` publishes the release, so it goes last.

### Done when

- [x] The action function has a test covering every row of the status table, plus a version no longer in the lockfile.
- [x] Against a local test server, with one good crate, one partial and one failing: the good one is searchable, the exit code is 1, and a second run skips the good one without requesting any of its pages.
- [x] `sync` with the writer lock held fails with the standard §6.2 message and registers nothing.
- [x] `--dry-run`, and `setup` without `--yes`, leave the database and every file unchanged.
- [x] With a temporary home directory and stub client programs: setup passes the exact expected arguments, a second run changes nothing, other Cursor servers and other `AGENTS.md` text survive, and invalid JSON is refused with the file untouched.
- [x] The MCP contract tests still show exactly five read-only tools.
- [ ] Manual check on Windows with real Claude Code and Codex: after `setup --yes` and `sync` on a small project, a Rust API question makes the agent call `search_docs` unprompted. Back up their config files first.

---

## Part B: ready-made packs, and sync for npm and Python

`refdesk pack get tokio` gives searchable docs in seconds, with no crawl. The same catalog tells `sync` where the docs for npm and Python packages live.

### Design

- **A catalog file, not a service.** `catalog.json` lives in this repository and is compiled into the binary. The packs are GitHub Release files in a separate public repository, `refdesk-packs`. Nothing to host or pay for.
- **No signing key.** The built-in catalog pins the SHA-256 and size of every pack, so a file swapped in `refdesk-packs` is refused. RefDesk checks the hash, then runs the existing `pack::read` checks. Trust rests on the RefDesk release itself, which users already rely on. The cost: adding or updating a pack needs a RefDesk release. `ponytail:` move to a signed, downloadable catalog if packs start changing more often than releases.
- **A catalog entry holds:** name, ecosystem and package names (`cargo:tokio`, `npm:react`, `pypi:requests`), docs version, docs URL, license, and optionally a pack (URL, size, SHA-256). An entry without a pack is still useful: it says which site to crawl.
- **`refdesk-packs` files never change once published.** An updated pack gets a new file name, so older RefDesk versions keep working.
- **Import is unchanged:** `Store::import`, behind the writer lock and journal.
- **Only publish docs we may redistribute.** Each entry records its license, and the license text ships beside the pack. No clear license means a catalog entry with the URL only.
- **`sync` for npm and Python** reads `package-lock.json` and `uv.lock`, takes the direct dependencies and looks them up in the catalog. Packages it doesn't know are listed, not guessed.
- **Be honest about versions.** Outside docs.rs, most sites document only the latest version. `sync` prints the docs version beside the installed one when they differ.

### Tasks

- [x] Decide with the user (2026-12-21): the pack repository is `refdesk-packs`, and the catalog is built into RefDesk with pinned hashes instead of being signed.
- [x] Catalog format, parsed strictly. A test parses the built-in catalog, so a bad entry fails CI.
- [x] `refdesk pack search <text>` and `refdesk pack get <name>[@version]`. Reuse the updater's GitHub download code, enforce `pack_max_bytes` while downloading, and import only after the hash matches.
- [x] `sync` prefers an exact-version pack from the catalog over crawling docs.rs.
- [x] `sync` for `package-lock.json` and `uv.lock`. `ponytail:` other lockfiles (pnpm, yarn, Poetry) when someone asks.
- [x] A script that crawls, exports and hashes packs, and prints their catalog entries.
- [x] First catalog: about 20 popular, clearly licensed projects.

### Done when

- [x] A wrong hash, wrong size, oversized or cut-off download is refused, and nothing reaches the index. One test each.
- [x] `pack get` from a local test server makes the docs searchable with no crawl request.
- [x] Fixture lockfiles for npm and Python give the expected matches and the expected "not in the catalog" list.
- [ ] Manual check: `pack get` for a real pack on Windows and Linux. (Windows: done 2026-12-27. Linux: the CI step "ready-made pack".)

---

## Part C: llms.txt and Markdown pages

Many sites publish Markdown for AI tools. It is cleaner than extracted HTML, and can make some sites that need JavaScript usable.

### Design

- **Discovery gets one more input.** Beside sitemaps, look for `llms.txt` in the source's directory, then at the site root. Its links become ordinary crawl candidates: scope, robots.txt, SSRF checks and all limits still apply. There is no formal standard, so parse leniently: Markdown links, ignore the rest.
- **Markdown skips the HTML extractor** and goes to the existing chunker after light cleanup (front matter removed, title from the first heading).
- **One page, one document.** When a page exists as HTML and as Markdown (`guide.html` and `guide.md` or `guide.html.md`), prefer the Markdown but keep the HTML address as its URL, so document IDs don't change and results link to a readable page.
- **Don't guess.** Fetch only Markdown URLs that the site lists or links; probing for a twin of every page would double the requests.
- **Skip `llms-full.txt`** during a crawl: it repeats the whole site as one document and loses page URLs.

### Tasks

- [ ] A pure `parse_llms_txt` in `refdesk-discovery`, next to `parse_sitemap`.
- [ ] Accept `text/markdown`, and `text/plain` for `.md` URLs, in the crawler.
- [ ] Markdown cleanup and title, shared with part D.
- [ ] Pair HTML and Markdown versions of a page.

### Done when

- [ ] On a fixture site with both versions, each page is indexed once, from Markdown, under its HTML URL.
- [ ] Links in `llms.txt` that leave the scope, point to a private address or are blocked by robots.txt are not fetched.
- [ ] A fixture site whose HTML is an empty JavaScript shell becomes searchable through `llms.txt`.
- [ ] Refreshing a source indexed by an older version creates no duplicate documents.

---

## Part D: local folders and Git repositories

`refdesk add ./docs` and `refdesk add --git https://github.com/owner/repo` make private and in-repository docs searchable.

### Design

- **A local source is a `file://` base URL.** The `sources` table already stores a unique URL, so there is no schema change. The web crawler keeps refusing `file://`; only the new folder reader accepts it.
- **Split `Store::plan` in two:** collecting pages, and working out what changed. Websites and folders each collect; everything after that is shared. This is the common ingestion interface spec §24 asks for, as a function, not a trait.
- **What is read:** `.md`, `.markdown`, `.txt` and `.html`. Skip hidden folders, `node_modules` and `target`, never follow symlinks, and apply the existing page and size limits. `ponytail:` fixed skip list; add `.gitignore` support if it proves too rough.
- **Deleting:** a complete read removes documents whose files are gone. A missing root folder or an unreadable subfolder deletes nothing (§12.4).
- **Git uses the installed `git`:** a shallow clone into the data directory, refreshed by `refdesk refresh`, then read as a folder. Public `https://` only. For a private repository, clone it yourself and add the folder, so RefDesk never handles credentials.
- **Git makes its own connections,** so our SSRF guard doesn't cover it. Validate the URL first, allow only the https protocol, turn off redirects and submodules, pin the checked IP address (`http.curloptResolve`; confirm which git versions support it), set a timeout, and pass the URL after `--`. If the address can't be pinned, refuse.
- **Privacy:** search results show the file's full path to the AI client, and the README says so. `pack export` refuses local sources, because a pack would carry private text and paths.

### Tasks

- [ ] `add <path>`: make the path absolute and store it as `file://`, including Windows drive and UNC paths.
- [ ] The folder reader, and the `Store::plan` split. Website behaviour must not change.
- [ ] `add --git <url> [--path docs]`, with the hardened clone and fetch.
- [ ] Delete the clone on `refdesk remove`.
- [ ] `pack export` refuses local sources; `pack import` keeps refusing `file://`.

### Done when

- [ ] Add, edit, delete and rename a file, then refresh: only what changed is re-indexed, and the deleted page is gone.
- [ ] A missing root folder deletes nothing. A symlink pointing outside the folder is not read.
- [ ] Paths with spaces and non-English characters work on Windows and Linux.
- [ ] Git tests use a local repository through a test-only protocol setting. URLs that are `ssh://`, `file://`, `ext::`, start with `-` or point to a private address are refused.
- [ ] The existing website tests pass unchanged.

---

## Part E: local semantic search

Finds "how do I share state between threads" even when the docs only say `Arc<Mutex>`.

### Design

- **Measure before building.** Write about 50 real questions, each with the page that should answer it: half by meaning, half exact names. Record how often full-text search alone puts the right page in the first five. Semantic search ships only if it clearly helps the first half without hurting the second. If it doesn't, record the numbers here and stop.
- **Off by default.** `refdesk semantic enable` downloads a model with a pinned SHA-256, then embeds what is already indexed. Without it, RefDesk stays as small and fast as today.
- **Start with a small static model** (Model2Vec through `model2vec-rs`): it runs on the CPU and needs no ONNX runtime. It is weaker than a full transformer model, so compare it with a small one (`fastembed`) on the same questions before choosing. Check model size and license first.
- **Vectors live in SQLite,** in a new table keyed by chunk and model, written in the same transaction as the chunks. No third store, so the recovery rules don't change.
- **Compare against every vector.** `ponytail:` a full scan is fine for tens of thousands of chunks; add a vector index if the latency check below fails.
- **Merge the two result lists by rank** (reciprocal rank fusion), because their scores aren't comparable. All existing limits apply after the merge.
- **The MCP contract doesn't change:** same tools, inputs and result fields. If the model is missing or broken, log it and use full-text search.
- **Packs carry no vectors:** they are computed on import, so a pack doesn't depend on a model.

### Tasks

- [ ] The question set and a script that prints recall@5 and mean reciprocal rank. Commit the baseline.
- [ ] Compare the candidate models and record the decision here.
- [ ] Migration for the vector table. Changing the model re-embeds everything.
- [ ] `refdesk semantic enable`, `disable` and `status`.
- [ ] Embed inside the existing index, refresh and import flow, with no write transaction open while computing.
- [ ] Merge results in `SearchService`, so the CLI and the MCP server behave the same.
- [ ] Update `CLAUDE.md` and spec §2.2 and §24, which currently rule out embeddings.

### Done when

- [ ] The numbers before and after are in `docs/benchmarks.md`: better on questions by meaning, no worse on exact names.
- [ ] With it on, search p95 stays under 50 ms on the benchmark index, and the memory cost is published. With it off, today's numbers don't move.
- [ ] A crash during embedding recovers, and no chunk is left without a vector unnoticed.
- [ ] `serve` makes no network request, with or without the model.
- [ ] The MCP contract tests pass unchanged.

---

## Not in this phase

- A hosted service, accounts, a web UI, JavaScript rendering, and indexing through MCP.
- `setup --remove`: the README covers the manual steps. Add it if people ask.
- Private Git repositories by URL, PDFs, and watching folders for changes.
