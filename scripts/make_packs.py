"""Crawl catalog entries, export them as packs, and print the catalog entries to paste.

    cargo build --release
    python scripts/make_packs.py --out dist react django@6.0     # these entries
    python scripts/make_packs.py --out dist                      # all that may be redistributed
    python scripts/make_packs.py --out trial --max-pages 8       # quick check of every site

Upload everything in --out to a refdesk-packs release named after --tag, then paste the printed
entries into crates/refdesk-cli/catalog.json. Published files never change: use a new tag.
"""

import argparse
import datetime
import hashlib
import json
import pathlib
import re
import subprocess
import tempfile
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from urllib.parse import urlsplit

ROOT = pathlib.Path(__file__).resolve().parent.parent
PACKS = "https://github.com/Bijay-Shre-stha/refdesk-packs/releases/download"


def label(e):
    return f"{e['name']}@{e['version']}" if e.get("version") else e["name"]


def make(e, args):
    stem = label(e).replace("@", "-") + "-" + args.tag
    out = args.out / f"{stem}.rdpack"
    with tempfile.TemporaryDirectory() as data:
        if args.max_pages:
            (pathlib.Path(data) / "config.toml").write_text(f"[crawler]\nmax_pages = {args.max_pages}\n")

        def refdesk(*cmd, ok=(0,)):
            r = subprocess.run([args.exe, "--data-dir", data, *cmd], capture_output=True, text=True, encoding="utf-8")
            if r.returncode not in ok:
                raise RuntimeError((r.stderr or r.stdout).strip()[-400:])
            return r.stdout

        src = re.search(r"src_\w+", refdesk("add", e["url"], "--name", label(e)))[0]
        # Exit 2: some pages failed. Usual for a big site, so report the counts and carry on.
        report = refdesk("index", src, ok=(0, 2)).splitlines()[0]
        refdesk("pack", "export", src, "-o", str(out))
    body = out.read_bytes()
    text = urllib.request.urlopen(e["license"]["url"].replace("/blob/", "/raw/"), timeout=30).read()
    (args.out / f"{stem}.LICENSE.txt").write_bytes(f"{e['url']}\n{e['license']['name']}\n\n".encode() + text)
    pack = {
        "url": f"{PACKS}/{args.tag}/{out.name}",
        "size": len(body),
        "sha256": hashlib.sha256(body).hexdigest(),
    }
    return report.split(": ", 1)[1], {**e, "pack": pack}


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("names", nargs="*")
    p.add_argument("--out", type=pathlib.Path, required=True)
    p.add_argument("--tag", default=datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d"))
    p.add_argument("--max-pages", type=int)
    p.add_argument("--exe", default=str(ROOT / "target/release/refdesk"))
    args = p.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)

    catalog = json.loads((ROOT / "crates/refdesk-cli/catalog.json").read_text(encoding="utf-8"))
    todo = [e for e in catalog if not args.names or label(e) in args.names or e["name"] in args.names]
    # One crawl per host at a time, so running hosts side by side stays as polite as `index`.
    hosts = {}
    for e in todo:
        if e.get("license"):
            hosts.setdefault(urlsplit(e["url"]).hostname, []).append(e)
        else:
            print(f"skip  {label(e)}: no clear license")

    def crawl(entries):
        done = []
        for e in entries:
            try:
                report, entry = make(e, args)
                print(f"ok    {label(e)}: {entry['pack']['size'] >> 10} KiB, {report}", flush=True)
                done.append(entry)
            except Exception as err:  # one bad site doesn't stop the others
                print(f"FAIL  {label(e)}: {err}", flush=True)
        return done

    with ThreadPoolExecutor(8) as pool:
        made = [e for done in pool.map(crawl, hosts.values()) for e in done]
    (args.out / "entries.json").write_text(json.dumps(made, indent=2) + "\n", encoding="utf-8")
    print(f"{len(made)} packs; their catalog entries are in {args.out / 'entries.json'}")
    if len(made) < sum(map(len, hosts.values())):
        raise SystemExit("some entries failed")


if __name__ == "__main__":
    main()
