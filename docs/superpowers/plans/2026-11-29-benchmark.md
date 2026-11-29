# backdesk Benchmark Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A repeatable benchmark that runs fresh Claude agents on everyday tasks in the user's app through backdesk and reports time, tool calls, mistakes and success.

**Architecture:** Two small backdesk additions (secret typing; per-action "screen changed" in the journal) plus a Python harness in `bench/` that, per run, resets the app account and a dedicated hidden desktop, launches `claude -p` with only the backdesk MCP tools, then scores the run from the journal, the stream-json transcript and the app's database.

**Tech Stack:** Rust (backdesk, existing crates); Python 3 stdlib only (tomllib, json, subprocess, unittest); `claude -p --output-format stream-json`; `docker exec` + `mysql` into `learning-with-ai-db-1`.

**Spec:** `docs/superpowers/specs/2026-11-29-benchmark-design.md`

## Global Constraints

- Target app http://localhost:8095; account `claude-test@example.com`. No task may trigger AI features.
- The password never appears in a prompt, transcript or journal: agents type it with `keyboard {secret: "test-account"}`.
- Secrets live in `~/.config/backdesk/secrets/<name>` (one line, file mode must be 0600 or stricter — refuse otherwise).
- Bench uses its own session dir `BACKDESK_RUNTIME_DIR=$XDG_RUNTIME_DIR/backdesk-bench` and profile dir; never touches the user's real hidden desktop.
- 3 runs per task by default; results in `bench/results/<YYYYmmdd-HHMMSS>/` (git-ignored), one `<task>-<n>.json` per run plus `report.md`.
- Mistakes = failed actions + pointer actions with `changed:false` + deletion keys (`ctrl+a`, `BackSpace`, `Delete`) + 1 if the end state check fails.
- Python stdlib only (no pytest installed): tests use `python3 -m unittest`.

## Review Focus

