"""Модуль CLIP: ембединги зображень і тексту в одному просторі.

Дає: пошук за змістом («руда сумка на вулиці»), «знайти схожі», схожість вигляду як сигнал
для подій і під-подій, перевірку ручних міток (файл, не схожий на решту позначених; схожий
сусід, якого забули позначити).

Необов'язковий: без torch і open_clip ядро працює як раніше. Модель — та сама, що в story-probe:
мультимовна (розуміє український текст), працює на процесорі.
    pip install torch --index-url https://download.pytorch.org/whl/cpu
    pip install open_clip_torch

Ембединги зберігаються в БД з назвою моделі: заміна моделі = нові записи, старі не заважають.
Для тестів без torch: SKRYNIA_FAKE_CLIP=1 — простий «ембединг» з кольорів (лише для перевірки
конвеєра, не для якості).
"""

import hashlib
import importlib.util
import os
import threading

from . import db

MODEL = ("xlm-roberta-base-ViT-B-32", "laion5b_s13b_b90k")
MODEL_NAME = "clip:" + MODEL[0]
VERSION = 1

_lock = threading.Lock()
_model = None
_matrix_cache = {"key": None, "ids": None, "m": None}


def fake() -> bool:
    return os.environ.get("SKRYNIA_FAKE_CLIP") == "1"


def model_name() -> str:
    return "clip:fake" if fake() else MODEL_NAME


def available() -> bool:
    """Чи можна рахувати ембединги (без завантаження моделі)."""
    if not _has("numpy"):
        return False
    return fake() or (_has("torch") and _has("open_clip"))


def can_search(con) -> bool:
    """Пошук за змістом можливий, якщо модуль встановлено й є хоч один ембединг."""
    return available() and bool(con.execute("SELECT 1 FROM embeddings WHERE model=? LIMIT 1",
                                            (model_name(),)).fetchone())


def _has(mod) -> bool:
    return importlib.util.find_spec(mod) is not None


def _load():
    global _model
    with _lock:
        if _model is None:
            if fake():
                _model = "fake"
            else:
                # модель уже скачана — не стукати в інтернет (Hugging Face) при кожному запуску;
                # перший раз (кешу ще нема) — скачати
                os.environ.setdefault("HF_HUB_DISABLE_TELEMETRY", "1")
                os.environ["HF_HUB_OFFLINE"] = "1"
                os.environ["TRANSFORMERS_OFFLINE"] = "1"
                import open_clip
                import torch
                from . import cpu
                cpu.torch_threads(torch)
                try:
                    m, _, pre = open_clip.create_model_and_transforms(MODEL[0], pretrained=MODEL[1], device="cpu")
                except Exception:
                    os.environ["HF_HUB_OFFLINE"] = "0"
                    os.environ["TRANSFORMERS_OFFLINE"] = "0"
                    m, _, pre = open_clip.create_model_and_transforms(MODEL[0], pretrained=MODEL[1], device="cpu")
                m.eval()
                _model = (m, pre, open_clip.get_tokenizer(MODEL[0]), torch)
    return _model


def _norm(v):
    import numpy as np
    v = np.asarray(v, dtype="float32")
    n = float(np.linalg.norm(v))
    return v / n if n else v


def _fake_image(path):
    from PIL import Image
    with Image.open(path) as im:
        v = [c / 255 - 0.5 for c in im.convert("RGB").resize((8, 8)).tobytes()]
    return _norm(v)


def _fake_text(text):
    h = hashlib.sha256(text.lower().encode()).digest() * 6
    return _norm([b / 255 - 0.5 for b in h[:192]])


def encode_images(paths):
    """Список шляхів → список нормованих векторів (None, де не вдалося)."""
    m = _load()
    if m == "fake":
        return [_fake_image(p) for p in paths]
    model, pre, _tok, torch = m
    from PIL import Image, ImageOps
    out, batch, idx = [None] * len(paths), [], []
    for i, p in enumerate(paths):
        try:
            with Image.open(p) as im:
                batch.append(pre(ImageOps.exif_transpose(im).convert("RGB")))
                idx.append(i)
        except Exception:
            pass
    if batch:
        with _lock, torch.no_grad():
            feats = model.encode_image(torch.stack(batch))
        for i, f in zip(idx, feats):
            out[i] = _norm(f.cpu().numpy())
    return out


def encode_text(text: str):
    m = _load()
    if m == "fake":
        return _fake_text(text)
    model, _pre, tok, torch = m
    with _lock, torch.no_grad():
        f = model.encode_text(tok([text]))[0]
    return _norm(f.cpu().numpy())


# ---------------------------------------------------------------- база

def save(con, fid: str, vec) -> None:
    con.execute("""INSERT OR REPLACE INTO embeddings(file_id, model, version, dim, vec, created_at)
                   VALUES(?,?,?,?,?,?)""", (fid, model_name(), VERSION, len(vec), vec.astype("float32").tobytes(), db.now()))


