#!/usr/bin/env python3
"""Statistics of Скриня's tests (docs/checks.md): which ones catch real bugs, which never do, what each costs.

    test_stats.py record  --results DIR --data DIR --sha SHA --branch NAME   after a check: read its results
    test_stats.py plan    --data DIR --list FILE [--jobs N --per-job N]      choose code to break on purpose
    test_stats.py broken  --results DIR --data DIR --sha SHA                 after breaking: who noticed
    test_stats.py page    --data DIR                                         write the page again

DIR of --data is a checkout of the branch `test-stats`. It keeps:
  tests.json      every test: when it was first and last seen, runs, failures and time on each system
  failures.jsonl  every failure of a test on one system
  cases.jsonl     failures put together: from the first failure to the pass that ended it, and what it was
  runs.jsonl      every check on one system
  broken.jsonl    every deliberate breakage: where, what was changed, which tests noticed (their numbers in
                  broken-tests.txt, from 0)
  README.md       the page for the user, with the tests that might be deleted

Nothing here deletes a test: the page proposes, the user decides."""
import argparse, collections, datetime, json, os, pathlib, random, re, subprocess, sys
import xml.etree.ElementTree as ET

REPO = pathlib.Path(__file__).resolve().parents[2]
VERDICTS = REPO / "rust" / "tools" / "test_verdicts.jsonl"
SYSTEMS = {"windows": "Windows", "mac": "Mac", "linux": "Linux"}
SHAPE = 1  # raise it when the files above change their shape

# A test is proposed for deletion only when all of this holds.
MIN_RUNS = 100          # checks it took part in
MIN_DAYS = 60           # since it was first seen
MIN_TRIED = 0.6         # share of the possible breakages of its crate that were tried
# Where a mistake can lose files or labels: broken on purpose first.
FIRST = ["skrynia-store", "skrynia-home", "skrynia-changes", "skrynia-import", "skrynia-review"]


# ------------------------------------------------------------------ files

def read_lines(path):
    path = pathlib.Path(path)
    return [json.loads(l) for l in path.read_text("utf-8").splitlines() if l.strip()] if path.exists() else []


def write_lines(path, rows):
    text = "".join(json.dumps(r, ensure_ascii=False, sort_keys=True) + "\n" for r in rows)
    pathlib.Path(path).write_text(text, "utf-8")


def read_tests(data):
    path = pathlib.Path(data) / "tests.json"
    return json.loads(path.read_text("utf-8"))["tests"] if path.exists() else {}


def write_tests(data, tests):
    text = json.dumps({"shape": SHAPE, "tests": tests}, ensure_ascii=False, indent=0, sort_keys=True)
    (pathlib.Path(data) / "tests.json").write_text(text + "\n", "utf-8")


def read_broken(data):
    """broken.jsonl with the tests by name: the file has their numbers in broken-tests.txt, or it would be huge."""
    names = pathlib.Path(data) / "broken-tests.txt"
    names = names.read_text("utf-8").splitlines() if names.exists() else []
    rows = read_lines(pathlib.Path(data) / "broken.jsonl")
    for r in rows:
        r["noticed"] = [names[t] if isinstance(t, int) else t for t in r["noticed"]]
    return rows


def write_broken(data, rows):
    """Each breakage as it went the last time, the newest at the end."""
    last = {}
    for r in rows:
        last.pop(r["name"], None)
        last[r["name"]] = r
    names = sorted({t for r in last.values() for t in r["noticed"]})
    number = {t: i for i, t in enumerate(names)}
    (pathlib.Path(data) / "broken-tests.txt").write_text("".join(t + "\n" for t in names), "utf-8")
    write_lines(pathlib.Path(data) / "broken.jsonl", [{**r, "noticed": [number[t] for t in r["noticed"]]} for r in last.values()])


def now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def git(*args):
    out = subprocess.run(["git", "-C", str(REPO), *args], capture_output=True, text=True, encoding="utf-8", errors="replace")
    return out.stdout if out.returncode == 0 else None


def is_after(old, new):
    """Whether the commit `new` holds everything of `old`."""
    return old == new or git("merge-base", "--is-ancestor", old, new) is not None


# ------------------------------------------------------------------ the results of a check

def read_results(path):
    """One JUnit file of nextest: [{test, seconds, outcome, why}], outcome is ok, failed or flaky."""
    out = []
    for suite in ET.parse(path).getroot().iter("testsuite"):
        for case in suite.iter("testcase"):
            bad = case.find("failure")
            bad = bad if bad is not None else case.find("error")
            came_and_went = case.find("flakyFailure") is not None or case.find("flakyError") is not None
            outcome = "flaky" if came_and_went else "failed" if bad is not None else "ok"
            why = ""
            if outcome != "ok":
                node = bad if bad is not None else case.find("flakyFailure")
                why = first_line(node, case)
            out.append({"test": f"{suite.get('name')} {case.get('name')}", "seconds": float(case.get("time") or 0),
                        "outcome": outcome, "why": why})
    return out


