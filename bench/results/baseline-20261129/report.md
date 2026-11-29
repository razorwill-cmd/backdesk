# backdesk benchmark — baseline-20261129

Model: claude-opus-5-5

Medians of time and tool calls are over successful runs only. Runs blocked by the app (infra errors, e.g. its login rate limit) are not scored.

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
