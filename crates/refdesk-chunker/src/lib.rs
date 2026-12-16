//! Normalized Markdown → deterministic chunks (spec §8).
//!
//! **Word** = a whitespace-separated token (`str::split_whitespace`). All limits
//! (target/min/max/overlap) count these.
// ponytail: unspaced CJK text counts as one word per run, so a long CJK paragraph is one
// "word" and is never split. Count CJK chars individually if CJK sources matter.

use refdesk_core::config::Chunking;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub chunk_index: u32,
    /// Nearest heading above this chunk; `None` for text before the first heading.
    pub heading: Option<String>,
    pub content: String,
    pub word_count: u32,
}

pub fn word_count(s: &str) -> usize {
    s.split_whitespace().count()
}

/// Splits by heading, packs paragraph-level units up to `target_words`, keeps code
/// fences whole (oversized ones split at line boundaries), prefixes each continuation
/// chunk with `overlap_words` from the one before, and merges a tiny trailing chunk.
pub fn chunk(markdown: &str, cfg: &Chunking) -> Vec<Chunk> {
    let (target, min, max, overlap) = (
        cfg.target_words as usize,
        cfg.min_words as usize,
        cfg.max_words as usize,
        cfg.overlap_words as usize,
    );
    // Body budget leaves room for the overlap, so no chunk exceeds `max`.
    // Config validation guarantees overlap < target <= max; saturate anyway, since the
    // fields are public and a hand-built `Chunking` must not underflow or loop on 0.
    let body_max = max.saturating_sub(overlap).max(1);
    let limit = target.min(body_max).max(1);

    let mut out = Vec::new();
    for (heading, units) in sections(markdown) {
        // Pack units into parts of at most `limit` words: (units, word count).
        let mut parts: Vec<(Vec<String>, usize)> = Vec::new();
        for u in units.into_iter().flat_map(|u| split_unit(u, limit)) {
            let w = word_count(&u);
            match parts.last_mut() {
                Some((p, n)) if *n + w <= limit => {
                    p.push(u);
                    *n += w;
                }
                _ => parts.push((vec![u], w)),
            }
        }
        let k = parts.len();
        if k >= 2 && parts[k - 1].1 < min && parts[k - 2].1 + parts[k - 1].1 <= body_max {
            let (last, ln) = parts.pop().expect("k >= 2");
            let (p, n) = parts.last_mut().expect("k >= 2");
            p.extend(last);
            *n += ln;
        }

        let mut prev: Option<&[String]> = None;
        for (p, _) in &parts {
            let body = p.join("\n\n");
            let content = match prev.map(|pp| overlap_text(pp, overlap)) {
                Some(o) if !o.is_empty() => format!("{o}\n\n{body}"),
                _ => body,
            };
            out.push(Chunk {
                chunk_index: out.len() as u32,
                heading: heading.clone(),
                word_count: word_count(&content) as u32,
                content,
            });
            prev = Some(p);
        }
    }
    out
}

/// The last `n` words of the previous chunk's trailing prose. Code is never cut into
/// overlap: walking back stops at the first fence.
fn overlap_text(prev: &[String], n: usize) -> String {
    let mut words: Vec<&str> = Vec::new();
    for u in prev.iter().rev() {
        if is_fence(u) || words.len() >= n {
            break;
        }
        let mut w: Vec<&str> = u.split_whitespace().collect();
        w.extend(words);
        words = w;
    }
    words[words.len().saturating_sub(n)..].join(" ")
}

fn is_fence(unit: &str) -> bool {
    unit.lines().next().and_then(fence_open).is_some()
}

/// `(char, len)` when `line` opens a fence: 3+ backticks or tildes. A backtick fence's info
/// string can't contain a backtick (CommonMark), so inline code like ``` a``b ``` isn't one.
fn fence_open(line: &str) -> Option<(char, usize)> {
    let t = line.trim_start();
    let c = t.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = t.chars().take_while(|&x| x == c).count();
    // `c` is ASCII, so `n` chars are `n` bytes.
    (n >= 3 && !(c == '`' && t[n..].contains('`'))).then_some((c, n))
}

/// A closing fence: only the fence char, at least as many as the opener.
fn fence_closes(line: &str, (c, n): (char, usize)) -> bool {
    let t = line.trim();
    t.len() >= n && t.chars().all(|x| x == c)
}

fn heading(line: &str) -> Option<String> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    let rest = line[hashes..].strip_prefix(' ')?;
    (1..=6).contains(&hashes).then(|| rest.trim().to_string())
}

type Section = (Option<String>, Vec<String>);

