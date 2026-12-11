"""Командний рядок Скрині.

    python -m skrynia --data "D:\\Скриня" import "W:\\звалка"     імпорт + розбір + події
    python -m skrynia --data "D:\\Скриня" serve                    вебсторінка http://127.0.0.1:8765
    python -m skrynia --data "D:\\Скриня" process                  дорозібрати чергу, перерахувати події
    python -m skrynia --data "D:\\Скриня" status                   що в архіві

Каталог даних можна задати й змінною SKRYNIA_DATA.
"""

import argparse
import sys

from . import cpu

# fewer threads + (except for the page) lower priority, before numpy / torch load (user, 2026-12-08)
cpu.setup(lower="serve" not in sys.argv[1:])

from . import config, db, importer, process  # noqa: E402


def _out(msg):
    print(msg, flush=True)


def cmd_process(con, cfg, everything=False, queue_only=False):
    if everything:
        for (fid,) in con.execute("SELECT id FROM files").fetchall():
            db.enqueue(con, "parse", fid, priority=70)
        con.commit()
        _out("Усі файли знову в черзі на розбір (нові сигнали з нової версії; файли не копіюються)")
    n = process.requeue_unparsed(con)
    if n:
        _out(f"Знову в черзі (з'явився читач): {n}")
    n = process.requeue_clip(con)
    if n:
        _out(f"CLIP: у черзі на схожість за виглядом {n}")
    if queue_only:
        _out(f"У черзі: {process.queued(con)}. Розбере сторінка (serve), якщо вона запущена.")
        return
    _out("Розбір файлів…")
    import time
    t0 = time.time()
    r = process.run_queue(con, cfg, _out)
    _out(f"  готово: розібрано {r.get('ok', 0)}, без читача вмісту {r.get('no_reader', 0)}, "
         f"CLIP {r.get('clip', 0)}, помилок {r.get('error', 0)}")
    process.finish(con, _out)
    from . import series
    series.review(con)
    if any(r.values()):
        process.log_run(con, r, time.time() - t0)
        _out(f"  усього {time.time() - t0:.0f} с")


def cmd_status(con, cfg):
    q = lambda sql, *a: con.execute(sql, a).fetchone()[0]  # noqa: E731
    _out(f"Дані: {cfg.data}")
    _out(f"Файлів: {q('SELECT COUNT(*) FROM files')}  ({q('SELECT COALESCE(SUM(size),0) FROM files') / 1e9:.2f} ГБ)")
    for kind, n in con.execute("SELECT kind, COUNT(*) FROM files GROUP BY kind ORDER BY 2 DESC"):
        _out(f"  {process.KIND_UA.get(kind, kind)}: {n}")
    n_events = q("SELECT COUNT(*) FROM label_details WHERE type='event'")
    n_queue = q("SELECT COUNT(*) FROM tasks WHERE state='queued'")
    _out(f"Подій: {n_events}")
    _out(f"Черга: {n_queue}")


