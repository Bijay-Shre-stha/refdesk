# Phase 4: Extraction & chunking

**Goal:** HTML → clean, canonical Markdown → deterministic chunks.

**Read:** spec §8, §15.
**Skills:** `ponytail:ponytail`, `ecc:rust-patterns`, `ecc:rust-testing`, `ecc:tdd-workflow`.

## Tasks

- [x] `crates/refdesk-extractor` (scraper): find the main content (`main`, `article`, `[role=main]`, then fall back to the largest text block) and strip nav, header, footer, aside, cookie banners and script/style.
- [x] Markdown normalization: title, headings h1–h6, paragraphs, lists, links, tables where practical, fenced code blocks **with a language** when a `class="language-x"` is present, inline code, and image alt text. Collapse whitespace.
- [x] `content_hash` = a stable hash of the normalized Markdown.
- [x] `crates/refdesk-chunker`: split by heading, carry the heading context, prefer paragraph boundaries, keep code fences whole, and split oversized code at line boundaries. Use 300/50/500 words with 50 words of overlap from config, merge small trailing chunks, and assign `chunk_index`.
- [x] Word count = whitespace-split tokens. Document this definition (`refdesk-chunker` crate docs).

## Done when

- [x] Golden tests: a few saved HTML fixtures (for example rustdoc-like and docusaurus-like pages, kept in the repo) → expected Markdown.
- [x] Chunk tests: determinism (same input gives identical output twice), max size is respected, overlap is present, a code block is never split mid-line, and a tiny trailing chunk is merged.
- [x] Unicode text (CJK and emoji) doesn't panic and counts sensibly.
- [x] Commit-and-push checkpoint.
