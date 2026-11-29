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


BRAVE_UA = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
DEFAULT_MODEL = "claude-opus-5-5"


def run_env(marker):
    """bench_env plus a user agent that tags this run's browser requests in the app's log."""
    return {**bench_env(), "BACKDESK_BROWSER_UA": f"{BRAVE_UA} backdesk-bench/{marker}"}


def _env():
    return {**os.environ, **bench_env()}


BACKEND = "learning-with-ai-backend-1"
APP_URL = "http://localhost:8095"


def _backend_ready():
    """The app answers API requests again (through nginx, like the browser)."""
    import urllib.request
    try:
        with urllib.request.urlopen(APP_URL + "/api/auth/signup", timeout=3) as r:
            return r.status == 200
    except Exception:
        return False


def reset():
    """Fresh state for one attempt: app data, the app's in-memory login rate limit
    (by restarting its backend — the user chose this), and the hidden desktop."""
    for sql in tasks.RESET_SQL:
        db.query(sql)
    subprocess.run(["docker", "restart", BACKEND], capture_output=True, timeout=180, check=True)
    deadline = time.monotonic() + 120
    while not _backend_ready():
        if time.monotonic() > deadline:
            raise RuntimeError("the app's backend did not come back after restart")
        time.sleep(1)
    subprocess.run([BACKDESK, "stop"], env=_env(), capture_output=True, timeout=60)
    subprocess.run([BACKDESK, "start"], env=_env(), capture_output=True, timeout=60, check=True)


def claude_cmd(prompt, mcp_config, model=DEFAULT_MODEL):
    # The prompt goes right after -p: --disallowedTools takes every following word.
    return [
        "claude", "-p", prompt, "--model", model,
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


def run_one(task, n, outdir, timeout=300, model=DEFAULT_MODEL):
    """One attempt of `task`; writes <task>-<n>.json in outdir and returns its result."""
    base = os.path.join(outdir, f"{task.id}-{n}")
    marker = f"{n}{secrets.token_hex(3)}"
    reset()
    journal = base + ".journal.jsonl"
    cfg = base + ".mcp.json"
    with open(cfg, "w") as f:
        json.dump({"mcpServers": {"backdesk": {"command": BACKDESK, "args": [],
                   "env": {**run_env(marker), "BACKDESK_JOURNAL": journal}}}}, f)
    invites_before = [r[0] for r in db.query("SELECT code FROM signup_invites")]
    ua = run_env(marker)["BACKDESK_BROWSER_UA"]
    since = datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z")
    time.sleep(1)  # docker --since has 1 s resolution
    started = time.monotonic()
    timed_out = False
    with open(base + ".stream.jsonl", "w") as out, open(base + ".stderr.txt", "w") as err:
        p = subprocess.Popen(claude_cmd(task.render(marker), cfg, model), stdout=out, stderr=err,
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
    model = next((e.get("model") for e in stream if e.get("type") == "system" and e.get("subtype") == "init"), model)
    infra_error = None
    api_error = next((e for e in stream if e.get("type") == "result" and e.get("is_error")
                      and e.get("api_error_status")), None)
    if api_error:  # Claude itself was unavailable (usage limit, overload): not the agent's fault
        kind = "usage limit" if "limit" in str(api_error.get("api_error", "")) + str(api_error.get("result", "")) else "API error"
        infra_error = f"Claude {kind}: {api_error.get('result') or api_error.get('api_error')}"
    try:
        if not infra_error and checks.login_throttled(since, ua):
            infra_error = "the app's login rate limit refused the sign-in (HTTP 429)"
    except Exception as e:
        infra_error = f"could not read the app's access log: {e}"
    ok = None
    if not infra_error:
        ctx = {"since": since, "ua": ua, "final_text": m["final_text"], "env": _env(), "invites_before": invites_before}
        try:
            ok = not timed_out and evaluate(task.check_for(marker), ctx)
        except Exception as e:  # a broken check is a failed attempt, not a crashed benchmark
            ok = False
            m["check_error"] = str(e)
    result = {"task": task.id, "run": n, "marker": marker, "success": ok, "infra_error": infra_error, "timed_out": timed_out,
              "wall_seconds": wall, "model": model, "mistakes": metrics.mistakes(m, bool(ok)), **m}
    with open(base + ".json", "w") as f:
        json.dump(result, f, indent=2)
    return result


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--tasks", help="comma-separated task ids (default: all)")
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--timeout", type=int, default=300)
    ap.add_argument("--model", default=DEFAULT_MODEL)
    a = ap.parse_args()
    all_tasks = tasks.load(os.path.join(HERE, "tasks.toml"))
    wanted = a.tasks.split(",") if a.tasks else [t.id for t in all_tasks]
    unknown = sorted(set(wanted) - {t.id for t in all_tasks})
    if unknown:
        ap.error(f"unknown task ids: {', '.join(unknown)}")
    chosen = [t for t in all_tasks if t.id in wanted]
    outdir = os.path.join(HERE, "results", datetime.datetime.now().strftime("%Y%m%d-%H%M%S"))
    os.makedirs(outdir)
    print(outdir, flush=True)
    try:
        for t in chosen:
            for n in range(1, a.runs + 1):
                r = run_one(t, n, outdir, a.timeout, a.model)
                status = "INFRA" if r["infra_error"] else ("ok" if r["success"] else "FAIL")
                print(f"{t.id}-{n}: {status} {r['wall_seconds']}s "
                      f"calls={r['tool_calls']} mistakes={r['mistakes']} ${r['cost_usd']:.3f}", flush=True)
    finally:
        subprocess.run([BACKDESK, "stop"], env=_env(), capture_output=True, timeout=60)
        for sql in tasks.RESET_SQL:
            db.query(sql)
    text = report.build(outdir)
    print(text)


if __name__ == "__main__":
    main()
