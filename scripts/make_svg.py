"""Writes docs/benchmark.svg for the run recorded in docs/benchmarks.md.

PANELS holds the run's unrounded numbers, so the ratios are exact. Before writing,
every value the chart shows is checked against the Results section of
docs/benchmarks.md, and the script fails if the two disagree.
Usage: python scripts/make_svg.py docs/benchmark.svg
"""
import sys
from pathlib import Path

# (title, subtitle, unit, refdesk, docs-mcp-server, decimals: one int, or (refdesk, docs-mcp-server))
PANELS = [
    ("Cold start", "launch to first tools/list, median of 10", "ms", 48.8, 4915.1, 0),
    ("Search latency, p50", "search_docs over stdio, 200 calls", "ms", 1.96, 24.52, 1),
    ("Idle memory", "resident memory, 5 s after start", "MiB", 8.2, 349, 0),
    ("Search latency, p95", "search_docs over stdio, 200 calls", "ms", 12.77, 42.03, 1),
    ("Peak memory", "resident memory during the queries", "MiB", 15.2, 359.7, 0),
    ("Install size", "binary vs node_modules (Node not counted)", "MB", 18.9, 478.4, (1, 0)),
    ("Index time", "crawl + index from empty; network-bound", "s", 33.1, 113.7, 0),
    ("Index size on disk", "SQLite full text + Tantivy index", "MB", 10.2, 8.9, 1),
]

W, PAD, GAP_X = 960, 32, 40
COLS = 2
PW = (W - 2 * PAD - GAP_X) // COLS          # panel width
PH = 118                                     # panel height
TOP = 128
LABEL_W, VALUE_W = 128, 78
BAR_MAX = PW - LABEL_W - VALUE_W
BAR_H, BAR_GAP = 16, 2                       # thin bars, 2px surface gap
ROWS = (len(PANELS) + COLS - 1) // COLS
H = TOP + ROWS * PH + 96

TOOLS = "RefDesk: 5, all read-only. docs-mcp-server: 12, including scrape_docs, remove_docs and fetch_url (any URL)."

def fmt(v, d):
    return f"{v:,.{d}f}"

def shown(p):
    """The two value labels a panel draws, e.g. ("49 ms", "4,915 ms")."""
    _, _, unit, a, b, d = p
    da, db = d if isinstance(d, tuple) else (d, d)
    return f"{fmt(a, da)} {unit}", f"{fmt(b, db)} {unit}"

doc = Path(__file__).resolve().parent.parent / "docs" / "benchmarks.md"
results = doc.read_text(encoding="utf-8").split("## Results", 1)[1]
missing = [v for p in PANELS for v in shown(p) if v not in results]
if missing:
    sys.exit(f"{doc.name} Results doesn't show: {', '.join(missing)}. Update one of them so they agree.")

def bar(x, y, w):
    """Bar anchored at the left baseline, 4px rounded data end on the right."""
    w = max(w, 3)
    r = min(4, w / 2)
    return (f'<path class="{{cls}}" d="M{x},{y} H{x + w - r} Q{x + w},{y} {x + w},{y + r} '
            f'V{y + BAR_H - r} Q{x + w},{y + BAR_H} {x + w - r},{y + BAR_H} H{x} Z"/>')

def ratio_text(unit, a, b):
    if a <= b:
        k = b / a
        word = "faster" if unit in ("ms", "s") else "smaller"
        return f"{k:.0f}× {word}" if k >= 10 else f"{k:.1f}× {word}"
    return f"RefDesk {(a / b - 1) * 100:.0f}% larger"

