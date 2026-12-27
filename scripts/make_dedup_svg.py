"""Writes docs/repeated-pages.svg: pages kept and copies dropped, from docs/benchmarks.md.

Usage: python scripts/make_dedup_svg.py docs/repeated-pages.svg
"""
import re
import sys
from pathlib import Path

doc = Path(__file__).resolve().parent.parent / "docs" / "benchmarks.md"
section = doc.read_text(encoding="utf-8").split("## Repeated pages", 1)[1].split("\n## ", 1)[0]
# | Site | Pages crawled | Pages kept |
ROWS = [(n, int(c), int(k)) for n, c, k in re.findall(r"^\| ([^|]+?) \| (\d+) \| (\d+) \|$", section, re.M)]
if not ROWS:
    sys.exit(f"no rows in the Repeated pages table of {doc.name}")

W, PAD, TOP, ROW_H, BAR_H, GAP = 960, 32, 122, 40, 20, 2
LABEL_W, VALUE_W = 100, 220
scale = (W - 2 * PAD - LABEL_W - VALUE_W) / max(c for _, c, _ in ROWS)  # one linear scale from zero
H = TOP + len(ROWS) * ROW_H + 40


def bar(cls, x, y, w, rounded):
    r = min(4, w / 2) if rounded else 0
    return (f'<path class="{cls}" d="M{x:.1f},{y} H{x + w - r:.1f} q{r},0 {r},{r} v{BAR_H - 2 * r} '
            f'q0,{r} -{r},{r} H{x:.1f} Z"/>')


def words(crawled, kept):
    n = crawled - kept
    return f"{kept} of {crawled} kept, {n} cop{'y' if n == 1 else 'ies'}"


desc = "; ".join(f"{n}: {words(c, k)}" for n, c, k in ROWS)
out = [f'''<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" role="img" aria-labelledby="t d">
<title id="t">Repeated pages RefDesk leaves out of the index</title>
<desc id="d">Pages crawled per site. {desc}.</desc>
<style>
  svg {{ --surface:#ffffff; --text-1:#191919; --text-2:#666666; --s1:#257de0; --s2:#f47230; }}
  @media (prefers-color-scheme: dark) {{
    svg {{ --surface:#191919; --text-1:#efefef; --text-2:#9c9c9c; --s1:#338ced; --s2:#e76624; }}
  }}
  text {{ font-family: -apple-system, "Segoe UI", Helvetica, Arial, sans-serif; fill: var(--text-1); font-size: 13px; }}
  .bg {{ fill: var(--surface); }} .s1 {{ fill: var(--s1); }} .s2 {{ fill: var(--s2); }}
  .h1 {{ font-size: 22px; font-weight: 700; }} .sub {{ font-size: 14px; fill: var(--text-2); }}
  .note {{ font-size: 12px; fill: var(--text-2); }} .val {{ font-weight: 600; }}
</style>
<rect class="bg" width="{W}" height="{H}" rx="12"/>
<text class="h1" x="{PAD}" y="{PAD + 18}">Each page is indexed once</text>
<text class="sub" x="{PAD}" y="{PAD + 42}">Pages crawled per site. Copies are the same text at another URL, such as /a, /a.html and /a?id=heading.</text>
<rect class="s1" x="{PAD}" y="{PAD + 56}" width="12" height="12" rx="3"/><text x="{PAD + 18}" y="{PAD + 67}">Kept</text>
<rect class="s2" x="{PAD + 70}" y="{PAD + 56}" width="12" height="12" rx="3"/><text x="{PAD + 88}" y="{PAD + 67}">Copies left out</text>''']
for i, (name, crawled, kept) in enumerate(ROWS):
    y, x = TOP + i * ROW_H, PAD + LABEL_W
    copies = max((crawled - kept) * scale - GAP, 2)  # one copy still shows
    out.append(f'<text x="{PAD}" y="{y + 15}">{name}</text>')
    out.append(bar("s1", x, y, kept * scale, False))
    out.append(bar("s2", x + kept * scale + GAP, y, copies, True))
    out.append(f'<text class="val" x="{x + kept * scale + GAP + copies + 8:.1f}" y="{y + 15}">{words(crawled, kept)}</text>')
out.append(f'<text class="note" x="{PAD}" y="{H - 20}">One crawl of each site on 2026-12-27. Sites chosen because they had copies; most of the others we packed had none.</text>')
out.append("</svg>\n")
Path(sys.argv[1]).write_text("\n".join(out), encoding="utf-8", newline="\n")
