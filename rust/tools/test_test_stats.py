#!/usr/bin/env python3
"""The test statistics count what they say they count:  python rust/tools/test_test_stats.py"""
import argparse, json, pathlib, subprocess, tempfile, unittest

import test_stats as ts

SRC = "rust/crates/skrynia-home/src/move.rs"
CODE = "fn go() -> u8 {{\n    {body}\n}}\n\n#[cfg(test)]\nmod tests {{\n    #[test]\n    fn it_moves() {{\n        {check}\n    }}\n}}\n"
TEST = "skrynia-home move::tests::it_moves"


class Stats(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = pathlib.Path(self.tmp.name)
        self.repo, self.data, self.found = root / "repo", root / "data", root / "found"
        for d in (self.repo, self.data, self.found):
            d.mkdir()
        self.addCleanup(setattr, ts, "REPO", ts.REPO)
        self.addCleanup(setattr, ts, "VERDICTS", ts.VERDICTS)
        ts.REPO, ts.VERDICTS = self.repo, root / "said.jsonl"
        self.git("init", "-q")

    def git(self, *a):
        return subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=t", "-c", "user.email=t@t", *a],
                              check=True, capture_output=True, text=True).stdout.strip()

    def commit(self, body="1", check="a", other=None):
        f = self.repo / SRC
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(CODE.format(body=body, check=check))
        if other:
            (self.repo / "notes.md").write_text(other)
        self.git("add", "-A")
        self.git("commit", "-q", "--allow-empty", "-m", "x")
        return self.git("rev-parse", "HEAD")

    def check(self, sha, when="2026-12-25T00:00:00Z", **systems):
        for system, how in systems.items():
            inner = {"ok": "", "failed": '<failure message="m">thread \'x\' panicked at /home/r/w/a.rs:3:5:\nleft != right</failure>',
                     "flaky": "<failure/><flakyFailure message='m'>now and then</flakyFailure>"}[how]
            f = self.found / f"results-{system}" / "junit.xml"
            f.parent.mkdir(exist_ok=True)
            where, name = TEST.split()
            f.write_text(f'<testsuites><testsuite name="{where}"><testcase name="{name}" time="0.5">{inner}</testcase></testsuite></testsuites>')
        for f in self.found.glob("results-*"):
            if f.name.removeprefix("results-") not in systems:
                (f / "junit.xml").unlink()
                f.rmdir()
        ts.record(argparse.Namespace(data=str(self.data), results=str(self.found), sha=sha, branch="b", when=when))
        return ts.summary(self.data)

    def verdicts(self, s):
        return [c["verdict"] for c in s["cases"]]

    def test_a_fix_in_the_program_is_a_real_bug(self):
        self.check(self.commit(), windows="failed", linux="ok")
        s = self.check(self.commit(body="2"), windows="ok", linux="ok")
        self.assertEqual(self.verdicts(s), ["bug"])
        self.assertEqual((s["cases"][0]["systems"], s["rows"][0]["runs"], s["rows"][0]["failed"]), (["windows"], 4, 1))
        self.assertEqual(s["cases"][0]["why"], "a.rs:3:5: left != right", "no folder of the machine")

    def test_a_fix_in_the_test_alone_is_not(self):
        self.check(self.commit(), windows="failed")
        self.assertEqual(self.verdicts(self.check(self.commit(check="b"), windows="ok")), ["test"])

    def test_both_changed_is_unclear_and_a_word_by_hand_wins(self):
        sha = self.commit()
        self.check(sha, mac="failed")
        s = self.check(self.commit(body="2", check="b"), mac="ok")
        self.assertEqual(self.verdicts(s), ["unclear"])
        ts.VERDICTS.write_text(json.dumps({"test": TEST, "failed": sha[:8], "verdict": "bug", "why": "w"}) + "\n")
        self.assertEqual(self.verdicts(ts.summary(self.data)), ["bug"])

    def test_nothing_changed_or_passed_the_second_time_is_chance(self):
        self.check(self.commit(), linux="failed")
        self.assertEqual(self.verdicts(self.check(self.commit(other="n"), linux="ok")), ["chance"])
        self.check(self.commit(other="m"), linux="flaky")
        self.assertEqual(self.verdicts(self.check(self.commit(body="3"), linux="ok")), ["chance", "chance"])

    def test_a_case_ends_when_every_system_passes_and_one_commit_counts_once(self):
        one = self.commit()
        self.check(one, windows="failed", mac="failed")
        s = self.check(one, windows="failed", mac="failed")
        self.assertEqual(s["rows"][0]["runs"], 2)
        self.assertEqual(self.verdicts(self.check(self.commit(body="2"), windows="ok", mac="failed")), ["open"])
        self.assertEqual(self.verdicts(self.check(self.commit(body="3"), windows="ok", mac="ok")), ["bug"])

    def broken(self, rows, possible):
        ts.write_lines(self.data / "broken.jsonl", [{"when": "w", "sha": "s", "crate": "skrynia-home", "file": "f", "name": str(i),
                       "result": "noticed" if who else "missed", "noticed": who} for i, who in enumerate(rows)])
        (self.data / "possible.json").write_text(json.dumps({"skrynia-home": possible}))
        return ts.summary(self.data)["rows"][0]["candidate"]

    def test_only_a_test_that_adds_nothing_is_proposed(self):
        for i in range(ts.MIN_RUNS):
            self.check(self.commit(), when=f"2026-{1 + i // 28:02}-{1 + i % 28:02}T00:00:00Z", linux="ok")
        self.assertTrue(self.broken([[TEST, "other t"], ["other t"], []], 4), "others noticed all it did")
        self.assertFalse(self.broken([[TEST], ["other t"], []], 4), "it alone noticed one")
        self.assertFalse(self.broken([[TEST, "other t"]], 4), "too little was tried")
        self.broken([[TEST, "other t"], ["other t"], []], 4)
        ts.page(self.data)
        self.assertIn("| it moves (home) | 100 |", (self.data / "README.md").read_text("utf-8"))
        self.check(self.commit(body="4"), when="2026-05-01T00:00:00Z", linux="failed")
        self.assertFalse(ts.summary(self.data)["rows"][0]["candidate"], "it has just caught something")

    def test_who_noticed_is_read_from_the_log(self):
        out = self.found / "broken-0" / "mutants.out"
        (out / "log").mkdir(parents=True)
        (out / "log" / "a.log").write_text("        PASS [   0.004s] (1/3) skrynia-home::home other\n"
                                           "        FAIL [   0.010s] (2/3) skrynia-home move::tests::it_moves\n"
                                           "     TIMEOUT [  60.010s] (3/3) skrynia-store::labels slow one\n")
        mutant = {"name": SRC + ":2:5: replace go -> u8 with 0", "package": "skrynia-home", "file": SRC}
        (out / "outcomes.json").write_text(json.dumps({"outcomes": [
            {"scenario": "Baseline", "summary": "Success", "log_path": "log/a.log"},
            {"scenario": {"Mutant": mutant}, "summary": "CaughtMutant", "log_path": "log/a.log"},
            {"scenario": {"Mutant": {**mutant, "name": "z"}}, "summary": "Unviable", "log_path": "log/a.log"}]}))
        ts.broken(argparse.Namespace(data=str(self.data), results=str(self.found), sha="s", when="w"))
        rows = ts.read_lines(self.data / "broken.jsonl")
        self.assertEqual([r["noticed"] for r in rows], [[TEST, "skrynia-store::labels slow one"]])
        self.assertEqual(rows[0]["name"], SRC + ": replace go -> u8 with 0")

    def test_what_was_never_tried_goes_first(self):
        every = [{"name": f"f.rs:{i}:1: change {i}", "package": p, "file": "f.rs"} for i, p in enumerate(["skrynia-ocr", "skrynia-home", "skrynia-home"])]
        (self.found / "list.json").write_text(json.dumps(every))
        ts.write_lines(self.data / "broken.jsonl", [{"name": "f.rs: change 1", "when": "2026"}])
        ts.plan(argparse.Namespace(data=str(self.data), list=str(self.found / "list.json"), out=str(self.found), jobs=2, per_job=1, seed=""))
        left_out = [(self.found / f"skip-{i}.txt").read_text().splitlines() for i in range(2)]
        self.assertEqual([len(x) for x in left_out], [2, 2], "one place a job")
        self.assertEqual(set(left_out[0]) & set(left_out[1]), {"f.rs:1:1: change 1"}, "tried already, so it waits")

    def test_equal_changes_in_one_function_stay_apart(self):
        got = ts.names_of([{"name": f"f.rs:{line}:1: replace + with - in go"} for line in (3, 9)])
        self.assertEqual(list(got.values()), ["f.rs: replace + with - in go", "f.rs: replace + with - in go #2"])


if __name__ == "__main__":
    unittest.main()