1. **Agent never finishes / hangs** (stuck loop). Expected: the run is killed at a timeout (default 300 s), scored as failed with what was measured so far. → Task 4 test `test_timeout_scores_failure`.
2. **App state leaks between runs** (a note from run 1 makes run 2's check pass). Expected: reset removes it; checks look for this run's unique marker. → Task 3 test `test_reset_sql_covers_all_task_tables` + per-run marker in prompts (Task 3).
3. **Secret file readable by others or missing.** Expected: clear refusal naming the file and the fix. → Task 1 tests `secret_refused_when_world_readable`, `missing_secret_names_file`.
4. **Journal line for a secret leaking the value.** Expected: only the name. → Task 1 test `secret_not_in_journal`.
5. **The user's real hidden desktop disturbed by a bench run.** Expected: untouched. → Task 4 test `test_bench_env_uses_own_session_dir`.

---

### Task 1: Secret typing

**Files:** Modify `src/desktop.rs`, `src/mcp.rs`, `src/main.rs`; Create `src/secrets.rs`; Test `tests/secrets.rs`; move the existing password to `~/.config/backdesk/secrets/test-account` (mode 0600) and delete `~/.config/backdesk/test-account`.

**Interfaces:**
- Produces: `secrets::read(name: &str) -> anyhow::Result<String>` (dir from `BACKDESK_SECRETS_DIR`, default `~/.config/backdesk/secrets`; name must match `^[A-Za-z0-9_.-]+$`; refuse if mode & 0o077 != 0; trims one trailing newline).
- Produces: `Desktop::type_secret(&self, name: &str, then: Then) -> anyhow::Result<ActResult>` — journal args `{"secret": name}`, message `typed secret {name}`.
- MCP `keyboard` gains `secret: Option<String>` (exactly one of text/key/secret). CLI: `backdesk keyboard secret NAME`.

- [ ] **Step 1: Failing tests** in `tests/secrets.rs` (temp `BACKDESK_SECRETS_DIR`): `reads_secret_without_trailing_newline` ("pw\n" → "pw"); `secret_refused_when_world_readable` (mode 0644 → Err containing "chmod 600"); `missing_secret_names_file` (Err contains the path); `bad_name_refused` ("../x" → Err); `secret_not_in_journal` (Desktop with a foot `cat > out` window, `type_secret("s")` where s = "hunter2-ü" → out file is "hunter2-ü"; journal.jsonl contains "s" and not "hunter2").
- [ ] **Step 2:** Run `cargo test --test secrets -- --test-threads=1` → FAIL.
- [ ] **Step 3:** Implement the interfaces above.
- [ ] **Step 4:** Run → PASS; full suite green; clippy clean.
- [ ] **Step 5:** Move the password file; update README (Secrets section) and the memory note; commit `feat: type secrets without exposing them`.

### Task 2: Screen-change field in the journal

**Files:** Modify `src/desktop.rs`, `src/journal.rs`; Test `tests/desktop.rs`.

**Interfaces:**
- When `BACKDESK_JOURNAL_SCREEN=1`, every pointer and keyboard action's journal line gains `"changed": bool`: compare a 0.25-scale capture taken just before the action with one taken 300 ms after (decoded pixels, exact equality ⇒ `false`). Off by default (no extra captures).
- Produces: `Journal::record_with(tool, args, outcome, extra: serde_json::Map)` (record() delegates with empty extra).

- [ ] **Step 1: Failing tests:** `journal_marks_unchanged_click` (empty desktop, click at (5,5) → `changed:false`); `journal_marks_changed_typing` (foot window focused, type "x" → `changed:true`); `no_change_field_by_default`.
- [ ] **Step 2–4:** FAIL → implement → PASS; full suite; clippy.
- [ ] **Step 5:** Commit `feat: optional screen-change field in journal`.

### Task 3: Bench tasks, database access and reset

**Files:** Create `bench/__init__.py`, `bench/tasks.toml`, `bench/db.py`, `bench/tasks.py`; Test `bench/test_tasks.py`; add `bench/results/` to `.gitignore`.

**Interfaces:**
- `bench/tasks.toml`: `[[task]]` entries with `id`, `prompt` (may contain `{marker}`), `check` (one of the kinds below) and its parameters. Kinds: `title_prefix` (window title of the Brave window starts with value), `sql_equals` (query with `{marker}` → single value equals expected), `sql_count` (query → integer equals expected), `answer_equals_sql` (agent's final text contains the query's single value), `all` (list of sub-checks).
- `db.query(sql: str) -> list[list[str]]` — `docker exec learning-with-ai-db-1 sh -c 'MYSQL_PWD="$MYSQL_PASSWORD" mysql -h127.0.0.1 -ulearning learning_ai_db -N -B -e "$Q"'` with the SQL passed via `-e Q=...` env (never interpolated into the shell string).
- `tasks.load(path) -> list[Task]`; `Task(id, prompt, check)`; `Task.render(marker) -> str` (prompt with marker and the standard preamble).
- `RESET_SQL: list[str]` — set the test account's `defaultTheme='system'`, `avatar='avatar11'`; delete its notes; delete `signup_invites` whose note starts with `bench-`.
- Standard preamble (prepended to every prompt, fixed copy): "You are operating the user's web app on backdesk, your hidden desktop. Open http://localhost:8095 with the browser tool. The test account is claude-test@example.com; type its password with the keyboard tool's secret "test-account" — never ask for it. Use only backdesk tools. When finished, reply with DONE and any answer asked for."
- Tasks (exact ids): `sign_in`, `dark_theme`, `avatar`, `write_note`, `invite_roundtrip`, `admin_read`, `sign_out`, `chain`. The builder writes each prompt from the spec's table; every created object uses `{marker}` (e.g. note title `bench note {marker}`, invite note `bench-{marker}`); `admin_read` asks for the number of invite links shown on the Admin page, checked with `answer_equals_sql` against `SELECT COUNT(*) FROM signup_invites`.

- [ ] **Step 1: Failing tests** (`python3 -m unittest bench.test_tasks`): `test_loads_all_eight_tasks` (ids exactly as above); `test_render_inserts_marker_and_preamble`; `test_reset_sql_covers_all_task_tables` (RESET_SQL mentions users, notes, signup_invites); `test_query_passes_sql_via_env` (patch subprocess.run; assert SQL not inside the `sh -c` string); `test_live_db_reachable` (skipped unless `BENCH_LIVE=1`: `db.query("SELECT 1") == [["1"]]`).
- [ ] **Step 2–4:** FAIL → implement → PASS (`BENCH_LIVE=1` once).
- [ ] **Step 5:** Commit `feat(bench): tasks, db access and reset`.

### Task 4: Runner, metrics and report

**Files:** Create `bench/metrics.py`, `bench/run.py`, `bench/report.py`, `bench/mcp.json.tmpl`, `bench/README.md`; Test `bench/test_metrics.py`, `bench/test_run.py`; fixtures `bench/fixtures/journal.jsonl`, `bench/fixtures/stream.jsonl`.

**Interfaces:**
- `metrics.from_run(journal_lines: list[dict], stream_events: list[dict]) -> dict` → `{"seconds": float, "tool_calls": int, "actions": int, "failed_actions": int, "no_change": int, "deletions": int, "cost_usd": float, "final_text": str}`; seconds = last−first journal ts (0 if <2 lines); tool_calls = count of `tool_use` blocks in assistant events; cost from the `result` event's `total_cost_usd`.
- `metrics.mistakes(m: dict, success: bool) -> int` per Global Constraints.
- `run.bench_env() -> dict` — BACKDESK_RUNTIME_DIR=`$XDG_RUNTIME_DIR/backdesk-bench`, BACKDESK_PROFILE_DIR=`~/.cache/backdesk/bench-profiles`, BACKDESK_JOURNAL_SCREEN=1, BACKDESK_SIZE=1536x960.
- `run.run_one(task, n, outdir, timeout=300) -> dict` — reset (RESET_SQL; `backdesk stop` + `backdesk start` in bench env), write a per-run MCP config from `mcp.json.tmpl` (backdesk with bench env + `BACKDESK_JOURNAL=<outdir>/<task>-<n>.journal.jsonl`), run `claude -p <prompt> --output-format stream-json --verbose --strict-mcp-config --mcp-config <cfg> --allowedTools mcp__backdesk --disallowedTools Bash Edit Write Read Glob Grep WebFetch WebSearch Agent --no-session-persistence --permission-mode dontAsk`, kill at timeout, evaluate the check, write `<task>-<n>.json` = metrics + `{task, run, success, mistakes, timed_out}`.
- CLI: `python3 -m bench.run [--tasks a,b] [--runs 3] [--timeout 300]` prints the results dir; `python3 -m bench.report <dir> [--compare <dir>]` writes/prints `report.md` (per task: success rate, median seconds, median tool calls, median mistakes, total cost; overall row; with `--compare`, deltas).

- [ ] **Step 1: Failing tests:** `test_metrics_from_fixtures` (fixture journal with 6 actions incl. 1 failed, 1 `changed:false` click, 1 BackSpace; stream with 9 tool_use blocks and cost 0.12 → exact dict); `test_mistakes_counts_failure`; `test_bench_env_uses_own_session_dir` (path ends with `backdesk-bench`, not `/backdesk`); `test_timeout_scores_failure` (patch the claude command to `sleep 5`, timeout 1 → `timed_out: true, success: false`); `test_report_compare_shows_deltas` (two fake result dirs → report contains "−" or "+" deltas for seconds).
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Smoke run:** `python3 -m bench.run --tasks sign_in --runs 1` → success, journal has actions with `changed`, transcript has no password. Commit `feat(bench): runner, metrics and report`.

### Task 5: Baseline

- [ ] Run `python3 -m bench.run` (8 tasks × 3). Then `python3 -m bench.report <dir>`.
- [ ] Commit `bench/BASELINE.md` = copy of the report + date + backdesk commit; report results to the user (including cost).
