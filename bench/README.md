# backdesk benchmark

Measures how fast and how accurately Claude operates a desktop through backdesk, so
every change to backdesk can show it helped. The current numbers are in
[BASELINE.md](BASELINE.md).

## What it does

Each attempt:

1. **Resets** the app's test account (theme, avatar, notes, benchmark invites),
   restarts the app's backend (clearing its in-memory login rate limit), and starts
   a fresh hidden desktop that is separate from your own
   (`$XDG_RUNTIME_DIR/backdesk-bench`).
2. **Runs a fresh agent**, `claude -p` with only the backdesk tools, no user
   plugins or hooks, and a pinned model (default `claude-opus-5-5`), on a
   plain-English task. It signs in with the backdesk secret `test-account`, so the
   password never enters a transcript.
3. **Scores** it from backdesk's journal, the agent's transcript and the app itself:
   - **time:** first to last backdesk action;
   - **tool calls:** backdesk calls only;
   - **mistakes:** failed actions, clicks that changed nothing, deletions, and a
     failed end state;
   - **success:** a check against the database, the web server's access log
     (matched by a per-attempt browser user agent) or the screen.

Attempts that Claude or the app couldn't serve are reported as **infra errors** and
not scored. That covers a Claude usage limit or API error, and the app's login rate
limit.

## Tasks

`tasks.toml`: sign in, dark theme, change avatar, write a note, create and delete an
invite (checking no pre-existing invite was touched), read a number from the Admin
page, sign out, and a chain of several. Everything a task creates carries a unique
per-attempt marker, so leftovers can't make another attempt pass.

## Run it

Needs the learning-with-ai app running in Docker at http://localhost:8095, the
test account `claude-test@example.com` (an admin), and its password in
`~/.config/backdesk/secrets/test-account`.

```sh
python3 -m bench.run                                   # 8 tasks × 3 runs (~20 min, ~$5)
python3 -m bench.run --tasks sign_in,chain --runs 1    # a subset
python3 -m bench.report bench/results/<dir> --compare bench/results/baseline-20261129
```

Results go to `bench/results/<timestamp>/`: one JSON file per attempt plus its
journal, transcript and a `report.md`. Medians are taken over successful attempts
only, and the report warns when two result sets used different models.

## Tests

```sh
python3 -m unittest bench.test_checks bench.test_metrics bench.test_tasks
BENCH_LIVE=1 python3 -m unittest bench.test_tasks   # also checks the live database
```
