"""Facts of every file in one place — tiers 1 and 2 of docs/fusion-graph.md ("Three tiers of facts").

Tier 1, metadata: size, format, kind, resolution, every date candidate (EXIF, file name, mtime, document,
the user's own date), camera, GPS, full paths, folders, file names with their sequence numbers.
Tier 2, computed without AI: SHA-256 (the file id), pixel hash, dHash, colours, sharpness / contrast.
Tier 3 (AI) is not here; graphs that need it read embeddings themselves.

Everything is already stored by import and processing (files, origins, file_labels); this module only
gathers it into one record per file, so every graph reads the same thing and no graph touches the
database. `load` reads the whole archive in a few queries (seconds for 100 000 files).
"""

import json
import re
from datetime import datetime

import numpy as np

# how much a date source knows about the moment (not the day): the reliable ones carry a real clock
RELIABLE = ("user", "exif", "video", "email")
WEAK = ("filename", "document", "mtime")
SEQ = re.compile(r"^(.*?)(\d{2,})(\D*)$")          # "IMG_0123" → prefix "IMG_", number 123


def _ts(iso):
    try:
        return datetime.fromisoformat(iso[:19]).timestamp()
    except (TypeError, ValueError):
        return None


def name_sequence(name: str):
    """(prefix, number) of a camera-style name, or None: 'DSC0101.JPG' → ('dsc', 101)."""
    stem = name.rsplit(".", 1)[0]
    m = SEQ.match(stem)
    if not m:
        return None
    return (m.group(1).lower(), int(m.group(2)))


class Facts:
    """One file. Plain attributes; None = unknown (a graph then says "don't know")."""
    __slots__ = ("id", "size", "ext", "kind", "w", "h", "t", "t_src", "dates", "camera", "subsec", "gps",
                 "paths", "folders", "names", "seqs", "pixel", "dhash", "colours", "sharp", "contrast",
                 "look", "kind_pic", "arrivals", "brightness", "people", "user_labels")

    def __init__(self, **kw):
        for k in self.__slots__:
            setattr(self, k, kw.get(k))

    @property
    def reliable(self) -> bool:
        return self.t_src in RELIABLE


def load(con, ids=None, *, include_sensitive=True) -> list[Facts]:
    """Facts of all files not in the bin (or of the given ids), in a stable order (by id)."""
    where = "WHERE f.trashed_at IS NULL"
    args = []
    if not include_sensitive:
        where += " AND f.sensitive=0"
    if ids is not None:
        ids = list(ids)
        if not ids:
            return []
        where += f" AND f.id IN ({','.join('?' * len(ids))})"
        args = ids
    rows = con.execute(f"""SELECT f.id, f.size, f.ext, f.kind, f.width, f.height, f.taken_at, f.date_source,
                                  f.pixel_hash, f.dhash, f.extra FROM files f {where} ORDER BY f.id""", args).fetchall()
    origins = {}
    for r in con.execute("SELECT file_id, rel, mtime, batch_id FROM origins ORDER BY id"):
        origins.setdefault(r["file_id"], []).append((r["rel"], r["mtime"], r["batch_id"]))
    colours = {}
    for r in con.execute("""SELECT fl.file_id, l.name, fl.confidence FROM legacy_file_labels fl
                            JOIN legacy_labels l ON l.id=fl.label_id JOIN legacy_labels p ON p.id=l.parent_id
                            WHERE p.type='facet' AND p.name='Колір' AND fl.sign=1"""):
        colours.setdefault(r["file_id"], {})[r["name"]] = r["confidence"]
    looks = {}
    try:                                   # CLIP image vectors (tier 3), already normalised; none → unknown
        from . import clip
        for r in con.execute("SELECT file_id, vec FROM embeddings WHERE model=?", (clip.model_name(),)):
            v = np.frombuffer(r[1], dtype="float32")
            n = float(np.linalg.norm(v))
            looks[r[0]] = v / n if n else None
    except Exception:
        looks = {}
    kinds = {}
    try:                                   # what kind of picture: photo / screenshot / drawing / sketch / document
        from . import clip
        pr = clip.kind_prompts(con)
        if pr and looks:
            names_k = list(pr)
            P = np.stack([pr[k] for k in names_k])
            for fid, v in looks.items():
                if v is not None:
                    kinds[fid] = names_k[int(np.argmax(P @ v))]
    except Exception:
        kinds = {}
    people = {r[0]: bool(r[1]) for r in con.execute("""
        SELECT file_id,json_extract(data,'$.present') FROM results
        WHERE step='people-present' AND model='opencv-hog-person' AND status='ok'
        AND json_type(data,'$.present') IN ('true','false')
        """)}
    out = []
    for r in rows:
        ex = json.loads(r["extra"] or "{}")
        ors = origins.get(r["id"], [])
        rels = [o[0] for o in ors]
        dates = {}
        for src in ("exif", "filename", "user"):
            if ex.get(f"date_{src}"):
                dates[src] = _ts(ex[f"date_{src}"])
        mt = [_ts(o[1]) for o in ors if o[1]]
        if any(mt):
            dates["mtime"] = min(x for x in mt if x)
        if r["date_source"] and r["taken_at"] and r["date_source"] not in dates:
            dates[r["date_source"]] = _ts(r["taken_at"])
        names = [x.rsplit("/", 1)[-1] for x in rels]
        q = ex.get("quality") or {}
        out.append(Facts(
            id=r["id"], size=r["size"], ext=(r["ext"] or "").lower().lstrip("."), kind=r["kind"],
            w=r["width"], h=r["height"],
            t=_ts(r["taken_at"]) if r["taken_at"] and r["date_source"] != "import" else None,
            t_src=r["date_source"], dates=dates,
            camera=(ex.get("camera") or None), subsec=ex.get("subsec"),
            gps=tuple(ex["gps"]) if ex.get("gps") else None,
            paths=rels, folders=sorted({x.rsplit("/", 1)[0] if "/" in x else "" for x in rels}),
            names=names, seqs=[s for s in (name_sequence(n) for n in names) if s],
            pixel=r["pixel_hash"], dhash=r["dhash"], colours=colours.get(r["id"], {}),
            sharp=q.get("sharp"), contrast=q.get("contrast"), brightness=q.get("brightness"),
            arrivals={(batch, rel.rpartition("/")[0]) for rel, _, batch in ors if batch is not None},
            people=people.get(r["id"]), look=looks.get(r["id"]), kind_pic=kinds.get(r["id"])))
    return out
