"""Сутності з тексту — кодом, без моделі. «Спільні ідентифікатори» (телефон, e-mail, IBAN,
номер авто, номер договору/полісу) зшивають документи в одну справу."""

import re

PHONE = re.compile(r"(?<![\d+])(?:\+?38)?[\s(]*0\d{2}[\s)\-]*\d{3}[\s\-]?\d{2}[\s\-]?\d{2}(?!\d)")
EMAIL = re.compile(r"(?<![\w.+-])[\w.+-]+@(?:[a-z0-9-]+\.)+([a-z]{2,24})(?![\w.-])", re.I)
# «media_call@2x.png» — це назва картинки для екранів Retina, а не пошта
FILE_EXT = {"png", "jpg", "jpeg", "gif", "svg", "webp", "bmp", "ico", "css", "js", "json", "xml", "html", "htm",
            "pdf", "txt", "mp4", "mp3", "woff", "woff2", "ttf", "eot", "map", "php", "py", "zip"}
# код і розмітка: номери й «пошти» там — шум
CODE_EXT = {".css", ".scss", ".less", ".js", ".mjs", ".ts", ".json", ".xml", ".svg", ".map", ".py", ".php",
            ".java", ".c", ".cpp", ".h", ".cs", ".go", ".rs", ".sql", ".yml", ".yaml", ".ini", ".cfg", ".log"}
IBAN = re.compile(r"\bUA\s?\d{2}(?:\s?\d){25}\b")
# номер авто: AA1234BB (латиниця або кирилиця, однаково виглядають)
PLATE = re.compile(r"(?<![\wА-ЯІЇЄҐ])([ABCEHIKMOPTXАВСЕНІКМОРТХ]{2})\s?(\d{4})\s?([ABCEHIKMOPTXАВСЕНІКМОРТХ]{2})(?![\wА-ЯІЇЄҐ])")
NUMBER = re.compile(r"(?:№|N°|No\.?|номер)\s*([A-ZА-ЯІЇЄҐ]{0,4}[-/]?\d[\d\-/]{3,20})", re.I)
EDRPOU = re.compile(r"(?:ЄДРПОУ|ЕДРПОУ|код)\D{0,10}(\d{8})(?!\d)", re.I)
AMOUNT = re.compile(r"(\d[\d\s]{0,9}[.,]\d{2})\s?(грн|uah|₴|\$|usd|€|eur)", re.I)
DATE = re.compile(r"(?<!\d)(0?[1-9]|[12]\d|3[01])[./](0?[1-9]|1[0-2])[./]((?:19|20)\d{2})(?!\d)")

CYR2LAT = str.maketrans("АВСЕНІКМОРТХ", "ABCEHIKMOPTX")


def _phone(s):
    d = re.sub(r"\D", "", s)
    if len(d) == 10 and d.startswith("0"):
        d = "38" + d
    return "+" + d if len(d) == 12 and d.startswith("380") else None


def extract(text: str, limit: int = 30) -> dict:
    """Повертає {вид: [значення…]}: телефон, email, iban, авто, номер, єдрпоу (мітки);
    суми й дати — лише дані (не мітки)."""
    t = text[:200_000]
    out = {}

    def add(kind, val):
        if val and val not in out.setdefault(kind, []) and len(out[kind]) < limit:
            out[kind].append(val)

    for m in PHONE.finditer(t):
        add("телефон", _phone(m.group(0)))
    for m in EMAIL.finditer(t):
        if m.group(1).lower() not in FILE_EXT:
            add("email", m.group(0).lower().strip("."))
    for m in IBAN.finditer(t):
        add("IBAN", re.sub(r"\s", "", m.group(0)))
    for m in PLATE.finditer(t.upper()):
        add("номер авто", "".join(m.groups()).translate(CYR2LAT))
    for m in NUMBER.finditer(t):
        add("номер", m.group(1).strip("-/"))
    for m in EDRPOU.finditer(t):
        add("ЄДРПОУ", m.group(1))
    for m in AMOUNT.finditer(t):
        add("сума", re.sub(r"\s", "", m.group(1)) + " " + m.group(2).lower())
    for m in DATE.finditer(t):
        d, mo, y = m.groups()
        add("дата", f"{y}-{int(mo):02d}-{int(d):02d}")
    return {k: v for k, v in out.items() if v}


LABEL_KINDS = ("телефон", "email", "IBAN", "номер авто", "номер", "ЄДРПОУ")