def main(argv=None):
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(errors="replace")
    ap = argparse.ArgumentParser(prog="skrynia", description="Скриня — ядро архіву")
    ap.add_argument("--data", help="каталог даних архіву (або змінна SKRYNIA_DATA)")
    sub = ap.add_subparsers(dest="cmd", required=True)
    p_imp = sub.add_parser("import", help="імпортувати папку (джерело не змінюється)")
    p_imp.add_argument("folder")
    p_imp.add_argument("--no-process", action="store_true",
                       help="лише скопіювати; розбере запущена сторінка (serve) у фоні")
    p_proc = sub.add_parser("process", help="дорозібрати чергу, дублікати, події")
    p_proc.add_argument("--all", action="store_true", help="перерозібрати всі файли (після оновлення Скрині)")
    p_proc.add_argument("--queue-only", action="store_true",
                        help="лише поставити в чергу — розбере запущена сторінка (serve) у фоні")
    p_srv = sub.add_parser("serve", help="вебсторінка")
    p_srv.add_argument("--port", type=int, default=8765)
    p_srv.add_argument("--host", default="127.0.0.1")
    p_srv.add_argument("--no-open", action="store_true")
    sub.add_parser("status")
    sub.add_parser("probe-people", help="перевірка графа присутності людей на локальних прев’ю")
    p_labels = sub.add_parser("migrate-labels", help="перевірити міграцію міток на тимчасовій копії")
    p_labels.add_argument("--apply", action="store_true",
                          help="застосувати до робочої бази після збереження датованої копії")
    p_wrk = sub.add_parser("worker", help=argparse.SUPPRESS)      # started by serve: background work
    p_wrk.add_argument("--parent", type=int, default=0)
    sub.add_parser("patches", help="експеримент: карти кадру (DINOv2) і сторінка /experiment")
    p_chk = sub.add_parser("check", help="звірити базу з файлами на диску")
    p_chk.add_argument("--full", action="store_true", help="ще й перерахувати хеш кожного файлу (довго)")
    args = ap.parse_args(argv)

    cfg = config.load(args.data)
    if args.cmd == "migrate-labels":
        from . import label_migration, progress
        progress.stdout_ready()
        steps = progress.Progress(_out)
        try:
            report, backup = label_migration.run(cfg.db_path, apply=args.apply, progress=steps)
        except (OSError, ValueError) as exc:
            ap.exit(1, f"{exc}\n")
        _out("Перевірку пройдено." if not backup else "Міграцію застосовано й перевірено.")
        if backup:
            _out(f"Резервна копія: {backup}")
        for key, title in (("files", "Файлів"), ("migrated_labels", "Міток"),
                           ("file_labels", "Призначень"),
                           ("earlier_statements", "Твоїх позначок до оновлення (збережені, перевіряються заново)"),
                           ("earlier_rejections", "  з них відмов"),
                           ("user_statements", "Твоїх нових позначок"), ("user_rejections", "  з них відмов"),
                           ("links", "Зв’язків"),
                           ("journal_entries", "Записів журналу"), ("decisions", "Рішень")):
            _out(f"{title}: {report[key]}")
        return
    try:
        con = db.open_db(cfg)
    except db.LabelMigrationRequired as exc:
        ap.exit(1, f"{exc}\n")
    if args.cmd == "import":
        _out(f"Архів: {cfg.data}")
        s = importer.import_folder(con, cfg, args.folder, _out)
        _out(f"Імпорт: нових {s['new']} ({s['bytes_new'] / 1e6:.1f} МБ), копій того, що вже є (збережено раз) "
             f"{s['copies']}, імпортовано раніше {s['unchanged']}, помилок {s['errors']}, {s['seconds']} с")
        if s["mtime_unreliable"]:
            _out(f"  дати зміни файлів не враховуються (схоже на дату копіювання): {len(s['mtime_unreliable'])} папок")
        if not args.no_process:
            cmd_process(con, cfg)
        _out("Переглянути: python -m skrynia " + (f'--data "{args.data}" ' if args.data else "") + "serve")
    elif args.cmd == "process":
        cmd_process(con, cfg, everything=args.all, queue_only=args.queue_only)
    elif args.cmd == "check":
        r = importer.check(con, _out, full=args.full)
        _out(f"У базі файлів: {r['in_db']}")
        _out(f"  на диску є всі: {'так' if not r['missing'] else 'НІ, бракує ' + str(len(r['missing']))}")
        _out(f"  пошкоджені (інший розмір{'/хеш' if args.full else ''}): {len(r['bad'])}")
        _out(f"  на диску зайві (бази не знає): {len(r['orphans'])}")
        for p in (r["missing"] + r["bad"] + r["orphans"])[:20]:
            _out(f"    {p}")
    elif args.cmd == "status":
        cmd_status(con, cfg)
    elif args.cmd == "probe-people":
        from . import people_probe
        try:
            count = people_probe.run(con, cfg)
        except ImportError:
            ap.exit(1, "Для перевірки присутності людей потрібен OpenCV 4 із підтримкою HOG.\n")
        _out(f"Перевірено прев’ю: {count}")
    elif args.cmd == "worker":
        con.close()
        from . import web
        web.run_worker(cfg, args.parent)
    elif args.cmd == "patches":
        from . import patches
        if not patches.available():
            _out("Потрібно встановити: pip install timm scikit-learn  (модель ~90 МБ завантажиться сама)")
            return
        n = patches.requeue(con)
        _out(f"Карти кадру: у черзі {n} фото (перший раз модель завантажується ~хвилину)…")
        import time
        t0 = time.time()
        r = process.run_queue(con, cfg, _out, kinds=process.PATCH_KINDS)
        _out(f"  готово: {r.get('patches', 0)} фото, помилок {r.get('error', 0)}, {time.time() - t0:.0f} с")
        if patches.can_analyze():
            last = {"step": 0}

            def _step(step, steps, text, frac):          # one line per analysis step, not per percent
                if step != last["step"]:
                    last["step"] = step
                    _out(f"  аналіз, крок {step} з {steps}: {text}")
            res = patches.analyze(cfg, con, _step)
            _out(f"Місць (фонів, що повторюються): {len(res.get('places', []))}, речей: {len(res.get('things', []))}, "
                 f"наборів: {len(res.get('sets', []))}. Сторінка: http://127.0.0.1:8765/experiment")
        else:
            _out("Для аналізу потрібно: pip install scikit-learn")
    elif args.cmd == "serve":
        from . import web
        web.serve(cfg, args.host, args.port, open_browser=not args.no_open)


if __name__ == "__main__":
    main()
