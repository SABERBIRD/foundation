"""Імпорт папки: копія в архів за датою + SHA-256 за один прохід, точні дублікати, походження.

Джерело лише читається — нічого не переміщується й не видаляється.
Розбір вмісту не робиться тут: кожен новий файл ставиться в чергу `parse`.
"""

import hashlib
import os
import uuid
from datetime import datetime
from pathlib import Path

from . import db, images, media, names
from .sniff import kind_of, sniff

SKIP_NAMES = {"thumbs.db", "desktop.ini", ".ds_store", "icon\r", ".nomedia", "picasa.ini", ".picasa.ini"}
CHUNK = 1 << 20


def _iso_ts(ts: float) -> str:
    return datetime.fromtimestamp(ts).replace(microsecond=0).isoformat()


def volume_path(con, volume_id=None) -> tuple[int, Path]:
    row = con.execute("SELECT id, path FROM volumes WHERE role='originals' ORDER BY id LIMIT 1") \
        if volume_id is None else con.execute("SELECT id, path FROM volumes WHERE id=?", (volume_id,))
    r = row.fetchone()
    return r["id"], Path(r["path"])


def file_path(con, file_id: str) -> Path | None:
    r = con.execute("""SELECT v.path, l.rel_path FROM locations l JOIN volumes v ON v.id=l.volume_id
                       WHERE l.file_id=? ORDER BY l.volume_id LIMIT 1""", (file_id,)).fetchone()
    return Path(r["path"]) / r["rel_path"] if r else None


def storage_date(path: Path, name: str, ext: str, mtime: float) -> tuple[datetime, str]:
    """Дата для розкладання в «Оригінали/РРРР/ММ». Після імпорту файл більше не рухається."""
    if ext in (".jpg", ".jpeg", ".tif", ".tiff", ".webp", ".png"):
        d = images.quick_taken(path)
        if d:
            return d, "exif"
    fd = names.parse_filename_date(Path(name).stem)
    if fd:
        return fd[0], "filename"
    if ext in (".mp4", ".mov", ".3gp", ".m4v"):
        c = media.mp4_meta(path).get("created")
        if c:
            return datetime.fromisoformat(c), "video"
    return datetime.fromtimestamp(mtime), "mtime"


def _copy_hash(src, dst_tmp: Path) -> tuple[str, int]:
    h = hashlib.sha256()
    size = 0
    dst_tmp.parent.mkdir(parents=True, exist_ok=True)
    with (open(src, "rb") if not isinstance(src, (bytes, bytearray)) else _BytesReader(src)) as fi, \
            open(dst_tmp, "wb") as fo:
        while True:
            buf = fi.read(CHUNK)
            if not buf:
                break
            h.update(buf)
            fo.write(buf)
            size += len(buf)
        fo.flush()
        os.fsync(fo.fileno())
    return h.hexdigest(), size