def first_line(node, case):
    """What went wrong, short, with no folder of the machine in it."""
    said = [case.findtext("system-err"), node.text, node.get("message"), case.findtext("system-out")]
    said = next((t for t in said if t and " panicked at " in t), node.get("message") or node.text or "")
    lines = [l.strip() for l in said.splitlines() if l.strip()]
    at = next((i for i, l in enumerate(lines) if " panicked at " in l), None)
    if at is not None:
        lines = [lines[at].split(" panicked at ", 1)[1], *lines[at + 1:at + 4]]
        lines = lines[: next((i for i, l in enumerate(lines) if l.startswith("note: run with")), len(lines))]
    # a full path keeps only its last name
    return re.sub(r"(?<![\w.])(?:[A-Za-z]:)?[/\\\\](?:[^\s\"'/\\\\]+[/\\\\]+)+", "", " ".join(lines))[:240]


def record(args):
    data = pathlib.Path(args.data)
    tests, runs = read_tests(data), read_lines(data / "runs.jsonl")
    failures, cases = read_lines(data / "failures.jsonl"), read_lines(data / "cases.jsonl")
    seen = {(r["sha"], r["system"]) for r in runs}
    when = args.when or now()
    results = {}
    for system in SYSTEMS:
        found = sorted(pathlib.Path(args.results).glob(f"results-{system}/**/*.xml"))
        if found and (args.sha, system) not in seen:
            results[system] = [r for f in found for r in read_results(f)]
    for system, rows in results.items():
        bad = [r for r in rows if r["outcome"] != "ok"]
        runs.append({"when": when, "sha": args.sha, "branch": args.branch, "system": system, "tests": len(rows),
                     "failed": len(bad), "seconds": round(sum(r["seconds"] for r in rows), 1)})
        for r in rows:
            t = tests.setdefault(r["test"], {"first": when, "systems": {}})
            t["last"] = when
            s = t["systems"].setdefault(system, {"runs": 0, "failed": 0, "flaky": 0, "seconds": 0})
            s["runs"] += 1
            s["failed"] += r["outcome"] == "failed"
            s["flaky"] += r["outcome"] == "flaky"
            s["seconds"] = round(s["seconds"] + r["seconds"], 3)
        for r in bad:
            failures.append({"when": when, "sha": args.sha, "branch": args.branch, "system": system, "test": r["test"],
                             "flaky": r["outcome"] == "flaky", "why": r["why"]})
    follow(cases, results, when, args.sha)
    write_tests(data, tests)
    write_lines(data / "runs.jsonl", runs)
    write_lines(data / "failures.jsonl", failures)
    write_lines(data / "cases.jsonl", cases)
    page(data)


def follow(cases, results, when, sha):
    """Open a case at the first failure of a test; close it when the test passes, on every system it failed on, in
    newer code."""
    outcome = {(system, r["test"]): r for system, rows in results.items() for r in rows}
    for (system, test), r in outcome.items():
        if r["outcome"] == "ok":
            continue
        case = next((c for c in cases if c["test"] == test and not c.get("ended") and is_after(c["last_failed"], sha)), None)
        if case is None:
            case = {"test": test, "began": when, "first_failed": sha, "last_failed": sha, "systems": [], "left": [],
                    "flaky": True, "why": r["why"]}
            cases.append(case)
        case["last_failed"] = sha
        case["flaky"] = case["flaky"] and r["outcome"] == "flaky"
        for key in ("systems", "left"):
            case[key] = sorted({*case[key], system})
    for case in cases:
        if case.get("ended") or case["last_failed"] == sha or not is_after(case["last_failed"], sha):
            continue
        case["left"] = [s for s in case["left"] if outcome.get((s, case["test"]), {}).get("outcome") != "ok"]
        if not case["left"]:
            case.update(ended=when, passed=sha, guess=what_was_it(case, sha))


# ------------------------------------------------------------------ a real bug, or the test itself?