def matrix(con):
    """(ids, матриця N×D) усіх ембедингів поточної моделі; кешується до зміни кількості."""
    import numpy as np
    # REPLACE дає новий rowid — тож заміна вектора теж скидає кеш
    key = con.execute("SELECT COUNT(*), MAX(rowid) FROM embeddings WHERE model=?", (model_name(),)).fetchone()
    key = tuple(key)
    if _matrix_cache["key"] != key:
        rows = con.execute("""SELECT e.file_id, e.vec FROM embeddings e JOIN files f ON f.id=e.file_id
                              WHERE e.model=? AND f.trashed_at IS NULL""", (model_name(),)).fetchall()
        ids = [r[0] for r in rows]
        m = np.stack([np.frombuffer(r[1], dtype="float32") for r in rows]) if rows else np.zeros((0, 1), "float32")
        _matrix_cache.update(key=key, ids=ids, m=m)
    return _matrix_cache["ids"], _matrix_cache["m"]


def vectors(con) -> dict:
    ids, m = matrix(con)
    return {fid: m[i] for i, fid in enumerate(ids)}


def query_vec(text: str):
    """Текст запиту → вектор. Одне слово («руда») для CLIP двозначне (колір? руда-мінерал?),
    тож усереднюємо сам запит і «фото: запит» — так модель краще розуміє, що шукаємо на фото."""
    import numpy as np
    v = encode_text(text) + encode_text(f"фото: {text}")
    return v / np.linalg.norm(v)


def search_text(con, text: str, limit: int = 120):
    """Пошук за змістом: (сильні, слабші) — списки [(file_id, схожість)], найсхожіші першими.
    Сильні — помітно вищі за решту архіву (≥ середнє + 2,5σ і недалеко від найкращого),
    слабші — ще над загальним фоном (≥ середнє + 1,5σ)."""
    ids, m = matrix(con)
    if not ids:
        return [], []
    s = m @ query_vec(text)
    mean, std = float(s.mean()), float(s.std()) or 1e-6
    order = s.argsort()[::-1][:limit]
    top = float(s[order[0]])
    strong_floor = max(mean + 2.5 * std, top - 0.05)
    weak_floor = mean + 1.5 * std
    strong = [(ids[i], float(s[i])) for i in order if float(s[i]) >= strong_floor]
    weak = [(ids[i], float(s[i])) for i in order if weak_floor <= float(s[i]) < strong_floor][:60]
    return strong[:60], weak


def similar(con, fid: str, limit: int = 60):
    ids, m = matrix(con)
    if fid not in ids:
        return []
    s = m @ m[ids.index(fid)]
    order = s.argsort()[::-1]
    return [(ids[i], float(s[i])) for i in order if ids[i] != fid][:limit]


def missing(con) -> list[str]:
    """Зображення з прев'ю, для яких ще нема ембединга поточної моделі."""
    return [r[0] for r in con.execute(
        """SELECT f.id FROM files f WHERE f.kind='image' AND f.parse_state='ok' AND f.trashed_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM embeddings e WHERE e.file_id=f.id AND e.model=?)""", (model_name(),))]


def unload() -> None:
    """Free the memory the CLIP model holds (it loads again on the next use)."""
    global _model
    with _lock:
        _model = None


# ---------------------------------------------------------------- what kind of picture (user, 2026-12-08)

KINDS = {
    "фото": ["a photo", "a photograph of people or a place", "a product photo"],
    "скріншот": ["a screenshot of a phone screen", "a screenshot of a computer screen", "a screenshot of an app"],
    "цифровий малюнок": ["a digital illustration", "a digital drawing", "a logo or graphic design"],
    "ескіз на папері": ["a photo of a hand-drawn sketch on paper", "a pencil drawing on paper", "a pattern drawn on paper"],
    "документ": ["a scanned document", "a photo of a printed document", "a photo of a receipt"],
}


def kind_prompts(con, compute: bool = False):
    """{kind: mean text vector} for the current model, kept in meta; computed only where the model can run
    (the worker), the page just reads them. None when not yet computed."""
    import json
    import numpy as np
    key = "clip_kinds"
    row = con.execute("SELECT value FROM meta WHERE key=?", (key,)).fetchone()
    if row:
        d = json.loads(row[0])
        if d.get("model") == model_name() and set(d.get("kinds", {})) == set(KINDS):
            return {k: np.asarray(v, "float32") for k, v in d["kinds"].items()}
    if not compute or not available():
        return None
    out = {k: _norm(np.mean([encode_text(t) for t in ts], axis=0)) for k, ts in KINDS.items()}
    con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES(?, ?)",
                (key, json.dumps({"model": model_name(), "kinds": {k: v.tolist() for k, v in out.items()}})))
    con.commit()
    return out


def kind_of(con, fid):
    """(kind, {kind: share}) for one file — what CLIP thinks the picture is; None when it cannot say yet."""
    import numpy as np
    pr = kind_prompts(con)
    row = con.execute("SELECT vec FROM embeddings WHERE file_id=? AND model=?", (fid, model_name())).fetchone()
    if not pr or not row:
        return None
    v = np.frombuffer(row[0], dtype="float32")
    v = v / (np.linalg.norm(v) or 1.0)
    names = list(pr)
    sims = np.array([float(pr[k] @ v) for k in names])
    p = np.exp((sims - sims.max()) * 100.0)            # CLIP's own logit scale
    p = p / p.sum()
    return names[int(np.argmax(sims))], {k: float(x) for k, x in zip(names, p)}
