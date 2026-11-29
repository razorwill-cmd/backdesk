"""Summarises a results dir: python3 -m bench.report <dir> [--compare <older dir>]"""
import argparse
import glob
import json
import os
import statistics


def _load(d):
    runs = []
    for p in sorted(glob.glob(os.path.join(d, "*.json"))):
        if p.endswith(".mcp.json"):
            continue
        with open(p) as f:
            r = json.load(f)
        if "task" in r:
            runs.append(r)
    return runs


def _summary(runs):
    by = {}
    for r in runs:
        by.setdefault(r["task"], []).append(r)
    out = {}
    for task, rs in list(by.items()) + [("ALL", runs)]:
        if not rs:
            continue
        out[task] = {
            "success": sum(r["success"] for r in rs) / len(rs),
            "seconds": statistics.median(r["seconds"] for r in rs),
            "tool_calls": statistics.median(r["tool_calls"] for r in rs),
            "mistakes": statistics.median(r["mistakes"] for r in rs),
            "cost": sum(r.get("cost_usd", 0) for r in rs),
            "n": len(rs),
        }
    return out


def _cell(v, old, fmt, unit=""):
    s = format(v, fmt) + unit
    if old is not None:
        d = v - old
        s += f" ({'+' if d >= 0 else ''}{format(d, fmt)}{unit})"
    return s


def build(d, compare=None):
    """Writes <d>/report.md and returns its text."""
    new = _summary(_load(d))
    old = _summary(_load(compare)) if compare else {}
    lines = [f"# backdesk benchmark — {os.path.basename(d)}", ""]
    if compare:
        lines += [f"Compared with {os.path.basename(compare)} (change in brackets).", ""]
    lines += ["| task | n | success | median s | median calls | median mistakes | cost $ |",
              "|---|---|---|---|---|---|---|"]
    for task, s in new.items():
        o = old.get(task, {})
        lines.append(
            f"| {task} | {s['n']} | {_cell(s['success'] * 100, None if 'success' not in o else o['success'] * 100, '.0f', '%')} "
            f"| {_cell(s['seconds'], o.get('seconds'), '.1f')} | {_cell(s['tool_calls'], o.get('tool_calls'), '.1f')} "
            f"| {_cell(s['mistakes'], o.get('mistakes'), '.1f')} | {_cell(s['cost'], o.get('cost'), '.2f')} |"
        )
    text = "\n".join(lines) + "\n"
    with open(os.path.join(d, "report.md"), "w") as f:
        f.write(text)
    return text


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("dir")
    ap.add_argument("--compare")
    a = ap.parse_args()
    print(build(a.dir, a.compare))


if __name__ == "__main__":
    main()