def what_was_it(case, passed):
    """A guess from what was changed between the failure and the pass:
    bug = the program was changed and the test was not; test = only the test was; unclear = both; chance = neither."""
    if case["flaky"]:
        return "chance"
    crate, name = crate_of(case["test"]), case["test"].split("::")[-1].split()[-1]
    old = case["last_failed"]
    changed = (git("diff", "--name-only", "--no-renames", old, passed) or "").split("\n")
    program = any(touches(old, passed, f, of_tests=False) for f in changed if is_program(f))
    home = git("grep", "-l", "-E", rf"fn {re.escape(name)}\b", passed, "--", f"rust/crates/{crate}") or ""
    own = ["rust/ui-tests/scenarios.py"] if crate == "window" else [l.split(":", 1)[1] for l in home.splitlines()]
    test = any(f in changed and touches(old, passed, f, of_tests=True) for f in own)
    return {(True, False): "bug", (False, True): "test", (True, True): "unclear", (False, False): "chance"}[program, test]


def crate_of(test):
    return test.split()[0].split("::")[0]


def is_program(path):
    return bool(re.match(r"rust/crates/[^/]+/(src|ui|build\.rs|tauri\.conf\.json|Cargo\.toml)|rust/(schema/|Cargo\.)|skrynia/", path))


