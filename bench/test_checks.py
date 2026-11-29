import json
import unittest
from unittest import mock

from bench import checks, metrics, report, run

UA = "Mozilla/5.0 Chrome/158 backdesk-bench/m1"
LOG = "\n".join([
    f'172.18.0.1 - - [x] "POST /api/auth/login HTTP/1.1" 200 427 "-" "{UA}" "-"',
    '172.18.0.1 - - [x] "POST /api/auth/logout HTTP/1.1" 204 0 "-" "Mozilla/5.0 Chrome/158 (the user)" "-"',
    f'172.18.0.1 - - [x] "DELETE /api/admin/invites/NEWCODE123456789 HTTP/1.1" 204 0 "-" "{UA}" "-"',
])


def docker_logs(stdout=LOG, rc=0):
    return mock.Mock(returncode=rc, stdout=stdout, stderr="")


class HttpTests(unittest.TestCase):
    def test_http_matches_only_this_runs_browser(self):
        with mock.patch("subprocess.run", return_value=docker_logs()):
            self.assertTrue(checks.http_seen("t", "POST", "/api/auth/login", "200", UA))
            # the user's own logout (different user agent) must not count
            self.assertFalse(checks.http_seen("t", "POST", "/api/auth/logout", "2", UA))

    def test_http_raises_when_docker_fails(self):
        with mock.patch("subprocess.run", return_value=docker_logs("", rc=1)):
            with self.assertRaises(RuntimeError):
                checks.http_seen("t", "POST", "/api/auth/login", "200", UA)

    def test_login_throttled_detected(self):
        throttled = LOG + f'\n172.18.0.1 - - [x] "POST /api/auth/login HTTP/1.1" 429 50 "-" "{UA}" "-"'
        with mock.patch("subprocess.run", return_value=docker_logs(throttled)):
            self.assertTrue(checks.login_throttled("t", UA))
        with mock.patch("subprocess.run", return_value=docker_logs()):
            self.assertFalse(checks.login_throttled("t", UA))


class AnswerTests(unittest.TestCase):
    def test_answer_is_the_number_after_done(self):
        self.assertEqual(checks.answer_number("Looked at Admin.\nDONE 7"), "7")
        self.assertEqual(checks.answer_number("DONE: 12 invite links"), "12")
        self.assertIsNone(checks.answer_number("there are 3 invites, 1 used"))

    def test_answer_sql_ignores_numbers_elsewhere(self):
        with mock.patch.object(checks.db, "scalar", return_value="3"):
            ok = checks.evaluate({"kind": "answer_sql", "sql": "q"}, {"final_text": "3 used. DONE 5"})
        self.assertFalse(ok)


class DarkTests(unittest.TestCase):
    def test_dark_needs_the_app_window(self):
        empty = json.dumps({"windows": []})
        with mock.patch.object(checks, "_desktop_json", return_value=json.loads(empty)), \
                mock.patch.object(checks, "_mean_page_brightness", return_value=10):
            self.assertFalse(checks.page_is_dark({}))
        app = {"windows": [{"focused": True, "title": "Dashboard · Learning with AI - Brave"}]}
        with mock.patch.object(checks, "_desktop_json", return_value=app), \
                mock.patch.object(checks, "_mean_page_brightness", return_value=10):
            self.assertTrue(checks.page_is_dark({}))


class InviteTests(unittest.TestCase):
    def test_invites_kept_fails_if_a_real_invite_was_deleted(self):
        before = ["REALCODE00000001"]
        with mock.patch.object(checks.db, "query", return_value=[]), \
                mock.patch("subprocess.run", return_value=docker_logs()):
            self.assertFalse(checks.evaluate({"kind": "invites_kept"}, {"since": "t", "ua": UA, "invites_before": before}))

    def test_invites_kept_passes_when_only_the_new_one_was_deleted(self):
        before = ["REALCODE00000001"]
        with mock.patch.object(checks.db, "query", return_value=[["REALCODE00000001"]]), \
                mock.patch("subprocess.run", return_value=docker_logs()):
            self.assertTrue(checks.evaluate({"kind": "invites_kept"}, {"since": "t", "ua": UA, "invites_before": before}))

    def test_invites_kept_fails_if_deleted_code_existed_before(self):
        before = ["NEWCODE123456789"]  # the DELETE in the log targets a pre-existing invite
        with mock.patch.object(checks.db, "query", return_value=[]), \
                mock.patch("subprocess.run", return_value=docker_logs()):
            self.assertFalse(checks.evaluate({"kind": "invites_kept"}, {"since": "t", "ua": UA, "invites_before": before}))


