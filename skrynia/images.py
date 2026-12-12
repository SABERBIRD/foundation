"""Зображення: EXIF, розмір, хеш пікселів, перцептивний хеш, гама, прев'ю. Лише Pillow."""

import colorsys
import hashlib
from datetime import datetime

try:
    from PIL import Image, ImageOps
    Image.MAX_IMAGE_PIXELS = 300_000_000
    HAVE_PIL = True
except ImportError:  # pragma: no cover
    HAVE_PIL = False

READABLE = {"jpeg", "png", "gif", "bmp", "tiff", "webp"}
VERSION = 4   # 2: поворот з EXIF у pixel_hash; 3: частки секунди (SubSecTimeOriginal); 4: якість кадру

EXIF_IFD = 0x8769
GPS_IFD = 0x8825


def _exif_dt(raw):
    if not raw:
        return None
    s = str(raw).strip().replace("\x00", "")
    for fmt in ("%Y:%m:%d %H:%M:%S", "%Y-%m-%d %H:%M:%S", "%Y:%m:%d %H:%M", "%Y:%m:%d"):
        try:
            d = datetime.strptime(s[:len(fmt) + 2].strip(), fmt)
            if d.year < 1980 or d.year > 2100:
                return None
            return d
        except ValueError:
            continue
    return None


def _ratio(v):
    try:
        return float(v)
    except (TypeError, ValueError, ZeroDivisionError):
        try:
            return v[0] / v[1]
        except Exception:
            return None


def _gps(gps: dict):
    try:
        lat, lon = gps.get(2), gps.get(4)
        if not lat or not lon:
            return None
        def deg(x):
            d, m, s = (_ratio(p) for p in x)
            return d + m / 60 + s / 3600
        la, lo = deg(lat), deg(lon)
        if str(gps.get(1, "N")).upper().startswith("S"):
            la = -la
        if str(gps.get(3, "E")).upper().startswith("W"):
            lo = -lo
        if abs(la) < 1e-6 and abs(lo) < 1e-6:
            return None
        if not (-90 <= la <= 90 and -180 <= lo <= 180):
            return None
        return round(la, 6), round(lo, 6)
    except Exception:
        return None


def read_exif(img) -> dict:
    out = {}
    try:
        exif = img.getexif()
    except Exception:
        return out
    if not exif:
        return out
    sub = {}
    try:
        sub = exif.get_ifd(EXIF_IFD) or {}
    except Exception:
        pass
    taken = _exif_dt(sub.get(36867)) or _exif_dt(sub.get(36868)) or _exif_dt(exif.get(306))
    if taken:
        out["taken"] = taken.isoformat()
        out["taken_tag"] = "DateTimeOriginal" if sub.get(36867) else "DateTime"
        ss = str(sub.get(37521) or "").strip().strip("\x00")      # SubSecTimeOriginal
        if ss.isdigit():
            out["subsec"] = ss
    make = str(exif.get(271) or "").strip().strip("\x00")
    model = str(exif.get(272) or "").strip().strip("\x00")
    if model:
        out["camera"] = model if (not make or model.lower().startswith(make.lower().split()[0])) \
            else f"{make} {model}"
    elif make:
        out["camera"] = make
    sw = str(exif.get(305) or "").strip().strip("\x00")
    if sw:
        out["software"] = sw
    try:
        gps = exif.get_ifd(GPS_IFD)
        g = _gps(gps) if gps else None
        if g:
            out["gps"] = g
    except Exception:
        pass
    out["tags"] = len(exif) + len(sub)
    return out


def _named_color(h, s, v):
    if v < 0.18:
        return "чорний"
    if s < 0.15:
        return "білий" if v > 0.85 else "сірий"
    deg = h * 360
    if (deg < 45 or deg >= 345) and v < 0.55:
        return "коричневий"
    if deg < 15 or deg >= 345:
        return "червоний"
    if deg < 40:
        return "помаранчевий"
    if deg < 70:
        return "жовтий"
    if deg < 165:
        return "зелений"
    if deg < 200:
        return "блакитний"
    if deg < 255:
        return "синій"
    if deg < 290:
        return "фіолетовий"
    return "рожевий"


NEUTRAL = {"чорний", "білий", "сірий"}


