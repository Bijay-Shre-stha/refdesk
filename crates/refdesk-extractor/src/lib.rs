//! HTML → main content → normalized Markdown (spec §15).
//!
//! Output is deterministic: the same HTML always yields the same Markdown and `content_hash`.

use scraper::{ElementRef, Html, Node, Selector};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extracted {
    pub title: String,
    pub markdown: String,
    /// SHA-256 hex of `markdown`.
    pub content_hash: String,
}

/// Elements rendered as running text inside a paragraph; everything else is a block.
const INLINE: &[&str] = &[
    "a", "abbr", "b", "bdi", "bdo", "br", "cite", "code", "data", "del", "dfn", "em", "i", "img",
    "ins", "kbd", "label", "mark", "q", "s", "samp", "small", "span", "strong", "sub", "sup",
    "time", "u", "var", "wbr",
];

/// Page chrome dropped wherever it appears.
const NOISE_TAGS: &[&str] = &[
    "script", "style", "noscript", "template", "nav", "aside", "button", "form", "input", "select",
    "textarea", "svg", "iframe", "canvas", "dialog",
];

/// Matched as substrings of `class` + `id`, lowercased.
const NOISE_MARKERS: &[&str] = &[
    "cookie",
    "consent",
    "breadcrumb",
    "table-of-contents",
    "rightside",
    "sidebar",
    "hideme",
];

/// Link classes for heading permalinks and rustdoc "Source" links. Only `<a>` is matched:
/// Docusaurus also puts `anchor` on the `<h2>` itself.
const NOISE_LINK_CLASSES: &[&str] = &["anchor", "doc-anchor", "hash-link", "src"];

/// Rustdoc's auto-trait and blanket impl lists (`impl Send for X`, ...): identical on every
/// type page, so they only add noise to search.
const NOISE_IDS: &[&str] = &[
    "synthetic-implementations",
    "synthetic-implementations-list",
    "blanket-implementations",
    "blanket-implementations-list",
];

pub fn extract(html: &str) -> Extracted {
    let doc = Html::parse_document(html);
    let root = main_content(&doc);

    let mut blocks = Vec::new();
    render_blocks(root, &mut blocks);

    // Title = the first rendered h1, so it always matches the Markdown (a dropped h1 in
    // page chrome can't become the title). Blocks are whole lines; code starts with ```.
    let h1 = blocks
        .iter()
        .find_map(|b| b.strip_prefix("# "))
        .map(str::to_owned);
    let title = match h1 {
        Some(t) => t,
        None => {
            let title = doc
                .select(&Selector::parse("title").expect("static selector"))
                .next()
                .map(|t| collapse(&t.text().collect::<String>()))
                .unwrap_or_default();
            if !title.is_empty() {
                blocks.insert(0, format!("# {title}"));
            }
            title
        }
    };

    // A rustdoc page is titled by its item path (`tokio::sync::Mutex`), not "Struct Mutex".
    let title = match rustdoc_item_path(&doc) {
        Some(path) => {
            match blocks.iter_mut().find(|b| b.starts_with("# ")) {
                Some(h1) => *h1 = format!("# {path}"),
                None => blocks.insert(0, format!("# {path}")),
            }
            path
        }
        None => title,
    };

    let markdown = blocks.join("\n\n");
    Extracted {
        title,
        content_hash: refdesk_core::content_hash(&markdown),
        markdown,
    }
}