out = [f'''<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" role="img" aria-labelledby="t d">
<title id="t">RefDesk vs docs-mcp-server benchmark</title>
<desc id="d">Same 113-page site (the Rust book), same laptop. Lower is better on every metric. ''' +
       "; ".join("{}: RefDesk {}, docs-mcp-server {}".format(p[0], *shown(p)) for p in PANELS) +
       f'''. MCP tools: {TOOLS}</desc>
<style>
  svg {{ --surface:#ffffff; --text-1:#191919; --text-2:#666666; --rule:#e5e5e5; --s1:#257de0; --s2:#f47230; }}
  @media (prefers-color-scheme: dark) {{
    svg {{ --surface:#191919; --text-1:#efefef; --text-2:#9c9c9c; --rule:#333333; --s1:#338ced; --s2:#e76624; }}
  }}
  text {{ font-family: -apple-system, "Segoe UI", Helvetica, Arial, sans-serif; fill: var(--text-1); }}
  .bg {{ fill: var(--surface); }}
  .h1 {{ font-size: 22px; font-weight: 700; }}
  .sub, .note, .ps {{ fill: var(--text-2); }}
  .sub {{ font-size: 14px; }} .note {{ font-size: 12px; }}
  .pt {{ font-size: 15px; font-weight: 600; }} .ps {{ font-size: 12px; }}
  .ratio {{ font-size: 15px; font-weight: 700; text-anchor: end; }}
  .lbl {{ font-size: 13px; }} .val {{ font-size: 13px; font-weight: 600; }}
  .rule {{ stroke: var(--rule); stroke-width: 1; }}
  .s1 {{ fill: var(--s1); }} .s2 {{ fill: var(--s2); }}
</style>
<rect class="bg" width="{W}" height="{H}" rx="12"/>
<text class="h1" x="{PAD}" y="{PAD + 18}">RefDesk vs docs-mcp-server</text>
<text class="sub" x="{PAD}" y="{PAD + 42}">Same 113-page site (the Rust book), same laptop, served over MCP stdio. Lower is better on every metric.</text>
<rect class="s1" x="{PAD}" y="{PAD + 60}" width="12" height="12" rx="3"/><text class="lbl" x="{PAD + 18}" y="{PAD + 71}">RefDesk 0.1.0</text>
<rect class="s2" x="{PAD + 140}" y="{PAD + 60}" width="12" height="12" rx="3"/><text class="lbl" x="{PAD + 158}" y="{PAD + 71}">docs-mcp-server 3.6.1 (full-text search)</text>''']

for i, (title, subtitle, unit, a, b, d) in enumerate(PANELS):
    col, row = i % COLS, i // COLS
    x0 = PAD + col * (PW + GAP_X)
    y0 = TOP + row * PH
    scale = BAR_MAX / max(a, b)                # each panel: its own linear scale from zero
    out.append(f'<line class="rule" x1="{x0}" y1="{y0}" x2="{x0 + PW}" y2="{y0}"/>')
    out.append(f'<text class="pt" x="{x0}" y="{y0 + 24}">{title}</text>')
    out.append(f'<text class="ratio" x="{x0 + PW}" y="{y0 + 24}">{ratio_text(unit, a, b)}</text>')
    out.append(f'<text class="ps" x="{x0}" y="{y0 + 42}">{subtitle}</text>')
    labels = shown(PANELS[i])
    for j, (name, v, cls) in enumerate([("RefDesk", a, "s1"), ("docs-mcp-server", b, "s2")]):
        y = y0 + 56 + j * (BAR_H + BAR_GAP + 6)
        bx = x0 + LABEL_W
        w = v * scale
        out.append(f'<text class="lbl" x="{x0}" y="{y + 12.5}">{name}</text>')
        out.append(bar(bx, y, w).format(cls=cls))
        out.append(f'<text class="val" x="{bx + max(w, 3) + 8}" y="{y + 12.5}">{labels[j]}</text>')

fy = TOP + ROWS * PH
out.append(f'<line class="rule" x1="{PAD}" y1="{fy}" x2="{W - PAD}" y2="{fy}"/>')
out.append(f'<text class="pt" x="{PAD}" y="{fy + 28}">MCP tools exposed to the agent</text>')
out.append(f'<text class="lbl" x="{PAD}" y="{fy + 50}"><tspan font-weight="600">{TOOLS.split(". ", 1)[0]}.</tspan> {TOOLS.split(". ", 1)[1]}</text>')
out.append(f'<text class="note" x="{PAD}" y="{fy + 76}">Intel i5-1035G1, 16 GB, SSD, Windows 11 · 2026-12-17 · one run; index time depends on the network. Method, raw numbers and caveats: docs/benchmarks.md</text>')
out.append("</svg>\n")

open(sys.argv[1], "w", encoding="utf-8").write("\n".join(out))