class MetricTests(unittest.TestCase):
    def test_no_change_counts_clicks_only(self):
        j = [{"ts": 1, "tool": "pointer", "args": {"action": "move"}, "ok": True, "changed": False},
             {"ts": 2, "tool": "pointer", "args": {"action": "scroll"}, "ok": True, "changed": False},
             {"ts": 3, "tool": "pointer", "args": {"action": "click"}, "ok": True, "changed": False},
             {"ts": 4, "tool": "pointer", "args": {"action": "double_click"}, "ok": True, "changed": False}]
        self.assertEqual(metrics.from_run(j, [])["no_change"], 2)


class ReportTests(unittest.TestCase):
    def test_medians_use_successful_runs_and_infra_runs_are_excluded(self):
        import os
        import tempfile
        rows = [
            {"success": True, "seconds": 40.0}, {"success": True, "seconds": 50.0},
            {"success": False, "seconds": 2.0},
            {"success": None, "infra_error": "login throttled", "seconds": 1.0},
        ]
        with tempfile.TemporaryDirectory() as d:
            for i, r in enumerate(rows):
                with open(os.path.join(d, f"t-{i}.json"), "w") as f:
                    json.dump({"task": "t", "run": i, "tool_calls": 5, "mistakes": 0, "cost_usd": 0.1,
                               "timed_out": False, "model": "m", **r}, f)
            text = report.build(d)
        row = next(l for l in text.splitlines() if l.startswith("| t |"))
        self.assertIn("| 3 |", row)  # n excludes the infra-error run
        self.assertIn("67%", row)  # 2 of 3
        self.assertIn("45.0", row)  # median of successful runs only
        self.assertIn("infra", text.lower())


class RunTests(unittest.TestCase):
    def test_model_is_pinned(self):
        cmd = run.claude_cmd("p", "cfg.json", "claude-opus-5-5")
        self.assertEqual(cmd[cmd.index("--model") + 1], "claude-opus-5-5")
        self.assertLess(cmd.index("--model"), cmd.index("--disallowedTools"))

    def test_run_env_tags_browser_user_agent(self):
        env = run.run_env("m42")
        self.assertIn("backdesk-bench/m42", env["BACKDESK_BROWSER_UA"])


if __name__ == "__main__":
    unittest.main()


class ResetTests(unittest.TestCase):
    def test_reset_restarts_backend_and_waits_until_ready(self):
        calls = []

        def fake_run(cmd, **kw):
            calls.append(cmd)
            return mock.Mock(returncode=0, stdout="", stderr="")

        with mock.patch("subprocess.run", side_effect=fake_run), \
                mock.patch.object(run.db, "query", return_value=[]), \
                mock.patch.object(run, "_backend_ready", side_effect=[False, True]) as ready, \
                mock.patch("time.sleep"):
            run.reset()
        self.assertIn(["docker", "restart", run.BACKEND], calls)
        self.assertEqual(ready.call_count, 2)


class UsageLimitTests(unittest.TestCase):
    def test_claude_usage_limit_is_infra_error(self):
        import os
        import tempfile
        from bench.tasks import Task
        event = json.dumps({"type": "result", "is_error": True, "api_error_status": 429,
                            "api_error": "usage_limit_reached", "result": "You've hit your 5-hour limit"})
        task = Task("t", "do it", {"kind": "sql_count", "sql": "SELECT 0", "expect": 1})
        with tempfile.TemporaryDirectory() as out, \
                mock.patch.object(run, "reset"), \
                mock.patch.object(run.db, "query", return_value=[]), \
                mock.patch.object(run.checks, "login_throttled", return_value=False), \
                mock.patch.object(run, "claude_cmd", return_value=["echo", event]):
            r = run.run_one(task, 1, out, timeout=10)
        self.assertIn("usage limit", r["infra_error"])
        self.assertIsNone(r["success"])
