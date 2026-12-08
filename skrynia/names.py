"""Сигнали з назви файлу й шляху: дата в назві, шаблон серії, частини шляху."""

import re
from datetime import datetime

# 20240715_143022, 2024-07-15 14.30.22, Screenshot_2024-07-15-14-30-22, IMG-20240715-WA0001,
# PXL_20240715_143022123, photo_2024-07-15_14-30-22
FILENAME_DATE = re.compile(
    r"(?<!\d)((?:19|20)\d{2})[-_.]?(0[1-9]|1[0-2])[-_.]?(0[1-9]|[12]\d|3[01])"
    r"(?:[ _T.-]{0,3}([01]\d|2[0-3])[-_.:h]?([0-5]\d)[-_.:m]?([0-5]\d)\d{0,3})?(?!\d)")

# «фото (1).jpg», «фото - копія.jpg», «Copy of фото.jpg», «фото — копия (2).jpg»
COPY_SUFFIX = re.compile(r"(\s*\(\d{1,3}\)|\s*[-—–]\s*(копія|копия|copy)(\s*\(\d{1,3}\))?)+$", re.I)
COPY_PREFIX = re.compile(r"^(copy of|копія|копия)\s+", re.I)

# Папки, що нічого не кажуть про зміст (лише дуже слабкий сигнал)
GENERIC_FOLDERS = {
    "dcim", "camera", "100andro", "100media", "download", "downloads", "завантаження", "загрузки",
    "new folder", "нова папка", "новая папка", "фото", "photos", "photo", "pictures", "зображення",
    "изображения", "images", "img", "desktop", "робочий стіл", "рабочий стол", "documents", "документи",
    "документы", "whatsapp images", "whatsapp", "telegram", "telegram images", "screenshots", "скріншоти",
    "скриншоты", "misc", "різне", "разное", "temp", "tmp", "backup", "copy", "копія", "media", "sent",
    "private", "мої документи", "мои документы", "users", "files", "файли",
}


def parse_filename_date(name: str):
    """(datetime, has_time) або None."""
    m = FILENAME_DATE.search(name)
    if not m:
        return None
    y, mo, d, hh, mm, ss = m.groups()
    try:
        if hh is not None:
            return datetime(int(y), int(mo), int(d), int(hh), int(mm), int(ss)), True, m.span()
        return datetime(int(y), int(mo), int(d), 12, 0, 0), False, m.span()
    except ValueError:
        return None


def clean_stem(stem: str) -> str:
    s = COPY_PREFIX.sub("", stem)
    s = COPY_SUFFIX.sub("", s)
    return s.strip() or stem


def series(stem: str):
    """Шаблон серії й номер: 'IMG_2034' → ('IMG_####', 2034); 'Slide_3' → ('Slide_#', 3).
    Дата в назві з шаблону вирізається (інакше кожен кадр — своя «серія»)."""
    s = clean_stem(stem)
    fd = parse_filename_date(s)
    if fd:
        a, b = fd[2]
        s = s[:a] + "{дата}" + s[b:]
    m = None
    for m in re.finditer(r"\d+", s):
        pass
    if not m:
        return None
    digits = m.group(0)
    if len(digits) > 6:          # схоже на ідентифікатор, а не номер кадру
        return None
    before = s[m.start() - 1] if m.start() else " "
    if len(digits) == 4 and 1900 <= int(digits) <= 2100 and before in " (.,":
        return None              # «витрати 2024» — рік, а не номер (IMG_2034 — номер кадру)
    # «#» без довжини: «картинка 3» і «картинка 10» — та сама серія
    pattern = s[:m.start()] + "#" + s[m.end():]
    if not re.search(r"[^\W\d_]", pattern.replace("{дата}", "")):  # шаблон без жодної літери — не серія
        return None
    return pattern, int(digits)


def is_generic_folder(name: str) -> bool:
    n = name.strip().lower()
    if n in GENERIC_FOLDERS:
        return True
    if re.fullmatch(r"\d{3}[a-z_]*|\d{1,4}|[a-z]:?", n):    # 100CANON, 2019, C:
        return True
    return False


WORD = re.compile(r"[^\W_]+", re.U)


def words(text: str) -> list[str]:
    """Слова для пошуку: розбиває й CamelCase, і_підкреслення, і цифри від літер."""
    out = []
    for w in WORD.findall(text):
        parts = re.findall(r"[A-ZА-ЯІЇЄҐ]?[a-zа-яіїєґ']+|[A-ZА-ЯІЇЄҐ]+(?![a-zа-яіїєґ])|\d+", w) or [w]
        out.extend(parts)
    return out