/// The item path of a rustdoc page (generator meta tag): breadcrumbs + the item name, which is
/// the h1's last word ("Struct Mutex", or "Struct tokio::sync::Mutex" from older rustdoc).
fn rustdoc_item_path(doc: &Html) -> Option<String> {
    let sel = |s| Selector::parse(s).expect("static selector");
    doc.select(&sel(r#"meta[name="generator"][content="rustdoc"]"#))
        .next()?;
    let h1 = doc.select(&sel(".main-heading h1, h1.fqn")).next()?;
    // The h1's text minus its chrome: the copy-path button, older rustdoc's `[src]` links.
    let mut text = String::new();
    for n in h1.descendants() {
        let Some(t) = n.value().as_text() else {
            continue;
        };
        let chrome = n
            .ancestors()
            .filter_map(ElementRef::wrap)
            .take_while(|a| a.id() != h1.id())
            .any(|a| {
                a.value().name() == "button" || a.value().classes().any(|c| c == "out-of-band")
            });
        if !chrome {
            text.push_str(t);
        }
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let name = (*words.last()?).to_string();
    let crumbs: String = doc
        .select(&sel(".rustdoc-breadcrumbs"))
        .next()
        .map(|c| c.text().collect::<String>().split_whitespace().collect())
        .unwrap_or_default();
    // Item pages have breadcrumbs, or are a crate root, or (older rustdoc) a full path in the
    // h1. Anything else ("Rustdoc settings", help pages) keeps its generic title.
    if name.contains("::") || (crumbs.is_empty() && words.first() == Some(&"Crate")) {
        Some(name)
    } else if !crumbs.is_empty() {
        Some(format!("{crumbs}::{name}"))
    } else {
        None
    }
}

/// A single `article` wins over `main` because doc themes (Docusaurus) put the sidebar and
/// TOC inside `main`; then `main`, then `[role=main]`, then the largest text block.
fn main_content(doc: &Html) -> ElementRef<'_> {
    for s in ["article", "main", "[role=main]"] {
        let sel = Selector::parse(s).expect("static selector");
        let mut it = doc.select(&sel);
        if let (Some(el), None) = (it.next(), it.next()) {
            return el;
        }
    }
    largest_block(doc)
}

/// The `body`/`div`/`section` whose direct text-bearing children hold the most text.
fn largest_block(doc: &Html) -> ElementRef<'_> {
    let sel = Selector::parse("body, div, section").expect("static selector");
    let score = |el: &ElementRef| -> usize {
        el.children()
            .filter_map(ElementRef::wrap)
            .filter(|c| {
                matches!(
                    c.value().name(),
                    "p" | "pre"
                        | "ul"
                        | "ol"
                        | "table"
                        | "blockquote"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                ) && !is_noise(*c)
            })
            .map(|c| c.text().map(str::len).sum::<usize>())
            .sum()
    };
    doc.select(&sel)
        .filter(|e| !is_noise(*e))
        .max_by_key(score)
        .unwrap_or_else(|| doc.root_element())
}

fn is_noise(el: ElementRef) -> bool {
    let e = el.value();
    let name = e.name();
    if NOISE_TAGS.contains(&name) {
        return true;
    }
    // Docusaurus wraps the page h1 in `<header>`; only chrome headers/footers have no heading.
    if matches!(name, "header" | "footer") && !has_heading(el) {
        return true;
    }
    if name == "a" && e.classes().any(|c| NOISE_LINK_CLASSES.contains(&c)) {
        return true;
    }
    if e.id().is_some_and(|id| NOISE_IDS.contains(&id)) {
        return true;
    }
    if e.attr("hidden").is_some() || e.attr("aria-hidden") == Some("true") {
        return true;
    }
    if matches!(
        e.attr("role"),
        Some("navigation" | "banner" | "contentinfo" | "complementary" | "search")
    ) {
        return true;
    }
    let tags =
        format!("{} {}", e.attr("class").unwrap_or(""), e.id().unwrap_or("")).to_ascii_lowercase();
    NOISE_MARKERS.iter().any(|m| tags.contains(m))
}

fn has_heading(el: ElementRef) -> bool {
    el.descendants()
        .filter_map(ElementRef::wrap)
        .any(|e| matches!(e.value().name(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6"))
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Renders `el`'s children as Markdown blocks. Runs of inline content become one paragraph.
// ponytail: recursion depth = HTML nesting depth. Fine to 20k levels (html5ever's own
// quadratic parse dominates long before); add a depth cap if hostile pages overflow the stack.
fn render_blocks(el: ElementRef, out: &mut Vec<String>) {
    let mut para = String::new();
    for child in el.children() {
        match child.value() {
            Node::Text(t) => para.push_str(t),
            Node::Element(_) => {
                let c = ElementRef::wrap(child).expect("element node");
                if is_noise(c) {
                    continue;
                }
                if INLINE.contains(&c.value().name()) {
                    inline(c, &mut para);
                } else {
                    flush(&mut para, out);
                    block(c, out);
                }
            }
            _ => {}
        }
    }
    flush(&mut para, out);
}

fn flush(para: &mut String, out: &mut Vec<String>) {
    let s = collapse(para);
    if !s.is_empty() {
        // Plain text starting with `#` would read as a heading (and become the title).
        out.push(if s.starts_with('#') {
            format!("\\{s}")
        } else {
            s
        });
    }
    para.clear();
}

fn block(el: ElementRef, out: &mut Vec<String>) {
    match el.value().name() {
        h @ ("h1" | "h2" | "h3" | "h4" | "h5" | "h6") => {
            let mut s = String::new();
            inline_children(el, &mut s);
            let text = collapse(&s);
            if !text.is_empty() {
                let level = (h.as_bytes()[1] - b'0') as usize;
                out.push(format!("{} {text}", "#".repeat(level)));
            }
        }
        "pre" => {
            if let Some(code) = code_block(el) {
                out.push(code);
            }
        }
        "ul" | "ol" => list(el, out),
        "table" => table(el, out),
        "blockquote" => {
            let mut inner = Vec::new();
            render_blocks(el, &mut inner);
            if !inner.is_empty() {
                let quoted: Vec<String> = inner
                    .join("\n\n")
                    .lines()
                    .map(|l| {
                        if l.is_empty() {
                            ">".into()
                        } else {
                            format!("> {l}")
                        }
                    })
                    .collect();
                out.push(quoted.join("\n"));
            }
        }
        "hr" => {}
        _ => render_blocks(el, out),
    }
}

fn inline(el: ElementRef, s: &mut String) {
    match el.value().name() {
        "code" => {
            let text = collapse(&el.text().collect::<String>());
            if !text.is_empty() {
                // The delimiter must be longer than any backtick run inside (CommonMark).
                let tick = "`".repeat(longest_backtick_run(&text) + 1);
                if text.contains('`') {
                    s.push_str(&format!("{tick} {text} {tick}"));
                } else {
                    s.push_str(&format!("{tick}{text}{tick}"));
                }
            }
        }
        "a" => {
            let mut inner = String::new();
            inline_children(el, &mut inner);
            let text = collapse(&inner);
            let href = el.value().attr("href").unwrap_or("").trim();
            if text.is_empty() {
                return;
            }
            if href.is_empty() || href.starts_with('#') || href.starts_with("javascript:") {
                s.push_str(&text);
            } else {
                s.push_str(&format!("[{text}]({href})"));
            }
        }
        "img" => {
            let alt = collapse(el.value().attr("alt").unwrap_or(""));
            if !alt.is_empty() {
                let src = el.value().attr("src").unwrap_or("").trim();
                s.push_str(&format!("![{alt}]({src})"));
            }
        }
        "br" | "wbr" => s.push(' '),
        _ => inline_children(el, s),
    }
}

fn inline_children(el: ElementRef, s: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => s.push_str(t),
            Node::Element(_) => {
                let c = ElementRef::wrap(child).expect("element node");
                if is_noise(c) {
                } else if INLINE.contains(&c.value().name()) {
                    inline(c, s);
                } else {
                    // A block flattened into inline text must not glue words together.
                    s.push(' ');
                    inline(c, s);
                    s.push(' ');
                }
            }
            _ => {}
        }
    }
}

fn longest_backtick_run(s: &str) -> usize {
    s.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// Fenced code block; the language comes from the first `language-x` class on the `pre`
/// or anything inside it. `<br>` is a line break (Prism/Docusaurus render lines that way).
fn code_block(pre: ElementRef) -> Option<String> {
    let lang = pre
        .descendants()
        .filter_map(ElementRef::wrap)
        .find_map(|e| {
            e.value()
                .classes()
                .find_map(|c| c.strip_prefix("language-"))
        })
        .unwrap_or("");
    let mut code = String::new();
    pre_text(pre, &mut code);
    let code = code.trim_matches('\n').trim_end();
    if code.trim().is_empty() {
        return None;
    }
    // The fence must be longer than any backtick run inside the code.
    let fence = "`".repeat(longest_backtick_run(code).max(2) + 1);
    Some(format!("{fence}{lang}\n{code}\n{fence}"))
}

fn pre_text(el: ElementRef, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => out.push_str(t),
            Node::Element(e) if e.name() == "br" => out.push('\n'),
            Node::Element(_) => {
                let c = ElementRef::wrap(child).expect("element node");
                if !is_noise(c) {
                    pre_text(c, out);
                }
            }
            _ => {}
        }
    }
}

fn list(el: ElementRef, out: &mut Vec<String>) {
    let ordered = el.value().name() == "ol";
    let mut n: u64 = el
        .value()
        .attr("start")
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(1);
    let mut items = Vec::new();
    for li in el.children().filter_map(ElementRef::wrap) {
        if li.value().name() != "li" || is_noise(li) {
            continue;
        }
        let mut body = Vec::new();
        render_blocks(li, &mut body);
        if body.is_empty() {
            continue;
        }
        let marker = if ordered {
            format!("{n}. ")
        } else {
            "- ".to_string()
        };
        n = n.saturating_add(1);
        let pad = " ".repeat(marker.len());
        let lines: Vec<String> = body
            .join("\n")
            .lines()
            .enumerate()
            .map(|(i, l)| match (i, l.is_empty()) {
                (0, _) => format!("{marker}{l}"),
                (_, true) => String::new(),
                _ => format!("{pad}{l}"),
            })
            .collect();
        items.push(lines.join("\n"));
    }
    if !items.is_empty() {
        out.push(items.join("\n"));
    }
}

fn table(el: ElementRef, out: &mut Vec<String>) {
    // Only this table's rows: a nested table is flattened into its cell's text instead.
    let own_row = |tr: &ElementRef| {
        tr.ancestors()
            .filter_map(ElementRef::wrap)
            .find(|a| a.value().name() == "table")
            .is_some_and(|t| t.id() == el.id())
    };
    let rows: Vec<Vec<String>> = el
        .descendants()
        .filter_map(ElementRef::wrap)
        .filter(|e| e.value().name() == "tr" && own_row(e))
        .map(|tr| {
            tr.children()
                .filter_map(ElementRef::wrap)
                .filter(|c| matches!(c.value().name(), "th" | "td"))
                .map(|c| {
                    let mut s = String::new();
                    inline_children(c, &mut s);
                    collapse(&s).replace('|', "\\|")
                })
                .collect()
        })
        .filter(|r: &Vec<String>| !r.is_empty())
        .collect();
    let Some(width) = rows.iter().map(Vec::len).max() else {
        return;
    };
    let line = |cells: &[String]| {
        let padded: Vec<&str> = (0..width)
            .map(|i| cells.get(i).map_or("", String::as_str))
            .collect();
        format!("| {} |", padded.join(" | "))
    };
    let mut lines = vec![line(&rows[0]), format!("|{}", " --- |".repeat(width))];
    lines.extend(rows[1..].iter().map(|r| line(r)));
    out.push(lines.join("\n"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_picks_largest_block_and_drops_chrome() {
        let html = r#"<html><head><title>Fallback Page</title></head><body>
            <div id="cookie-banner"><p>We use cookies to improve things.</p></div>
            <div class="menu"><p>Home</p></div>
            <div class="content">
              <p>First paragraph with <code>a`b</code> and a <a href="/x">link</a>.</p>
              <pre><code class="language-rust">fn main() {
    println!("```");
}</code></pre>
              <script>alert(1)</script>
            </div></body></html>"#;
        let e = extract(html);
        assert_eq!(e.title, "Fallback Page");
        assert_eq!(
            e.markdown,
            "# Fallback Page\n\n\
             First paragraph with `` a`b `` and a [link](/x).\n\n\
             ````rust\nfn main() {\n    println!(\"```\");\n}\n````"
        );
        assert_eq!(e.content_hash, refdesk_core::content_hash(&e.markdown));
    }
    /// Regressions from the PR #4 review.
    #[test]
    fn review_edge_cases() {
        let md = |html: &str| extract(&format!("<main>{html}</main>")).markdown;
        // Nested table: inner text once, inside its cell, not as an extra outer row.
        assert_eq!(
            md("<table><tr><td>outer<table><tr><td>inner</td></tr></table></td></tr></table>"),
            "| outer inner |\n| --- |"
        );
        // Plain text starting with `#` is escaped and never becomes the title.
        let e = extract("<title>Real</title><main><p># not a heading</p></main>");
        assert_eq!(
            (e.title.as_str(), e.markdown.as_str()),
            ("Real", "# Real\n\n\\# not a heading")
        );
        // Inline code delimiter is longer than any backtick run inside.
        assert_eq!(md("<p>x <code>a``b</code> y</p>"), "x ``` a``b ``` y");
        // A huge `start` must not overflow.
        assert_eq!(
            md(r#"<ol start="18446744073709551615"><li>a</li><li>b</li></ol>"#),
            "18446744073709551615. a\n18446744073709551615. b"
        );
    }

    #[test]
    fn rustdoc_pages_are_titled_by_item_path() {
        let head = r#"<head><meta name="generator" content="rustdoc"><title>Mutex in lockbox::sync - Rust</title></head>"#;
        // Current rustdoc: crate path in breadcrumbs, item name in the h1.
        let current = format!(
            r#"<html>{head}<body><nav class="sidebar"><a href="all.html">All Items</a></nav>
            <main><section id="main-content"><div class="main-heading">
              <div class="rustdoc-breadcrumbs"><a href="../index.html">lockbox</a>::<wbr><a href="index.html">sync</a></div>
              <h1>Struct <span class="struct">Mutex</span>&nbsp;<button id="copy-path">Copy item path</button></h1>
              <span class="sub-heading"><a class="src" href="../src/lockbox/sync.rs.html">Source</a></span></div>
            <pre class="rust item-decl"><code>pub struct Mutex&lt;T: ?<a class="trait" href="x">Sized</a>&gt; {{ <span class="comment">/* private fields */</span> }}</code></pre>
            <div class="docblock"><p>A mutual exclusion lock.</p></div>
            <h2 id="synthetic-implementations">Auto Trait Implementations</h2>
            <div id="synthetic-implementations-list"><h3>impl Send for Mutex</h3></div>
            <h2 id="blanket-implementations">Blanket Implementations</h2>
            <div id="blanket-implementations-list"><h3>impl From for T</h3></div>
            </section></main></body></html>"#
        );
        let e = extract(&current);
        assert_eq!(e.title, "lockbox::sync::Mutex");
        assert!(
            e.markdown.starts_with("# lockbox::sync::Mutex\n\n"),
            "{}",
            e.markdown
        );
        assert!(
            e.markdown
                .contains("```\npub struct Mutex<T: ?Sized> { /* private fields */ }\n```"),
            "{}",
            e.markdown
        );
        for gone in [
            "All Items",
            "Copy item path",
            "Source",
            "impl Send",
            "impl From",
            "Auto Trait",
        ] {
            assert!(!e.markdown.contains(gone), "{gone} kept:\n{}", e.markdown);
        }

        // Older rustdoc (still on docs.rs): the full path is in `h1.fqn`, `[src]` out of band.
        let older = format!(
            r#"<html>{head}<body><section id="main" class="content">
            <h1 class="fqn"><span class="in-band">Struct <a href="../index.html">lockbox</a>::<wbr><a href="index.html">sync</a>::<wbr><a class="struct">Mutex</a></span><span class="out-of-band"><a class="srclink" href="x">[src]</a></span></h1>
            <pre class="rust struct">pub struct Mutex&lt;T&gt; {{ /* fields omitted */ }}</pre></section></body></html>"#
        );
        assert_eq!(extract(&older).title, "lockbox::sync::Mutex");

        // A rustdoc page that isn't an item (no breadcrumbs, not a crate root) keeps its h1.
        let settings = format!(
            r#"<html>{head}<body><main><div class="main-heading"><h1>Rustdoc settings</h1></div><p>x</p></main></body></html>"#
        );
        assert_eq!(extract(&settings).title, "Rustdoc settings");
        let root = format!(
            r#"<html>{head}<body><main><div class="main-heading"><h1>Crate <span>lockbox</span></h1></div><p>x</p></main></body></html>"#
        );
        assert_eq!(extract(&root).title, "lockbox");

        // Not rustdoc: the generic title is untouched.
        let plain = "<html><body><main><h1>Struct Mutex</h1><p>x</p></main></body></html>";
        assert_eq!(extract(plain).title, "Struct Mutex");
    }
}
