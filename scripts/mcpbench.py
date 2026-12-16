"""MCP stdio benchmark client (method: docs/benchmarks.md). Needs: pip install psutil.

usage: python scripts/mcpbench.py <tool-name> <args-json-template> -- <server command...>
  args template: JSON with "{q}" where the query goes, e.g. '{"query": "{q}"}'
  --list-tools: print the server's tools and exit
"""
import json, statistics, subprocess, sys, threading, time

import psutil

QUERIES = """ownership
borrowing rules
lifetimes in structs
error handling with Result
the ? operator
smart pointers Box
Rc and RefCell
traits and generics
trait objects dyn
closures capture environment
iterators and map
pattern matching match
enums and Option
modules and visibility
cargo workspaces
unit tests and integration tests
concurrency threads
message passing channels
unsafe Rust
macros""".splitlines()


class Server:
    def __init__(self, cmd):
        self.p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL, text=True, encoding="utf-8")
        self.next_id = 0

    def request(self, method, params=None):
        self.next_id += 1
        msg = {"jsonrpc": "2.0", "id": self.next_id, "method": method}
        if params is not None:
            msg["params"] = params
        self.p.stdin.write(json.dumps(msg) + "\n")
        self.p.stdin.flush()
        while True:  # skip notifications and log messages until our response arrives
            line = self.p.stdout.readline()
            if not line:
                raise RuntimeError("server closed stdout")
            m = json.loads(line)
            if m.get("id") == self.next_id:
                if "error" in m:
                    raise RuntimeError(m["error"])
                return m["result"]

    def notify(self, method):
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": method}) + "\n")
        self.p.stdin.flush()

    def handshake(self):
        self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                    "clientInfo": {"name": "mcpbench", "version": "1"}})
        self.notify("notifications/initialized")
        return self.request("tools/list")["tools"]

    def rss(self):
        """Resident memory of the server and every child process, in bytes."""
        try:
            proc = psutil.Process(self.p.pid)
            procs = [proc] + proc.children(recursive=True)
            return sum(x.memory_info().rss for x in procs if x.is_running())
        except psutil.NoSuchProcess:
            return 0

    def close(self):
        try:
            self.p.stdin.close()
            self.p.wait(timeout=10)
        except Exception:
            for c in psutil.Process(self.p.pid).children(recursive=True):
                c.kill()
            self.p.kill()


def pct(xs, p):
    xs = sorted(xs)
    return xs[min(len(xs) - 1, round(p / 100 * (len(xs) - 1)))]


def main():
    argv = sys.argv[1:]
    cmd = argv[argv.index("--") + 1:]
    if "--list-tools" in argv:
        s = Server(cmd)
        print(json.dumps(s.handshake(), indent=1))
        s.close()
        return
    tool, template = argv[0], argv[1]

    starts = []
    for _ in range(10):
        t = time.perf_counter()
        s = Server(cmd)
        s.handshake()
        starts.append((time.perf_counter() - t) * 1000)
        s.close()

    s = Server(cmd)
    s.handshake()
    time.sleep(5)
    idle = s.rss()
    peak = [idle]
    stop = threading.Event()

    def sample():
        while not stop.is_set():
            peak[0] = max(peak[0], s.rss())
            time.sleep(0.02)

    sampler = threading.Thread(target=sample, daemon=True)
    sampler.start()

    def search(q):
        args = json.loads(template.replace("{q}", q.replace('"', '\\"')))
        r = s.request("tools/call", {"name": tool, "arguments": args})
        if r.get("isError"):
            raise RuntimeError(f"tool error for {q!r}: {r['content'][0]['text'][:200]}")
        return r

    hits = sum(1 for q in QUERIES if search(q))  # warm-up pass
    lat = []
    for _ in range(10):
        for q in QUERIES:
            t = time.perf_counter()
            search(q)
            lat.append((time.perf_counter() - t) * 1000)
    stop.set()
    sampler.join()
    s.close()

    print(json.dumps({
        "cold_start_ms_median": round(statistics.median(starts), 1),
        "cold_start_ms_all": [round(x, 1) for x in starts],
        "idle_rss_mib": round(idle / 2**20, 1),
        "peak_rss_mib": round(peak[0] / 2**20, 1),
        "query_p50_ms": round(pct(lat, 50), 2),
        "query_p95_ms": round(pct(lat, 95), 2),
        "queries": len(lat),
        "warmup_ok": hits,
    }, indent=1))


if __name__ == "__main__":
    main()