/// Sections split at headings; each holds its units (blank-line separated blocks, or one
/// whole code fence). The heading line is the section's first unit. A heading with no body
/// (e.g. `## Methods` directly above `### push`) is folded into the next section.
fn sections(md: &str) -> Vec<Section> {
    let mut secs: Vec<Section> = vec![(None, Vec::new())];
    let mut buf: Vec<&str> = Vec::new();
    let mut fence: Option<(char, usize)> = None; // the open fence

    fn flush(buf: &mut Vec<&str>, secs: &mut [Section]) {
        if !buf.is_empty() {
            secs.last_mut().expect("non-empty").1.push(buf.join("\n"));
            buf.clear();
        }
    }

    for line in md.lines() {
        if let Some(f) = fence {
            buf.push(line);
            if fence_closes(line, f) {
                fence = None;
                flush(&mut buf, &mut secs);
            }
            continue;
        }
        if let Some(f) = fence_open(line) {
            flush(&mut buf, &mut secs);
            fence = Some(f);
            buf.push(line);
        } else if line.trim().is_empty() {
            flush(&mut buf, &mut secs);
        } else if let Some(h) = heading(line) {
            flush(&mut buf, &mut secs);
            let last = secs.last().expect("non-empty");
            let mut units = if last.0.is_some() && last.1.iter().all(|u| heading(u).is_some()) {
                secs.pop().expect("non-empty").1
            } else {
                Vec::new()
            };
            units.push(line.to_string());
            secs.push((Some(h), units));
        } else {
            buf.push(line);
        }
    }
    flush(&mut buf, &mut secs); // also closes an unterminated fence
    secs.retain(|(_, u)| !u.is_empty());
    secs
}

