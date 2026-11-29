# backdesk benchmark — design

Date: 2026-11-29 · Status: approved by the user

## Why

The user is building a new way for Claude to operate a desktop. The goal is
**faster and fewer mistakes**. Every following project (page reading, settle
detection, macros, region crops, recipes, desktop element trees) must show it
helps. This benchmark is the yardstick: run once now for a baseline, then before
and after each project.

## Approaches

1. **Real Claude agents on real tasks** — chosen. A fresh agent gets a plain-English
   task and only the backdesk MCP tools. Measures Claude's real loop, including its
   mistakes. Cost: tokens, and run-to-run variance (hence 3 runs per task).
2. Scripted replay of fixed clicks — rejected: repeatable but can't measure
   Claude's decisions, which is half the goal.

## Design

- **Target:** the user's running app at http://localhost:8095, test account
  `claude-test@example.com` (admin; password in `~/.config/backdesk/test-account`,
  typed with backdesk's new secret typing — `keyboard {secret: "test-account"}` —
  so it never enters a prompt, transcript or journal; added during planning). No task may trigger AI features
  (the app bills the user's Claude API key).
- **Tasks** (~8; each starts from a fresh hidden desktop, signed out):
  1. Sign in. ✓ window title starts with "Dashboard".
  2. Sign in, set theme to Dark in Settings. ✓ `users.defaultTheme = 'dark'`.
  3. Sign in, change avatar to a named one in Settings/Profile. ✓ `users.avatar`.
  4. Sign in, write a note with a given title and body. ✓ row in `notes`.
  5. Sign in, create an invite link with a given note, then delete it. ✓ no
     `signup_invites` row with that note remains, and the journal shows both actions.
  6. Sign in, open Admin and report a value shown there. ✓ answer matches the DB.
  7. Sign in, then sign out. ✓ window title back to the signed-out page.
  8. Chain: sign in → note → theme → sign out. ✓ all of the above.
  Exact wording and checks are fixed in the task file so runs are comparable.
- **Runs:** 3 per task per benchmark (24 agent runs).
- **Measured per run** (from backdesk's journal, not the agent's self-report):
  wall time (first to last action), tool calls, mistakes, success.
  Mistakes = failed actions + clicks after which the screen didn't change +
  typed text later deleted (ctrl+a/BackSpace runs) + an unsuccessful end state.
- **Clean state:** before each run, reset the hidden desktop and restore the test
  account (theme, avatar, delete its notes and bench invites) via SQL.
- **Output:** `~/backdesk/bench/results/<timestamp>/` with one JSON per run and a
  `report.md` (per-task median time, calls, mistakes, success rate; diff vs a
  previous result set when given).

## Left to the builder

How agents are launched (subagents with the backdesk tools), the journal-to-metrics
code, the exact screen-change test for "click changed nothing", and the task
wording.