def palette(img) -> list[tuple[str, float, str]]:
    """Кольори: головні (≥ 20% пікселів) і акценти — насичені кольори, що займають мало місця,
    але кидаються в око (помаранчевий клапан на чорній сумці). (колір, частка, роль)."""
    small = img.convert("RGB").resize((64, 64))
    counts, vivid = {}, {}
    raw = small.tobytes()
    for i in range(0, len(raw), 3):
        r, g, b = raw[i], raw[i + 1], raw[i + 2]
        h, s_, v = colorsys.rgb_to_hsv(r / 255, g / 255, b / 255)
        name = _named_color(h, s_, v)
        counts[name] = counts.get(name, 0) + 1
        if name not in NEUTRAL and s_ >= 0.45 and v >= 0.35:
            vivid[name] = vivid.get(name, 0) + 1
    total = sum(counts.values())
    out = [(k, round(v / total, 2), "основний") for k, v in sorted(counts.items(), key=lambda x: -x[1])
           if v / total >= 0.2][:3]
    main = {k for k, _, _ in out}
    for k, v in sorted(vivid.items(), key=lambda x: -x[1]):
        if k not in main and v / total >= 0.03:
            out.append((k, round(v / total, 2), "акцент"))
        if len(out) >= 5:
            break
    return out


def dhash(img) -> str:
    g = img.convert("L").resize((9, 8), Image.LANCZOS)
    px = list(g.tobytes())
    bits = 0
    for row in range(8):
        for col in range(8):
            bits = (bits << 1) | (1 if px[row * 9 + col] > px[row * 9 + col + 1] else 0)
    return f"{bits:016x}"


def hamming(a: str, b: str) -> int:
    return bin(int(a, 16) ^ int(b, 16)).count("1")


def analyze(path) -> dict:
    """Усе дешеве з зображення за одне відкриття."""
    with Image.open(path) as img:
        img.seek(0)
        info = {"format": img.format, "width": img.width, "height": img.height,
                "frames": getattr(img, "n_frames", 1)}
        info.update(read_exif(img))
        img.load()
        h = hashlib.sha256()
        h.update(f"{img.mode}|{img.size}".encode())
        h.update(img.tobytes())
        # Пікселі ті самі, але інший EXIF-поворот — на екрані це інша картинка (повернута),
        # отже не «копія», а версія. Поворот дописується до хешу: «<хеш пікселів>:r<1..8>».
        try:
            orient = int(img.getexif().get(0x0112) or 1)
        except Exception:
            orient = 1
        info["pixel_hash"] = h.hexdigest() + (f":r{orient}" if orient != 1 else "")
        oriented = ImageOps.exif_transpose(img) if img.format in ("JPEG", "TIFF", "WEBP", "PNG") else img
        # Width and height as the picture is SHOWN: a phone often stores the frame lying and adds an EXIF
        # "rotate 90°"; raw img.size then calls every upright phone photo "horizontal" (user, 2026-12-08).
        info["width"], info["height"] = oriented.size
        rgb = oriented.convert("RGB")
        info["dhash"] = dhash(rgb)
        info["palette"] = palette(rgb)
        info["quality"] = quality(rgb)
    return info


def quality(rgb) -> dict:
    """Якість кадру без нейромереж — для вибору, який з дублікатів лишити.
    Міряється на зменшеній копії однакового розміру (довша сторона 1024), щоб кадри різної
    роздільності порівнювались чесно: різкість — дисперсія лапласіана (розмитий кадр — мала),
    пересвічене/провалене — частка пікселів біля 0 чи 255, контраст — розкид яскравості."""
    from PIL import ImageFilter, ImageStat
    g = rgb.convert("L")
    g.thumbnail((1024, 1024))
    lap = g.filter(ImageFilter.Kernel((3, 3), [0, 1, 0, 1, -4, 1, 0, 1, 0], scale=1, offset=128))
    hist = g.histogram()
    n = sum(hist) or 1
    stats = ImageStat.Stat(g)
    return {"sharp": round(ImageStat.Stat(lap).var[0], 2),
            "clipped": round((sum(hist[:3]) + sum(hist[253:])) / n, 4),
            "brightness": round(stats.mean[0], 2),
            "contrast": round(stats.stddev[0], 2)}


def make_preview(path, out_path, side: int = 480) -> bool:
    try:
        with Image.open(path) as img:
            img.seek(0)
            img = ImageOps.exif_transpose(img)
            img.thumbnail((side, side))
            if img.mode not in ("RGB", "L"):
                bg = Image.new("RGB", img.size, (190, 190, 190))
                rgba = img.convert("RGBA")
                bg.paste(rgba, mask=rgba.split()[-1])
                img = bg
            out_path.parent.mkdir(parents=True, exist_ok=True)
            tmp = out_path.with_suffix(".tmp")
            img.convert("RGB").save(tmp, "JPEG", quality=82)
            tmp.replace(out_path)
        return True
    except Exception:
        return False


def quick_taken(path):
    """Лише дата з EXIF (для розкладання файлу при імпорті)."""
    try:
        with Image.open(path) as img:
            e = read_exif(img)
        return datetime.fromisoformat(e["taken"]) if "taken" in e else None
    except Exception:
        return None