def sha256_file(path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while True:
            buf = f.read(CHUNK)
            if not buf:
                break
            h.update(buf)
    return h.hexdigest()


def check(con, progress=print, full: bool = False) -> dict:
    """Звірка бази з диском: кожен файл з бази лежить на томі (розмір, за --full ще й хеш),
    і нема файлів на томі, яких не знає база."""
    out = {"in_db": 0, "missing": [], "bad": [], "orphans": []}
    known = set()
    for r in con.execute("""SELECT f.id, f.size, v.path, l.rel_path FROM files f
                            JOIN locations l ON l.file_id=f.id JOIN volumes v ON v.id=l.volume_id"""):
        out["in_db"] += 1
        p = Path(r["path"]) / r["rel_path"]
        known.add(os.path.normcase(str(p)))
        if not p.exists():
            out["missing"].append(str(p))
        elif p.stat().st_size != r["size"] or (full and sha256_file(p) != r["id"]):
            out["bad"].append(str(p))
        if full and out["in_db"] % 200 == 0:
            progress(f"  перевірено {out['in_db']}")
    for (vpath,) in con.execute("SELECT path FROM volumes").fetchall():
        for dp, dns, fns in os.walk(vpath):
            dns[:] = [d for d in dns if d != ".incoming"]
            for fn in fns:
                p = os.path.join(dp, fn)
                if os.path.normcase(p) not in known:
                    out["orphans"].append(p)
    return out


class _BytesReader:
    def __init__(self, data):
        self.data, self.pos = data, 0

    def read(self, n):
        b = self.data[self.pos:self.pos + n]
        self.pos += n
        return b

    def __enter__(self):
        return self

    def __exit__(self, *a):
        return False


def store(con, src, *, name: str, origin_path: str, rel: str, mtime: float | None,
          ctime: float | None, batch_id: int, parent_file_id: str | None = None,
          volume_id=None) -> tuple[str, bool]:
    """Зберегти файл (шлях або bytes) в архів. Повертає (id, новий?)."""
    vid, vroot = volume_path(con, volume_id)
    tmp = vroot / ".incoming" / (uuid.uuid4().hex + ".part")
    fid, size = _copy_hash(src, tmp)
    t = db.now()
    exists = con.execute("SELECT 1 FROM files WHERE id=?", (fid,)).fetchone()
    is_new = exists is None
    if is_new:
        ext = os.path.splitext(name)[1].lower()
        mt = mtime if mtime is not None else datetime.now().timestamp()
        d, _src = storage_date(tmp if isinstance(src, (bytes, bytearray)) else Path(src), name, ext, mt)
        sub = f"{d:%Y}/{d:%m}/{d:%Y-%m-%d_%H%M%S}_"
        n, orphan = 4, False
        while True:
            rel_path = f"{sub}{fid[:n]}{ext}"
            cand = vroot / rel_path
            if not cand.exists():
                break
            # файл уже лежить, але в базі його нема: імпорт перервали між копіюванням і записом
            # у базу — беремо наявний, а не кладемо другий
            if cand.stat().st_size == size and sha256_file(cand) == fid:
                orphan = True
                break
            n += 4
        final = vroot / rel_path
        final.parent.mkdir(parents=True, exist_ok=True)
        if orphan:
            tmp.unlink(missing_ok=True)
        else:
            os.replace(tmp, final)
        try:
            os.chmod(final, 0o444)      # оригінали — лише для читання
        except OSError:
            pass
        sn = sniff(final, ext)
        con.execute("""INSERT INTO files(id, size, ext, sniffed, kind, owner_id, batch_id, added_at)
                       VALUES(?,?,?,?,?,1,?,?)""", (fid, size, ext, sn, kind_of(sn), batch_id, t))
        con.execute("INSERT INTO locations(file_id, volume_id, rel_path, verified_at) VALUES(?,?,?,?)",
                    (fid, vid, rel_path, t))
        db.assign(con, fid, db.personal_space(con, 1), "user", model="owner")
        db.enqueue(con, "parse", fid, priority=10)
        db.log(con, "add", "file", fid, {"from": origin_path, "to": rel_path}, batch_id=batch_id, user_id=1)
    else:
        tmp.unlink(missing_ok=True)
    cur = con.execute("""INSERT OR IGNORE INTO origins(file_id, batch_id, path, rel, mtime, ctime,
                         parent_file_id, seen_at) VALUES(?,?,?,?,?,?,?,?)""",
                      (fid, batch_id, origin_path, rel,
                       _iso_ts(mtime) if mtime else None, _iso_ts(ctime) if ctime else None,
                       parent_file_id, t))
    if not is_new and cur.rowcount:
        db.log(con, "copy-seen", "file", fid, {"from": origin_path}, batch_id=batch_id, user_id=1)
        db.enqueue(con, "parse", fid, priority=20)   # нове походження → нові сигнали з назви/шляху
    return fid, is_new


def _unreliable_mtime_folders(entries) -> list[str]:
    """Папки, де дати зміни файлів — це дата копіювання, а не зйомки: ≥10 файлів і ≥80% з них
    змінені в межах 2 хвилин."""
    by_folder = {}
    for rel, mt in entries:
        by_folder.setdefault(rel.rsplit("/", 1)[0] if "/" in rel else "", []).append(mt)
    bad = []
    for folder, mts in by_folder.items():
        if len(mts) < 10:
            continue
        mts.sort()
        need = max(1, int(len(mts) * 0.8))
        j = 0
        for i in range(len(mts)):
            while mts[i] - mts[j] > 120:
                j += 1
            if i - j + 1 >= need:
                bad.append(folder)
                break
    return bad


# Папка-проєкт (Visual Studio, Python, Node, Unity…): зберігається цілком як проєкт — файли отримують
# мітку проєкту й не потрапляють у події, дублікати й опис моделлю (див. process.py, events.py, dups.py).
PROJECT_FILES = {"package.json", "pyproject.toml", "setup.py", "cargo.toml", "go.mod", "pom.xml", "build.gradle",
                 "build.gradle.kts", "cmakelists.txt", "gemfile", "composer.json", "requirements.txt", "makefile"}
PROJECT_EXT = (".sln", ".csproj", ".vcxproj", ".fsproj", ".vbproj", ".uproject", ".xcodeproj", ".pro")
PROJECT_DIRS = {".git", ".vs", ".idea", ".vscode", "ProjectSettings"}
# згенероване, що відтворюється збіркою/встановленням: усередині проєкту не імпортується
REGEN_DIRS = {"node_modules", "bin", "obj", "__pycache__", "venv", "env", ".venv", "build", "dist", "target",
              "packages", "library", "temp", "logs", ".gradle", ".pytest_cache", ".mypy_cache"}
REGEN_ANYWHERE = {"node_modules", "__pycache__"}


def is_project_dir(dirnames, filenames) -> bool:
    low = {f.lower() for f in filenames}
    return bool(low & PROJECT_FILES or any(f.endswith(PROJECT_EXT) for f in low)
                or set(dirnames) & PROJECT_DIRS or any(d.lower().endswith(".xcodeproj") for d in dirnames))


def import_folder(con, cfg, root: str, progress=print) -> dict:
    root_p = Path(root).expanduser().resolve()
    if not root_p.is_dir():
        raise SystemExit(f"Папки не знайдено: {root_p}")
    data_dir = cfg.data.resolve()
    t0 = datetime.now()
    with con:
        batch = con.execute("INSERT INTO batches(kind, root, user_id, started_at) VALUES('import', ?, 1, ?)",
                            (str(root_p), db.now())).lastrowid
        db.log(con, "import-start", "batch", batch, {"root": str(root_p)}, batch_id=batch, user_id=1)

    files = []
    projects, skipped = {}, 0             # корінь проєкту (як у origins.rel) → назва; пропущено згенерованих папок
    for dirpath, dirnames, filenames in os.walk(root_p):
        dp = Path(dirpath)
        if dp == data_dir or data_dir in dp.parents:
            dirnames[:] = []
            continue
        rel_dir = (Path(root_p.name) / dp.relative_to(root_p)).as_posix()
        inside = next((r for r in projects if rel_dir == r or rel_dir.startswith(r + "/")), None)
        if inside is None and is_project_dir(dirnames, filenames):
            projects[rel_dir] = dp.name
            inside = rel_dir
        keep = []
        for d in dirnames:
            if d.lower() in REGEN_ANYWHERE or (inside and d.lower() in REGEN_DIRS):
                skipped += 1
                continue
            keep.append(d)
        dirnames[:] = [d for d in keep if not d.startswith(".") and d != "$RECYCLE.BIN"]
        for fn in filenames:
            if fn.lower() in SKIP_NAMES or fn.startswith("._") or fn.startswith("~$"):
                continue
            files.append(dp / fn)
    files.sort()
    progress(f"Знайдено файлів: {len(files)}")

    stats = {"files": len(files), "new": 0, "copies": 0, "unchanged": 0, "errors": 0, "bytes_new": 0}
    entries = []
    for i, p in enumerate(files, 1):
        try:
            st = p.stat()
            rel = (Path(root_p.name) / p.relative_to(root_p)).as_posix()
            entries.append((rel, st.st_mtime))
            # той самий шлях, розмір і дата зміни, що вже імпортовано, — не читати файл удруге
            known = con.execute("""SELECT 1 FROM origins o JOIN files f ON f.id=o.file_id
                                   WHERE o.path=? AND o.mtime=? AND f.size=?""",
                                (str(p), _iso_ts(st.st_mtime), st.st_size)).fetchone()
            if known:
                stats["unchanged"] += 1
                continue
            fid, new = store(con, p, name=p.name, origin_path=str(p), rel=rel, mtime=st.st_mtime,
                             ctime=st.st_ctime, batch_id=batch)
            if new:
                stats["new"] += 1
                stats["bytes_new"] += st.st_size
            else:
                stats["copies"] += 1
        except Exception as e:     # один битий файл не зупиняє імпорт
            stats["errors"] += 1
            stats.setdefault("error_list", []).append(f"{p}: {e}")
            progress(f"  ! {p.name}: {e}")
        finally:
            con.commit()
            if i % 50 == 0 or i == len(files):
                progress(f"  {i}/{len(files)}  нових {stats['new']}, копій уже наявного {stats['copies']}, "
                         f"вже імпортовано раніше {stats['unchanged']}")
    stats["mtime_unreliable"] = _unreliable_mtime_folders(entries)
    stats["projects"] = projects
    stats["skipped_regen_dirs"] = skipped
    if projects:
        progress(f"Проєкти (зберігаються цілком, без подій і дублікатів): {', '.join(sorted(projects.values()))}"
                 + (f"; пропущено згенерованих папок (node_modules, bin, obj…): {skipped}" if skipped else ""))
    stats["seconds"] = round((datetime.now() - t0).total_seconds(), 1)
    with con:
        con.execute("UPDATE batches SET finished_at=?, stats=? WHERE id=?", (db.now(), db.dumps(stats), batch))
        db.log(con, "import-end", "batch", batch, {k: v for k, v in stats.items() if k != "error_list"},
               batch_id=batch, user_id=1)
    stats["batch"] = batch
    return stats
