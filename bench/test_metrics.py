import json
import os
import tempfile
import unittest
from unittest import mock

from bench import metrics, report, run

FX = os.path.join(os.path.dirname(__file__), "fixtures")


def load(name):
    with open(os.path.join(FX, name)) as f:
        return [json.loads(l) for l in f]


class MetricsTests(unittest.TestCase):
    def test_metrics_from_fixtures(self):
        m = metrics.from_run(load("journal.jsonl"), load("stream.jsonl"))
        self.assertEqual(m, {
            "seconds": 10.5, "tool_calls": 9, "actions": 6, "failed_actions": 1,
            "no_change": 1, "deletions": 1, "cost_usd": 0.12, "final_text": "DONE 7",
        })

    def test_mistakes_counts_failure(self):
        m = metrics.from_run(load("journal.jsonl"), load("stream.jsonl"))
        self.assertEqual(metrics.mistakes(m, success=True), 3)
        self.assertEqual(metrics.mistakes(m, success=False), 4)

    def test_empty_run(self):
        m = metrics.from_run([], [])
        self.assertEqual((m["seconds"], m["tool_calls"], m["cost_usd"]), (0, 0, 0))


class RunTests(unittest.TestCase):
    def test_bench_env_uses_own_session_dir(self):
        env = run.bench_env()
        self.assertTrue(env["BACKDESK_RUNTIME_DIR"].endswith("/backdesk-bench"))
        self.assertEqual(env["BACKDESK_JOURNAL_SCREEN"], "1")

    def test_timeout_scores_failure(self):
        from bench.tasks import Task
        task = Task("t", "do it", {"kind": "sql_count", "sql": "SELECT 0", "expect": 1})
        with tempfile.TemporaryDirectory() as out, \
                mock.patch.object(run, "reset"), \
                mock.patch.object(run, "claude_cmd", return_value=["sleep", "5"]), \
                mock.patch.object(run, "evaluate", return_value=False):
            r = run.run_one(task, 1, out, timeout=1)
            self.assertTrue(r["timed_out"])
            self.assertFalse(r["success"])
            self.assertTrue(os.path.exists(os.path.join(out, "t-1.json")))


class ReportTests(unittest.TestCase):
    def _write(self, d, seconds):
        for i in (1, 2):
            with open(os.path.join(d, f"sign_in-{i}.json"), "w") as f:
                json.dump({"task": "sign_in", "run": i, "success": True, "seconds": seconds,
                           "tool_calls": 10, "mistakes": 1, "cost_usd": 0.1, "timed_out": False}, f)

    def test_report_compare_shows_deltas(self):
        with tempfile.TemporaryDirectory() as old, tempfile.TemporaryDirectory() as new:
            self._write(old, 40.0)
            self._write(new, 30.0)
            text = report.build(new, compare=old)
            self.assertIn("sign_in", text)
            self.assertIn("-10.0", text)


class PngTests(unittest.TestCase):
    def test_png_rgb_decodes_filters(self):
        import struct
        import zlib

        from bench import checks

        def chunk(kind, body):
            return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

        # 2x2 RGB: row 0 unfiltered (10,20,30)(40,50,60); row 1 "Up" filter adding (1,1,1) to each.
        raw = bytes([0, 10, 20, 30, 40, 50, 60, 2, 1, 1, 1, 1, 1, 1])
        png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 2, 8, 2, 0, 0, 0))
               + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))
        w, h, rows = checks.png_rgb(png)
        self.assertEqual((w, h), (2, 2))
        self.assertEqual(rows[1], [(11, 21, 31), (41, 51, 61)])

    def test_report_shows_delta_from_zero_success(self):
        with tempfile.TemporaryDirectory() as old, tempfile.TemporaryDirectory() as new:
            for d, ok in ((old, False), (new, True)):
                with open(os.path.join(d, "t-1.json"), "w") as f:
                    json.dump({"task": "t", "run": 1, "success": ok, "seconds": 1.0, "tool_calls": 1,
                               "mistakes": 0, "cost_usd": 0.0, "timed_out": False}, f)
            self.assertIn("100% (+100%)", report.build(new, compare=old))


if __name__ == "__main__":
    unittest.main()
