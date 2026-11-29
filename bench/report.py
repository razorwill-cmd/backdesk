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
    """Per task: success rate and counts over scored runs; medians over successful
    runs only (a fast failure must not make a version look faster). Runs with an
    infrastructure error (e.g. the app's login throttle) are not scored."""
    by = {}
    for r in runs:
        by.setdefault(r["task"], []).append(r)
    out = {}
    for task, rs in list(by.items()) + [("ALL", runs)]:
        scored = [r for r in rs if not r.get("infra_error")]
        good = [r for r in scored if r["success"]]
        med = lambda k: statistics.median(r[k] for r in good) if good else float("nan")
        out[task] = {
            "n": len(scored),
            "success": (len(good) / len(scored)) if scored else float("nan"),
            "seconds": med("seconds"),
            "tool_calls": med("tool_calls"),
            "mistakes": statistics.median(r["mistakes"] for r in scored) if scored else float("nan"),
            "cost": sum(r.get("cost_usd", 0) for r in rs),
            "timeouts": sum(1 for r in scored if r.get("timed_out")),
            "infra": len(rs) - len(scored),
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
    runs = _load(d)
    new = _summary(runs)
    old_runs = _load(compare) if compare else []
    old = _summary(old_runs) if compare else {}
    lines = [f"# backdesk benchmark — {os.path.basename(d)}", ""]
    models = sorted({str(r.get("model")) for r in runs})
    lines.append(f"Model: {', '.join(models)}")
    if compare:
        lines.append(f"Compared with {os.path.basename(compare)} (change in brackets).")
        old_models = sorted({str(r.get("model")) for r in old_runs})
        if old_models != models:
            lines.append(f"**Warning: different models** ({', '.join(old_models)} before) — not a like-for-like comparison.")
    lines += ["", "Medians of time and tool calls are over successful runs only. Runs blocked by the app "
              "(infra errors, e.g. its login rate limit) are not scored.", "",
              "| task | n | success | median s | median calls | median mistakes | timeouts | infra errors | cost $ |",
              "|---|---|---|---|---|---|---|---|---|"]
    for task, s in new.items():
        o = old.get(task, {})
        lines.append(
            f"| {task} | {s['n']} | {_cell(s['success'] * 100, None if 'success' not in o else o['success'] * 100, '.0f', '%')} "
            f"| {_cell(s['seconds'], o.get('seconds'), '.1f')} | {_cell(s['tool_calls'], o.get('tool_calls'), '.1f')} "
            f"| {_cell(s['mistakes'], o.get('mistakes'), '.1f')} | {s['timeouts']} | {s['infra']} "
            f"| {_cell(s['cost'], o.get('cost'), '.2f')} |"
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
