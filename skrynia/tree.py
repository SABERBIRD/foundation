"""Display labels by links to wide labels and rank them by size and use."""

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
    """Choose the initial slice when projecting a legacy label."""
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


def slices(con, user_id=1):
    """Place visible labels using their links to a wide label, then rank by size and use."""
    rows = con.execute("""
        WITH coverage AS (
            SELECT fl.label_id, COUNT(DISTINCT fl.file_id) AS n
            FROM file_labels fl JOIN files f ON f.id=fl.file_id AND f.trashed_at IS NULL
            WHERE fl.value>0 AND NOT EXISTS (
                SELECT 1 FROM file_labels no WHERE no.label_id=fl.label_id AND no.file_id=fl.file_id
                AND no.user_id=? AND no.source IN ('set','confirmed') AND no.value<0)
            GROUP BY fl.label_id
        ),
        placements AS (
            SELECT id,branch,sub,row_number() OVER (
                PARTITION BY id ORDER BY confirmed DESC,strength DESC,(sub IS NOT NULL) DESC,branch,sub
            ) AS preference FROM label_placements
        )
        SELECT l.id,l.name,l.properties,l.author,l.service,c.n,
               coalesce(p.branch,?) AS branch,p.sub
        FROM labels l JOIN coverage c ON c.label_id=l.id
        LEFT JOIN placements p ON p.id=l.id AND p.preference=1
        LEFT JOIN label_use usage ON usage.label_id=l.id AND usage.user_id=?
        WHERE (l.level='shared' OR l.author IS NULL OR l.author=?)
        AND (l.service=0 OR p.id IS NOT NULL)
        ORDER BY c.n DESC,coalesce(usage.opens,0) DESC,l.name,l.id
        """, (user_id, NEUTRAL, user_id, user_id))
    grouped = {}
    for row in rows:
        grouped.setdefault(row["branch"], {}).setdefault(row["sub"], []).append(row)
    return grouped



def file_places(con, fid):
    """Placements for the file card, keyed by the IDs used in its existing controls."""
    places = {}
    for row in con.execute("""
        SELECT i.legacy_id,p.branch,p.sub FROM label_placements p
        JOIN label_identifiers i ON i.id=p.id
        WHERE p.id IN (SELECT label_id FROM file_labels WHERE file_id=? AND value>0)
        ORDER BY p.confirmed DESC,p.strength DESC,(p.sub IS NOT NULL) DESC,p.branch,p.sub
        """, (fid,)):
        places.setdefault(row["legacy_id"], (row["branch"], row["sub"]))
    return places


def named_parents(con, fid):
    """Names of directed user links on the card, excluding the broad slices."""
    parents = {}
    for row in con.execute("""
        SELECT i.legacy_id,l.name FROM label_links link
        JOIN label_identifiers i ON i.id=link.from_id JOIN labels l ON l.id=link.to_id
        WHERE link.source='user' AND link.direction='from_to' AND link.strength>0
        AND link.to_id NOT IN (SELECT label_id FROM label_slices)
        AND link.from_id IN (SELECT label_id FROM file_labels WHERE file_id=? AND value>0)
        ORDER BY link.confirmed DESC,link.strength DESC,l.name,l.id
        """, (fid,)):
        parents.setdefault(row["legacy_id"], row["name"])
    return parents
