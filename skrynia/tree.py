"""The label tree: one mechanism (user's decision, 2026-12-08, docs/decisions.md "One mechanism: labels in a
tree" and "Branches of the label tree").

There is only the label. A label may have child labels; a "group" is a label with children. A few wide top
branches are fixed here; below them the archive creates labels itself. At most three levels: branch ›
label › sub-label. «Метадані» is the service branch: the program needs it (type, format, dates, source)
and the user cannot delete its labels; he can still state another date (a vote on the time graph).

This module only decides WHERE a label is shown. Today the database still keeps the older label types
(tag / entity / collection / event / facet …); `branch_of` maps every one of them to a branch, so the
page and the file card show one tree. Moving labels between branches by usage (a background nobody
searches by sinks into service; WAR as event or project) is the archive's job, later.
"""

# order = order on the page; the last two are the neutral and the service branch
BRANCHES = ["Події", "Люди", "Тварини", "Речі", "Місця", "Вигляд", "Вміст", "Проєкти", "Інше", "Метадані"]
SERVICE = "Метадані"
NEUTRAL = "Інше"
COLLAPSED = {"Вміст", SERVICE}         # shown folded: found in text, and service information
MAX_DEPTH = 3                          # branch › label › sub-label: a person cannot take in more

# kind of a user / automatic label → branch, sub-branch (None = directly in the branch)
KIND_BRANCH = {
    "подія": ("Події", None), "людина": ("Люди", None), "тварина": ("Тварини", None),
    "виріб": ("Речі", "Вироби"), "бренд": ("Речі", "Бренди"), "місце": ("Місця", None),
    "проєкт": ("Проєкти", None), "документ": ("Вміст", None), "мітка": (NEUTRAL, None),
}

# facets read or computed from the file (parent label name) → branch, sub-branch
FACET_BRANCH = {
    "Дата": (SERVICE, "Дата"), "Папка": (SERVICE, "Джерело"), "Тип": (SERVICE, "Тип"),
    "Формат": (SERVICE, "Формат"),
    "Місце (GPS)": ("Місця", None), "Колір": ("Вигляд", "Колір"),
    "Автор": ("Люди", None), "Від кого": ("Люди", None),
    "Телефон": ("Вміст", "Телефон"), "Email": ("Вміст", "Email"), "IBAN": ("Вміст", "IBAN"),
    "Номер авто": ("Вміст", "Номер авто"), "Номер": ("Вміст", "Номер"), "ЄДРПОУ": ("Вміст", "ЄДРПОУ"),
}


def branch_of(type_: str, kind: str | None = None, facet: str | None = None) -> tuple[str, str | None]:
    """(branch, sub-branch or None) for a label of the old types.
    type_: labels.type; kind: extra.kind of a user/auto label; facet: the parent's name of a facet value."""
    if type_ == "event":
        return ("Події", None)
    if type_ in ("tag", "entity", "collection", "smart"):
        return KIND_BRANCH.get((kind or "мітка").lower(), (NEUTRAL, None))
    if type_ == "facet":
        return FACET_BRANCH.get(facet or "", (SERVICE, facet or None))
    if type_ == "letter":
        return ("Вміст", "Листи")
    return (SERVICE, None)


def removable(type_: str, branch: str) -> bool:
    """× on the file card: user / automatic labels and the look; never the service branch or text finds."""
    if branch == SERVICE or branch == "Вміст" and type_ == "facet":
        return False
    return type_ in ("event", "tag", "entity", "collection", "smart") or (type_ == "facet" and branch == "Вигляд")


def order(names) -> list[str]:
    """Branches first in the fixed order, anything unknown before the neutral and service branches."""
    names = list(dict.fromkeys(names))
    known = [b for b in BRANCHES if b in names]
    extra = [n for n in names if n not in BRANCHES]
    return [b for b in known if b not in (NEUTRAL, SERVICE)] + extra + [b for b in (NEUTRAL, SERVICE) if b in names]
