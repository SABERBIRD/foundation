# The automatic check on Windows, Mac and Linux, and the test statistics

Decided by the user on 2026-12-24 (docs/decisions.md, "The code is checked on three systems at every update"). The
code: `.github/workflows/check.yml`, `.github/workflows/break.yml`, `rust/tools/test_stats.py`,
`rust/.config/nextest.toml`.

## What runs, and when

At every push that changes the code (`rust/`, `skrynia/`), on the main branch of the work and on working branches:

| | Windows | Mac | Linux |
|---|---|---|---|
| Everything builds (`cargo build --workspace --all-targets`) | yes | yes | yes |
| All tests of the core, with ffmpeg, Python and ONNX Runtime present, so that none skips itself | yes | yes | yes |
| The window scenarios of [ui-scenarios.md](ui-scenarios.md), in the real window | yes | no: a Mac gives no way to drive the window from outside | yes |
| The program as it is given to a person (`cargo build --release -p skrynia-app`) | yes | yes | yes |

Rules:
- A failed test runs once more. Failed twice is a failure; failed and then passed is a failure too, noted as one that
  comes and goes.
- **A failing test is not skipped, switched off or loosened to get a green check.** The cause is fixed. If a test has
  to go or to expect something else, the user is told.
- The machines are GitHub's standard ones, free with no limit on minutes while the repository is public. If it is ever
  made private, the check has to be switched off or paid for: that is the user's decision.
- **The repository is public, so the logs, the pictures and the statistics are too.** Tests use made-up files only.
  Nothing of the user's archive, no key and no personal data goes into a test, a log or a saved result.
- What it does not check: real recognition models, a graphics card, a microphone, the user's real archive, phones.

## Test statistics

Kept in the branch `test-stats`, which only the check writes to; its first page is for the user, in Ukrainian. After
each check it notes, for every test on every system, whether it failed and how long it took. One commit counts once.

**Was it a real bug?** A test that fails opens a *case*; the case ends when the test passes, in newer code, on every
system where it failed. What was changed in between gives the answer:

| Changed between the failure and the pass | Counted as |
|---|---|
| the program, not the test | a real bug |
| the test, not the program | a mistake in the test itself |
| both | unclear |
| neither, or it passed the second time | chance |

This is a guess. Whoever fixes a failure writes down what it was in `rust/tools/test_verdicts.jsonl`, one line a case,
and that wins: `{"test": "skrynia-home::home NAME", "failed": "COMMIT", "verdict": "bug", "why": "…"}`. The verdicts are
`bug`, `test`, `chance` and `system` (the machine of the check, not Скриня).

**A test that never fails is not useless:** it may be the only one that stands between a mistake and lost files. So once
a week, with the first update of the code after that, the code is broken on purpose: one small change at a time (a
condition turned round, a result replaced), and it is written down which tests notice. The changes are made on GitHub's
machine only and never reach the repository. There are about 18 000 such places; some 2 500 go in one round, in about
two and a half hours. The crates that can lose files or labels go first, then the places not tried yet. A commit with `[break]` in its message starts it at once. A breakage nobody notices is shown too: a test is
missing there.

**The list of tests that might be deleted.** A test gets there only when all of this holds:
- it took part in at least 100 checks over at least 60 days;
- it never failed because of a real bug, and has no unclear or open case;
- at least 60 % of the possible breakages in its crate were tried;
- every breakage it noticed was noticed by another test as well.

**Nothing deletes a test by itself. The list is a proposal; the user decides.** When two tests noticed only the same
things, both may be on the list: after one is deleted, the other is judged again.

The window scenarios are counted like the tests, but they do not run on broken code (each round would take days), so
neither they nor the tests of the window's own crate ever reach the list.
