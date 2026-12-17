"""Чутливе в тексті: ключі, токени, паролі, коди двофакторної автентифікації.

Що робиться з таким файлом:
- прапорець «Чутливе» (files.sensitive) + службова мітка з причиною;
- текст на сторінці замаскований, доки не натиснеш «показати»; у підказках пошуку — не показується;
- файл НЕ передається моделям ШІ (опис моделлю зору тощо), не йде в спільні простори й експорт
  без явної дії — щоб ключ не потрапив у звіт, скріншот чи чужу хмару.
«Схоже, але не те» (слово «пароль» без самого пароля, приклад ключа в документації) — теж
«Чутливе», але з «?»: безпечніше перестрахуватись; одним натиском знімається.

Скріни з кодами (зображення) — після OCR; поки ловиться лише текст документів.
"""

import re

STRONG = [
    ("приватний ключ", re.compile(r"-----BEGIN (?:[A-Z]+ )?PRIVATE KEY-----")),
    ("токен GitHub", re.compile(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{30,}\b|\bgithub_pat_[A-Za-z0-9_]{40,}\b")),
    ("ключ AWS", re.compile(r"\bAKIA[0-9A-Z]{16}\b")),
    ("ключ Google", re.compile(r"\bAIza[0-9A-Za-z_\-]{35}\b")),
    ("ключ OpenAI/Anthropic", re.compile(r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_\-]{20,}\b")),
    ("токен Slack", re.compile(r"\bxox[abprs]-[A-Za-z0-9\-]{10,}\b")),
    ("токен Telegram-бота", re.compile(r"\b\d{8,10}:[A-Za-z0-9_\-]{35}\b")),
    ("ключ 2FA (otpauth)", re.compile(r"otpauth://[^\s]+")),
    ("JWT-токен", re.compile(r"\beyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}")),
    ("пароль", re.compile(r"(?im)^\s*(?:password|passwd|pass|пароль|парол)\s*[:=]\s*\S{4,}")),
    ("резервні коди 2FA", re.compile(r"(?is)(?:backup|recovery|резервн\w*)\s+(?:codes?|код\w*).{0,200}?(?:\b\d{4}[ -]?\d{4}\b.*?){4,}")),
]
WEAK = [
    ("згадка пароля", re.compile(r"(?i)\b(?:password|пароль|парол[ьяі]|pin-?код|секретн\w+ ключ|api[ _-]?key|token|токен)\b")),
    ("схоже на ключ", re.compile(r"\b(?=[A-Za-z0-9_\-]*[A-Z])(?=[A-Za-z0-9_\-]*[a-z])(?=[A-Za-z0-9_\-]*\d)[A-Za-z0-9_\-]{32,}\b")),
]


def scan(text: str) -> dict:
    """{'strong': [вид…], 'weak': [вид…], 'spans': [(початок, кінець)…]} — що знайдено й де."""
    t = text[:300_000]
    strong, weak, spans = [], [], []
    for kind, rx in STRONG:
        for m in rx.finditer(t):
            if kind not in strong:
                strong.append(kind)
            spans.append(m.span())
    for kind, rx in WEAK:
        for m in rx.finditer(t):
            if kind == "схоже на ключ":
                spans.append(m.span())
            if kind not in weak:
                weak.append(kind)
    return {"strong": strong, "weak": weak, "spans": spans}


def mask(text: str) -> str:
    """Замаскувати знайдене: перші 4 символи лишаються, решта — •••."""
    spans = sorted(scan(text)["spans"])
    out, pos = [], 0
    for a, b in spans:
        if a < pos:
            continue
        out.append(text[pos:a])
        frag = text[a:b]
        out.append(frag[:4] + "•" * min(12, max(3, len(frag) - 4)))
        pos = b
    out.append(text[pos:])
    return "".join(out)