/// Splits a unit over `limit` words: code at line boundaries (each piece re-fenced; a single
/// line over the budget is split at whitespace, the only way to respect `max`), prose at
/// word boundaries.
fn split_unit(unit: String, limit: usize) -> Vec<String> {
    if word_count(&unit) <= limit {
        return vec![unit];
    }
    if !is_fence(&unit) {
        let words: Vec<&str> = unit.split_whitespace().collect();
        return words.chunks(limit).map(|c| c.join(" ")).collect();
    }
    let lines: Vec<&str> = unit.lines().collect();
    let open = lines[0];
    let f = fence_open(open).expect("is_fence checked");
    let marker = f.0.to_string().repeat(f.1);
    let closed = lines.len() > 1 && fence_closes(lines[lines.len() - 1], f);
    let body = &lines[1..if closed { lines.len() - 1 } else { lines.len() }];
    // Fence lines cost a word each ("```rust", "```").
    let budget = limit.saturating_sub(2).max(1);

    let mut pieces: Vec<String> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut n = 0;
    for &l in body {
        let w = word_count(l);
        if !cur.is_empty() && n + w > budget {
            pieces.push(std::mem::take(&mut cur).join("\n"));
            n = 0;
        }
        if w > budget {
            let words: Vec<&str> = l.split_whitespace().collect();
            pieces.extend(words.chunks(budget).map(|c| c.join(" ")));
            continue;
        }
        cur.push(l);
        n += w;
    }
    if !cur.is_empty() {
        pieces.push(cur.join("\n"));
    }
    pieces
        .into_iter()
        .map(|p| format!("{open}\n{p}\n{marker}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Chunking {
        Chunking::default() // 300 / 50 / 500, overlap 50
    }

    fn prose(prefix: &str, n: usize) -> String {
        (0..n)
            .map(|i| format!("{prefix}{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn deterministic() {
        let md = format!("# A\n\n{}\n\n## B\n\n{}", prose("a", 700), prose("b", 120));
        assert_eq!(chunk(&md, &cfg()), chunk(&md, &cfg()));
    }

    #[test]
    fn respects_max_and_overlaps() {
        // Many paragraphs, plus one oversized paragraph that must be word-split.
        let paras: Vec<String> = (0..30).map(|i| prose(&format!("p{i}w"), 40)).collect();
        let md = format!(
            "# Guide\n\n{}\n\n{}",
            paras.join("\n\n"),
            prose("big", 1200)
        );
        let chunks = chunk(&md, &cfg());
        assert!(chunks.len() > 3);
        for (i, c) in chunks.iter().enumerate() {
            assert_eq!(c.chunk_index, i as u32);
            assert!(c.word_count <= 500, "chunk {i} has {} words", c.word_count);
            assert_eq!(c.heading.as_deref(), Some("Guide"));
        }
        for w in chunks.windows(2) {
            let prev: Vec<&str> = w[0].content.split_whitespace().collect();
            let tail = prev[prev.len() - 50..].join(" ");
            assert!(w[1].content.starts_with(&tail), "missing overlap");
        }
    }

    #[test]
    fn code_is_kept_whole_or_split_on_lines() {
        let small = "```rust\nfn a() {}\n\nfn b() {}\n```";
        let big_lines: Vec<String> = (0..200).map(|i| format!("let x{i} = {i} + 1;")).collect();
        let big = format!("```rust\n{}\n```", big_lines.join("\n"));
        let md = format!("# Code\n\n{small}\n\n{big}");
        let chunks = chunk(&md, &cfg());
        assert!(chunks[0].content.contains(small), "small fence split");
        let mut seen = Vec::new();
        for c in &chunks {
            assert!(c.word_count <= 500);
            // Every fence opened in a chunk is closed in the same chunk.
            assert_eq!(c.content.matches("```").count() % 2, 0, "{}", c.content);
            seen.extend(c.content.lines().filter(|l| l.starts_with("let ")));
        }
        // Each code line appears whole and exactly once (code never goes into overlap).
        assert_eq!(
            seen,
            big_lines.iter().map(String::as_str).collect::<Vec<_>>()
        );
    }

    #[test]
    fn tiny_trailing_chunk_is_merged() {
        // [heading + a200] [b295] [c10] → c10 can't fit b's part, is < min, so it merges.
        let md = format!(
            "# T\n\n{}\n\n{}\n\n{}",
            prose("a", 200),
            prose("b", 295),
            prose("c", 10)
        );
        let chunks = chunk(&md, &cfg());
        assert_eq!(chunks.len(), 2);
        assert!(
            chunks[1]
                .content
                .ends_with("b294\n\nc0 c1 c2 c3 c4 c5 c6 c7 c8 c9")
        );
    }

    #[test]
    fn heading_context_and_empty_headings_fold() {
        let md = "intro text\n\n# Vec\n\n## Methods\n\n### push\n\nAppends an element.";
        let chunks = chunk(md, &cfg());
        let heads: Vec<_> = chunks.iter().map(|c| c.heading.as_deref()).collect();
        assert_eq!(heads, [None, Some("push")]);
        assert_eq!(
            chunks[1].content,
            "# Vec\n\n## Methods\n\n### push\n\nAppends an element."
        );
        // `#` lines inside code are not headings.
        let md = "# Shell\n\n```bash\n# install\nnpm i\n```";
        assert_eq!(chunk(md, &cfg()).len(), 1);
    }

    /// Regressions from the PR #4 review.
    #[test]
    fn fence_edge_cases() {
        // Tilde fences are code: `#` inside is not a heading, blank lines don't split it.
        let c = chunk("# T\n\n~~~\n# comment\n\nx\n~~~", &cfg());
        assert_eq!(c.len(), 1);
        assert!(c[0].content.ends_with("~~~\n# comment\n\nx\n~~~"));
        // Inline code with a backtick run is a paragraph, not a fence opener.
        let c = chunk("``` a``b ``` text\n\n# Next\n\nbody", &cfg());
        assert_eq!(c.len(), 2);
        // An oversized fence closed by a longer run splits into balanced pieces.
        let body: Vec<String> = (0..200).map(|i| format!("let x{i} = {i};")).collect();
        let md = format!("```\n{}\n````", body.join("\n"));
        for c in chunk(&md, &cfg()) {
            let fences = c.content.lines().filter(|l| l.starts_with("```")).count();
            assert_eq!(fences % 2, 0, "{}", c.content);
            assert!(!c.content.contains("````"), "closer kept as code");
        }
        // A single line longer than the limit is split so no chunk exceeds `max`.
        let md = format!("```\n{}\n```", vec!["w"; 1200].join(" "));
        let c = chunk(&md, &cfg());
        assert!(c.iter().all(|c| c.word_count <= 500));
        let words = c.iter().flat_map(|c| c.content.split_whitespace());
        assert_eq!(words.filter(|w| *w == "w").count(), 1200, "no word lost");
    }

    #[test]
    fn unicode_does_not_panic() {
        let md = format!(
            "# 安装 🚀\n\n你好 世界 🎉 emoji ✨ text\n\n{}",
            "東京 タワー 🗼 ".repeat(400)
        );
        let chunks = chunk(&md, &cfg());
        assert_eq!(word_count("你好 世界 🎉"), 3);
        assert_eq!(chunks[0].heading.as_deref(), Some("安装 🚀"));
        assert!(chunks.len() >= 4);
        assert!(chunks.iter().all(|c| c.word_count <= 500));
    }
}