def touches(old, new, path, of_tests):
    """Whether the change of this file touches its tests (or, with of_tests=False, anything but its tests). Unit tests
    of Rust are at the end of the file, after #[cfg(test)]."""
    if "/tests/" in path or "/ui-tests/" in path:
        return of_tests
    if not path.endswith(".rs"):
        return not of_tests
    starts = []
    for sha in (old, new):
        lines = (git("show", f"{sha}:{path}") or "").splitlines()
        starts.append(next((i for i, l in enumerate(lines, 1) if l.strip() == "#[cfg(test)]" and
                            i < len(lines) and lines[i].lstrip().startswith("mod ")), len(lines) + 1))
    for a, an, b, bn in re.findall(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", git("diff", "-U0", old, new, "--", path) or "", re.M):
        inside = (int(b) >= starts[1]) if bn != "0" else (int(a) >= starts[0])
        if inside == of_tests:
            return True
    return False


def verdict(case, said):
    """What was written down by hand wins over the guess."""
    for v in said:
        if v["test"] == case["test"] and case["first_failed"].startswith(v["failed"]):
            return v["verdict"]
    return case.get("guess") or "open"


# ------------------------------------------------------------------ breaking the code on purpose

def names_of(every):
    """{name with its line: a name that stays the same after lines above it have moved}. The second of two equal changes
    in one function gets #2."""
    out, seen = {}, collections.Counter()
    for m in every:
        plain = re.sub(r":\d+:\d+: ", ": ", m["name"], count=1)
        seen[plain] += 1
        out[m["name"]] = plain if seen[plain] == 1 else f"{plain} #{seen[plain]}"
    return out


def plan(args):
    """Choose what to break: the crates that can lose files first, then what was not tried or was tried longest ago."""
    data, every = pathlib.Path(args.data), json.loads(pathlib.Path(args.list).read_text("utf-8"))
    tried = {b["name"]: b["when"] for b in read_lines(data / "broken.jsonl")}
    names, rnd = names_of(every), random.Random(args.seed)
    order = sorted(every, key=lambda m: (tried.get(names[m["name"]], ""), m["package"] not in FIRST, rnd.random()))
    chosen = order[: args.jobs * args.per_job]
    # neighbours together: less to build again
    chosen.sort(key=lambda m: (m["package"], m["file"], m["name"]))
    jobs = [chosen[i:i + args.per_job] for i in range(0, len(chosen), args.per_job)]
    out = pathlib.Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    for i, job in enumerate(jobs):
        # the tool takes a list of what to leave out (its own patterns for names pass over some kinds of changes)
        now = {m["name"] for m in job}
        (out / f"skip-{i}.txt").write_text("".join(m["name"] + "\n" for m in every if m["name"] not in now), "utf-8")
    count = collections.Counter(m["package"] for m in every)
    (out / "possible.json").write_text(json.dumps(count), "utf-8")
    (out / "names.json").write_text(json.dumps({m["name"]: names[m["name"]] for m in chosen}, ensure_ascii=False), "utf-8")
    print(json.dumps(list(range(len(jobs)))))


NOTICED = re.compile(r"^\s*(?:FAIL|TIMEOUT|ABORT|SIG[A-Z]+|LEAK-FAIL)(?: \+ \w+)?\s+\[[^\]]*\]\s+(?:\(\s*\d+/\d+\)\s+)?(\S+)\s+(\S.*?)\s*$", re.M)


def broken(args):
    data = pathlib.Path(args.data)
    rows, when = read_broken(data), args.when or now()
    known = {(b["name"], b["sha"]) for b in rows}
    names = {}
    for file in pathlib.Path(args.results).glob("**/names.json"):
        names.update(json.loads(file.read_text("utf-8")))
    for file in sorted(pathlib.Path(args.results).glob("**/outcomes.json")):
        for o in json.loads(file.read_text("utf-8"))["outcomes"]:
            if not isinstance(o["scenario"], dict):
                continue
            m = o["scenario"]["Mutant"]
            result = {"CaughtMutant": "noticed", "MissedMutant": "missed", "Timeout": "timeout"}.get(o["summary"])
            name = names.get(m["name"]) or names_of([m])[m["name"]]
            if result is None or (name, args.sha) in known:
                continue  # it did not compile: says nothing about the tests
            log = file.parent / (o.get("log_path") or "")
            text = log.read_text("utf-8", "replace") if log.is_file() else ""
            who = sorted({f"{a} {b}" for a, b in NOTICED.findall(text)})
            rows.append({"when": when, "sha": args.sha, "crate": m["package"], "file": m["file"], "name": name,
                         "result": result, "noticed": who})
    write_broken(data, rows)
    for file in list(pathlib.Path(args.results).glob("**/possible.json"))[:1]:
        (data / "possible.json").write_text(json.dumps(json.loads(file.read_text("utf-8")), sort_keys=True) + "\n", "utf-8")
    page(data)


# ------------------------------------------------------------------ the page

WORD = {"bug": "справжній баг", "test": "помилка в самому тесті", "unclear": "неясно: міняли і програму, і тест",
        "chance": "випадковість: то падає, то ні", "system": "машина перевірки, не Скриня", "open": "ще не виправлено"}


def summary(data):
    """Everything the page says, as numbers (tested in tools/test_test_stats.py)."""
    data = pathlib.Path(data)
    tests, cases, runs = read_tests(data), read_lines(data / "cases.jsonl"), read_lines(data / "runs.jsonl")
    said = read_lines(VERDICTS)
    newest = max((r["when"] for r in runs), default="")
    current = {r["system"]: r for r in runs}  # the last row of a system wins
    last = {b["name"]: b for b in read_broken(data)}
    possible = json.loads((data / "possible.json").read_text("utf-8")) if (data / "possible.json").exists() else {}
    tried = collections.Counter(b["crate"] for b in last.values())
    verdicts = collections.defaultdict(collections.Counter)
    for c in cases:
        c["verdict"] = verdict(c, said)
        verdicts[c["test"]][c["verdict"]] += 1
    noticed, alone = collections.Counter(), collections.Counter()
    for b in last.values():
        for t in b["noticed"]:
            noticed[t] += 1
        if len(b["noticed"]) == 1:
            alone[b["noticed"][0]] += 1
    newest_day = datetime.date.fromisoformat(newest[:10]) if newest else None
    rows = []
    for name, t in tests.items():
        crate, count = crate_of(name), sum(s["runs"] for s in t["systems"].values())
        gone = t["last"] < min((r["when"] for r in current.values()), default="")
        share = min(1, tried[crate] / possible[crate]) if possible.get(crate) else 0
        v = verdicts[name]
        row = {"test": name, "crate": crate, "runs": count, "gone": gone, "bugs": v["bug"], "tried_share": share,
               "failed": sum(s["failed"] + s["flaky"] for s in t["systems"].values()), "verdicts": dict(v),
               "seconds": sum(s["seconds"] for s in t["systems"].values()) / max(1, count),
               "days": (newest_day - datetime.date.fromisoformat(t["first"][:10])).days,
               "noticed": noticed[name], "alone": alone[name]}
        row["old_enough"] = row["runs"] >= MIN_RUNS and row["days"] >= MIN_DAYS and share >= MIN_TRIED
        # anything not known to be the test's own fault speaks for the test
        useful = v["bug"] + v["unclear"] + v["open"] + row["alone"]
        row["candidate"] = row["old_enough"] and not useful and not gone
        rows.append(row)
    return {"rows": rows, "cases": cases, "current": current, "broken": list(last.values()), "possible": possible,
            "tried": tried, "runs": runs}


def said_plainly(test):
    where, name = test.split(" ", 1)
    if where == "window":
        return f"сценарій вікна {name}"
    return f"{name.split('::')[-1].replace('_', ' ')} ({where.split('::')[0].removeprefix('skrynia-')})"


def seconds(x):
    return f"{x:.1f} с".replace(".", ",") if x >= 0.05 else "менше 0,1 с"


def page(data):
    data, s = pathlib.Path(data), summary(data)
    rows = [r for r in s["rows"] if not r["gone"]]
    candidates = sorted((r for r in rows if r["candidate"]), key=lambda r: -r["seconds"])
    out = ["# Тести Скрині: які справді ловлять баги", "",
           "Сторінка оновлюється сама після кожної перевірки. Жоден тест сам не видаляється: тут лише пропозиції, вирішуєш ти.", "",
           "## Кандидати на видалення", ""]
    if candidates:
        out += ["За весь час вони не спіймали жодного справжнього бага, а все навмисно зіпсоване, що вони помітили, помітили й інші тести.", "",
                "| Тест | Перевірок | Помітив навмисних поломок | Час |", "|---|---|---|---|"]
        out += [f"| {said_plainly(r['test'])} | {r['runs']} | {r['noticed']}, усі помітили й інші | {seconds(r['seconds'])} |" for r in candidates]
    else:
        out += ["Поки нема.", ""]
        out += [f"Тест потрапить сюди, коли разом: він пройшов щонайменше {MIN_RUNS} перевірок за {MIN_DAYS} днів чи більше, жодного разу не "
                f"впав через справжній баг, у його частині програми навмисно зіпсовано не менше {MIN_TRIED:.0%} можливих місць, і "
                "кожну поломку, яку він помітив, помітив ще хтось. Так не потрапить під видалення рідкісний тест, що один береже від втрати файлів."]
    out += ["", "## Остання перевірка", "", "| Система | Тестів | Впало | Час тестів | Коли |", "|---|---|---|---|---|"]
    for key, name in SYSTEMS.items():
        r = s["current"].get(key)
        if r:
            out.append(f"| {name} | {r['tests']} | {r['failed'] or 'жоден'} | {r['seconds'] / 60:.1f} хв".replace(".", ",") + f" | {r['when'][:10]} |")
    out += ["", "## Коли тести падали", ""]
    if s["cases"]:
        out += ["| Тест | Де | Коли | Що це було |", "|---|---|---|---|"]
        for c in sorted(s["cases"], key=lambda c: c["began"], reverse=True)[:60]:
            out.append(f"| {said_plainly(c['test'])} | {', '.join(SYSTEMS[x] for x in c['systems'])} | {c['began'][:10]} | {WORD[c['verdict']]} |")
    else:
        out.append("Ще жодного разу.")
    n = len(s["broken"])
    out += ["", "## Навмисні поломки", ""]
    if n:
        missed = [b for b in s["broken"] if b["result"] == "missed"]
        out += [f"Зіпсовано місць: {n} з {sum(s['possible'].values()) or '?'} можливих. Тести помітили {n - len(missed)}, пропустили {len(missed)}.", "",
                "| Частина програми | Зіпсовано | Пропущено |", "|---|---|---|"]
        for crate, total in sorted(s["possible"].items(), key=lambda x: (x[0] not in FIRST, x[0])):
            out.append(f"| {crate.removeprefix('skrynia-')} | {s['tried'][crate]} з {total} | {sum(b['crate'] == crate for b in missed)} |")
    else:
        out.append("Ще не було.")
    out += ["", "## Найповільніші тести", "", "| Тест | Час |", "|---|---|"]
    out += [f"| {said_plainly(r['test'])} | {seconds(r['seconds'])} |" for r in sorted(rows, key=lambda r: -r["seconds"])[:10]]
    out += ["", "Усі тести: [all-tests.md](all-tests.md)."]
    (data / "README.md").write_text("\n".join(out) + "\n", "utf-8")
    full = ["# Усі тести Скрині", "", "| Тест | Перевірок | Падав | Справжніх багів | Помітив поломок | З них лише він | Час |", "|---|---|---|---|---|---|---|"]
    full += [f"| {said_plainly(r['test'])} | {r['runs']} | {r['failed']} | {r['bugs']} | {r['noticed']} | {r['alone']} | {seconds(r['seconds'])} |"
             for r in sorted(rows, key=lambda r: r["test"])]
    (data / "all-tests.md").write_text("\n".join(full) + "\n", "utf-8")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="what", required=True)
    for name in ("record", "broken", "plan", "page"):
        q = sub.add_parser(name)
        q.add_argument("--data", required=True)
        if name in ("record", "broken"):
            q.add_argument("--results", required=True)
            q.add_argument("--sha", required=True)
            q.add_argument("--when")
        if name == "record":
            q.add_argument("--branch", required=True)
        if name == "plan":
            q.add_argument("--list", required=True)
            q.add_argument("--out", required=True)
            q.add_argument("--jobs", type=int, default=10)
            q.add_argument("--per-job", type=int, default=30)
            q.add_argument("--seed", default="")
    args = p.parse_args()
    {"record": record, "broken": broken, "plan": plan, "page": lambda a: page(a.data)}[args.what](args)


if __name__ == "__main__":
    main()
