# Baseline — 2026-11-29

backdesk at commit `d26b269` (feat/bench), model claude-opus-5-5, 8 tasks × 3 runs on the learning-with-ai app.
Combined from two sessions (results/20261129-142158 for the first four tasks; results/20261129-170145 for the rest — the first session hit the Claude usage limit).

| task | n | success | median s | median calls | median mistakes | timeouts | infra errors | cost $ |
|---|---|---|---|---|---|---|---|---|
| admin_read | 3 | 100% | 14.5 | 10.0 | 0.0 | 0 | 0 | 0.47 |
| avatar | 3 | 100% | 23.6 | 16.0 | 0.0 | 0 | 0 | 0.71 |
| chain | 3 | 100% | 26.9 | 19.0 | 0.0 | 0 | 0 | 0.98 |
| dark_theme | 3 | 100% | 15.5 | 11.0 | 0.0 | 0 | 0 | 0.55 |
| invite_roundtrip | 3 | 100% | 24.6 | 15.0 | 0.0 | 0 | 0 | 0.84 |
| sign_in | 3 | 100% | 11.3 | 8.0 | 0.0 | 0 | 0 | 0.33 |
| sign_out | 3 | 100% | 14.4 | 10.0 | 0.0 | 0 | 0 | 0.48 |
| write_note | 3 | 100% | 19.3 | 14.0 | 0.0 | 0 | 0 | 0.63 |
| ALL | 24 | 100% | 17.5 | 12.5 | 0.0 | 0 | 0 | 5.00 |

## Notes

- Every run succeeded with zero counted mistakes, and all 185 clicks changed the screen. These tasks have no headroom left for "fewer mistakes": improvements will show up as time and tool calls. Harder tasks are needed to measure mistakes.
- Time is the span from the agent's first to last backdesk action; it excludes Claude's thinking before the first action.
- Compare a later run with: `python3 -m bench.report bench/results/<new> --compare bench/results/baseline-20261129`
