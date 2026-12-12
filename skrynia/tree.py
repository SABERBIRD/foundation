"""Display linked labels and rank useful slices from the visible archive."""

from collections import Counter, defaultdict
from math import log1p

# order = order on the page; the last two are the neutral and the service branch
BRANCHES = ["Події", "Люди", "Тварини", "Речі", "Місця", "Час", "Вигляд", "Вміст", "Проєкти", "Інше", "Метадані"]
SERVICE = "Метадані"
NEUTRAL = "Інше"
COLLAPSED = {"Вміст", SERVICE}         # shown folded: found in text, and service information

# kind of a user / automatic label → branch, sub-branch (None = directly in the branch)
KIND_BRANCH = {
    "подія": ("Події", None), "людина": ("Люди", None), "тварина": ("Тварини", None),
    "виріб": ("Речі", "Вироби"), "бренд": ("Речі", "Бренди"), "місце": ("Місця", None),
    "проєкт": ("Проєкти", None), "документ": ("Вміст", None), "мітка": (NEUTRAL, None),
}

# facets read or computed from the file (parent label name) → branch, sub-branch
FACET_BRANCH = {
    "Дата": ("Час", None), "Папка": (SERVICE, "Джерело"), "Тип": (SERVICE, "Тип"),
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
            FROM applied_file_labels fl JOIN files f ON f.id=fl.file_id AND f.trashed_at IS NULL
            WHERE fl.value>0 AND (fl.user_id IS NULL OR fl.user_id=?) AND NOT EXISTS (
                SELECT 1 FROM applied_file_labels no WHERE no.label_id=fl.label_id AND no.file_id=fl.file_id
                AND no.user_id=? AND no.source IN ('set','confirmed') AND no.value<0)
            GROUP BY fl.label_id
        ),
        placements AS (
            SELECT id,branch,sub,row_number() OVER (
                PARTITION BY id ORDER BY confirmed DESC,strength DESC,(sub IS NOT NULL) DESC,branch,sub
            ) AS preference FROM label_placements
        )
        SELECT l.id,coalesce(n.name,l.name) AS name,l.properties,l.author,l.service,c.n,
               coalesce(p.branch,?) AS branch,p.sub
        FROM labels l JOIN coverage c ON c.label_id=l.id
        LEFT JOIN placements p ON p.id=l.id AND p.preference=1
        LEFT JOIN label_use usage ON usage.label_id=l.id AND usage.user_id=?
        LEFT JOIN personal_label_names n ON n.label_id=l.id AND n.user_id=?
        WHERE (l.level='shared' OR l.author IS NULL OR l.author=?)
        AND (l.service=0 OR p.id IS NOT NULL)
        ORDER BY c.n DESC,coalesce(usage.opens,0) DESC,l.name,l.id
        """, (user_id, user_id, NEUTRAL, user_id, user_id, user_id))
    grouped = {}
    for row in rows:
        grouped.setdefault(row["branch"], {}).setdefault(row["sub"], []).append(row)
    # An ordinary label with child links can be a slice too.
    labels = {r["id"]: r for parts in grouped.values() for rows in parts.values() for r in rows}
    for child, parent_name in con.execute("""
        SELECT k.from_id,coalesce(n.name,p.name) FROM label_links k JOIN labels p ON p.id=k.to_id
        LEFT JOIN personal_label_names n ON n.label_id=p.id AND n.user_id=?
        WHERE k.direction='from_to' AND k.strength>0 AND p.service=0 AND p.role IS NOT NULL
          AND (p.level='shared' OR p.author IS NULL OR p.author=?)
          AND k.source='user'""", (user_id,user_id)):
        if child in labels:
            bucket = grouped.setdefault(parent_name, {}).setdefault(None, [])
            if all(r["id"] != child for r in bucket):
                bucket.append(labels[child])
    return grouped


def ranked_slices(con, grouped, user_id=1):
    """Expected number of files distinguished by the children of a slice, weighted by opens."""
    files = defaultdict(set)
    for lid, fid in con.execute("""
        SELECT f.label_id,f.file_id FROM applied_file_labels f JOIN files x ON x.id=f.file_id
        WHERE f.value>0 AND (f.user_id IS NULL OR f.user_id=?) AND x.trashed_at IS NULL AND NOT EXISTS (
            SELECT 1 FROM applied_file_labels no WHERE no.label_id=f.label_id AND no.file_id=f.file_id
            AND no.user_id=? AND no.source IN ('set','confirmed') AND no.value<0)""", (user_id, user_id)):
        files[lid].add(fid)
    opens = dict(con.execute("SELECT label_id,opens FROM label_use WHERE user_id=?", (user_id,)))
    def score(name):
        members = defaultdict(set)
        children = {r["id"] for rows in grouped[name].values() for r in rows}
        for child in children:
            for fid in files[child]:
                members[fid].add(child)
        signatures = Counter(frozenset(v) for v in members.values())
        size = len(members)
        distinguishable = size - sum(n*n for n in signatures.values())/size if size else 0
        uses = sum(opens.get(child,0) for child in children)
        return -distinguishable * (1+log1p(uses)), -uses, name
    return sorted(grouped, key=score)



def file_places(con, fid):
    """Placements for the file card, keyed by the IDs used in its existing controls."""
    places = {}
    for row in con.execute("""
        SELECT p.id,p.branch,p.sub FROM label_placements p
        WHERE p.id IN (SELECT label_id FROM applied_file_labels WHERE file_id=? AND value>0)
        ORDER BY p.confirmed DESC,p.strength DESC,(p.sub IS NOT NULL) DESC,p.branch,p.sub
        """, (fid,)):
        places.setdefault(row["id"], (row["branch"], row["sub"]))
    return places


def named_parents(con, fid):
    """Names of directed user links on the card, excluding the broad slices."""
    parents = {}
    for row in con.execute("""
        SELECT link.from_id AS id,l.name FROM label_links link
        JOIN labels l ON l.id=link.to_id
        WHERE link.source='user' AND link.direction='from_to' AND link.strength>0
        AND link.to_id NOT IN (SELECT label_id FROM label_slices)
        AND link.from_id IN (SELECT label_id FROM applied_file_labels WHERE file_id=? AND value>0)
        ORDER BY link.confirmed DESC,link.strength DESC,l.name,l.id
        """, (fid,)):
        parents.setdefault(row["id"], row["name"])
    return parents
