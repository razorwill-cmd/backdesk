"""Runs benchmark attempts: python3 -m bench.run [--tasks a,b] [--runs 3] [--timeout 300]"""
import argparse
import datetime
import json
import os
import secrets
import shutil
import subprocess
import time

from bench import checks, db, metrics, report, tasks

HERE = os.path.dirname(os.path.abspath(__file__))
BACKDESK = shutil.which("backdesk") or os.path.expanduser("~/.cargo/bin/backdesk")
NON_BACKDESK_TOOLS = ["Bash", "Edit", "Write", "Read", "Glob", "Grep", "WebFetch", "WebSearch", "Agent", "NotebookEdit"]


def bench_env():
    """backdesk settings for benchmark runs: their own hidden desktop, never the user's."""
    runtime = os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")
    return {
        "BACKDESK_RUNTIME_DIR": os.path.join(runtime, "backdesk-bench"),
        "BACKDESK_PROFILE_DIR": os.path.expanduser("~/.cache/backdesk/bench-profiles"),
        "BACKDESK_JOURNAL_SCREEN": "1",
        "BACKDESK_SIZE": "1536x960",
    }


def _env():
    return {**os.environ, **bench_env()}


def reset():
    for sql in tasks.RESET_SQL:
        db.query(sql)
    subprocess.run([BACKDESK, "stop"], env=_env(), capture_output=True, timeout=60)
    subprocess.run([BACKDESK, "start"], env=_env(), capture_output=True, timeout=60, check=True)


def claude_cmd(prompt, mcp_config):
    # The prompt goes right after -p: --disallowedTools takes every following word.
    return [
        "claude", "-p", prompt,
        "--output-format", "stream-json", "--verbose",
        "--strict-mcp-config", "--mcp-config", mcp_config,
        "--setting-sources", "",  # no user hooks/plugins: a plain agent with only backdesk
        "--no-session-persistence", "--permission-mode", "dontAsk",
        "--allowedTools", "mcp__backdesk",
        "--disallowedTools", *NON_BACKDESK_TOOLS,
    ]


def evaluate(check, ctx):
    return checks.evaluate(check, ctx)


def _read_jsonl(path):
    if not os.path.exists(path):
        return []
    out = []
    with open(path) as f:
        for line in f:
            try:
                out.append(json.loads(line))
            except json.JSONDecodeError:
                pass
    return out


def run_one(task, n, outdir, timeout=300):
    """One attempt of `task`; writes <task>-<n>.json in outdir and returns its result."""
    base = os.path.join(outdir, f"{task.id}-{n}")
    marker = f"{n}{secrets.token_hex(3)}"
    reset()
    journal = base + ".journal.jsonl"
    cfg = base + ".mcp.json"
    with open(cfg, "w") as f:
        json.dump({"mcpServers": {"backdesk": {"command": BACKDESK, "args": [],
                   "env": {**bench_env(), "BACKDESK_JOURNAL": journal}}}}, f)
    since = datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z")
    time.sleep(1)  # docker --since has 1 s resolution
    started = time.monotonic()
    timed_out = False
    with open(base + ".stream.jsonl", "w") as out, open(base + ".stderr.txt", "w") as err:
        p = subprocess.Popen(claude_cmd(task.render(marker), cfg), stdout=out, stderr=err,
                             stdin=subprocess.DEVNULL, cwd=outdir)
        try:
            p.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            timed_out = True
            p.kill()
            p.wait()
    wall = round(time.monotonic() - started, 1)
    stream = _read_jsonl(base + ".stream.jsonl")
    m = metrics.from_run(_read_jsonl(journal), stream)
    model = next((e.get("model") for e in stream if e.get("type") == "system" and e.get("subtype") == "init"), None)
    try:
        ok = not timed_out and evaluate(task.check_for(marker), {"since": since, "final_text": m["final_text"], "env": _env()})
    except Exception as e:  # a broken check is a failed attempt, not a crashed benchmark
        ok = False
        m["check_error"] = str(e)
    result = {"task": task.id, "run": n, "marker": marker, "success": ok, "timed_out": timed_out,
              "wall_seconds": wall, "model": model, "mistakes": metrics.mistakes(m, ok), **m}
    with open(base + ".json", "w") as f:
        json.dump(result, f, indent=2)
    return result


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--tasks", help="comma-separated task ids (default: all)")
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--timeout", type=int, default=300)
    a = ap.parse_args()
    all_tasks = tasks.load(os.path.join(HERE, "tasks.toml"))
    chosen = [t for t in all_tasks if not a.tasks or t.id in a.tasks.split(",")]
    outdir = os.path.join(HERE, "results", datetime.datetime.now().strftime("%Y%m%d-%H%M%S"))
    os.makedirs(outdir)
    print(outdir, flush=True)
    try:
        for t in chosen:
            for n in range(1, a.runs + 1):
                r = run_one(t, n, outdir, a.timeout)
                print(f"{t.id}-{n}: {'ok' if r['success'] else 'FAIL'} {r['wall_seconds']}s "
                      f"calls={r['tool_calls']} mistakes={r['mistakes']} ${r['cost_usd']:.3f}", flush=True)
    finally:
        subprocess.run([BACKDESK, "stop"], env=_env(), capture_output=True, timeout=60)
        for sql in tasks.RESET_SQL:
            db.query(sql)
    text = report.build(outdir)
    print(text)


if __name__ == "__main__":
    main()
