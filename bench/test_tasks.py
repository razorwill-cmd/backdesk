import os
import unittest
from unittest import mock

from bench import db, tasks

TASKS = os.path.join(os.path.dirname(__file__), "tasks.toml")
IDS = ["sign_in", "dark_theme", "avatar", "write_note", "invite_roundtrip", "admin_read", "sign_out", "chain"]


class TaskTests(unittest.TestCase):
    def test_loads_all_eight_tasks(self):
        self.assertEqual([t.id for t in tasks.load(TASKS)], IDS)

    def test_render_inserts_marker_and_preamble(self):
        t = next(t for t in tasks.load(TASKS) if t.id == "write_note")
        text = t.render("m123")
        self.assertIn("m123", text)
        self.assertTrue(text.startswith(tasks.PREAMBLE))
        self.assertNotIn("{marker}", text)

    def test_checks_render_marker(self):
        t = next(t for t in tasks.load(TASKS) if t.id == "write_note")
        self.assertIn("m123", repr(t.check_for("m123")))

    def test_reset_sql_covers_all_task_tables(self):
        joined = " ".join(tasks.RESET_SQL).lower()
        for table in ("users", "notes", "signup_invites"):
            self.assertIn(table, joined)

    def test_query_passes_sql_via_env(self):
        with mock.patch("subprocess.run") as run:
            run.return_value = mock.Mock(returncode=0, stdout="1\n", stderr="")
            out = db.query("SELECT 'x; rm -rf /'")
        args, kwargs = run.call_args
        cmd = args[0]
        script = cmd[cmd.index("-c") + 1]
        self.assertNotIn("rm -rf", script)  # never interpolated into the shell script
        self.assertIn("Q=SELECT 'x; rm -rf /'", cmd)  # passed as an env value instead
        self.assertEqual(out, [["1"]])

    @unittest.skipUnless(os.environ.get("BENCH_LIVE") == "1", "needs the running app (BENCH_LIVE=1)")
    def test_live_db_reachable(self):
        self.assertEqual(db.query("SELECT 1"), [["1"]])


if __name__ == "__main__":
    unittest.main()
