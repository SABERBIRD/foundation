"""Visible archive labels and saved discoveries for the shared review page."""

from dataclasses import dataclass, field
from hashlib import sha256
import json


@dataclass
class Group:
    key: str
    name: str
    reason: str
    updated: str
    detail: str
    members: list = field(default_factory=list)
    visits: list = field(default_factory=list)
    proposed_label: str = ""


def collect(con, hidden, experiment):
    files = {r["id"]: r for r in con.execute(
        "SELECT id,ext,taken_at,sensitive FROM files WHERE trashed_at IS NULL ORDER BY taken_at,id"
    ) if r["id"] not in hidden}
    groups = {}
    rows = con.execute("""
        SELECT l.id,coalesce(n.name,l.name) AS name,l.updated_at AS changed,fl.file_id,max(fl.updated_at) AS applied,
               max(fl.user_id=1 AND fl.attribution='user' AND fl.source IN ('set','confirmed')) AS personal
        FROM labels l JOIN applied_file_labels fl ON fl.label_id=l.id
        LEFT JOIN personal_label_names n ON n.label_id=l.id AND n.user_id=1
        WHERE l.service=0 AND (l.level='shared' OR l.author IS NULL OR l.author=1)
        AND fl.value>0 AND NOT EXISTS (
            SELECT 1 FROM file_labels veto WHERE veto.label_id=l.id AND veto.file_id=fl.file_id
            AND veto.user_id=1 AND veto.source IN ('set','confirmed') AND veto.value<0)
        GROUP BY l.id,fl.file_id
    """)
    for r in rows:
        fid = r["file_id"]
        if fid not in files:
            continue
        key = r["id"]
        if key not in groups:
            groups[key] = Group(key, r["name"], "Знайдено архівом", r["changed"], "/label/" + key + "?own=1")
        group = groups[key]
        group.members.append(fid)
        group.updated = max(group.updated, r["applied"])
        if r["personal"]:
            group.reason = "Є твої позначки"

    pending = {}
    for r in con.execute("""
        SELECT c.label_id,l.name,l.type,c.file_id,c.updated_at FROM finding_candidates c
        JOIN label_details l ON l.id=c.label_id
        WHERE (l.level='shared' OR l.author IS NULL OR l.author=1)
          AND NOT EXISTS (SELECT 1 FROM previously_adopted_events h
                          WHERE h.label_id=c.label_id AND h.file_id=c.file_id)
          AND NOT EXISTS (SELECT 1 FROM applied_file_labels a
                          WHERE a.file_id=c.file_id AND a.label_id=c.label_id
                            AND (a.user_id IS NULL OR a.user_id=1))
        ORDER BY c.label_id,c.file_id
    """):
        fid = r["file_id"]
        if fid in files and not files[fid]["sensitive"]:
            lid = r["label_id"]
            if lid not in pending:
                pending[lid] = Group("", r["name"], "Можлива подія" if r["type"] == "event" else "Пропозиція мітки", r["updated_at"], "", proposed_label=lid)
            group = pending[lid]
            if not group.members or group.members[-1] != fid:
                group.members.append(fid)
            group.updated = max(group.updated, r["updated_at"])
    for group in pending.values():
        group.key = sha256(("proposal|" + group.proposed_label + "|" + "|".join(group.members)).encode()).hexdigest()
        groups[group.key] = group

    def candidate(name, reason, updated, detail, ids):
        members = sorted({f for f in ids if f in files and not files[f]["sensitive"]})
        if len(members) < 2:
            return
        key = sha256((reason + "|" + "|".join(members)).encode()).hexdigest()
        groups[key] = Group(key, name, reason, updated, detail + "&snapshot=" + key, members)

    row = con.execute("SELECT value FROM meta WHERE key='fusion_same_thing'").fetchone()
    if row:
        result = json.loads(row[0])
        for i, ids in enumerate(result["groups"]):
            candidate("Та сама річ", "Збіг між зйомками", result.get("found_at", {}).get(ids[0], result.get("computed", "")),
                      f"/fusion?mode=thing&ev={i}", ids)
    row = con.execute("SELECT value FROM meta WHERE key='fusion_series'").fetchone()
    if row:
        named = {r[0] for r in con.execute("SELECT key FROM meta WHERE key GLOB 'named_series:*'")}
        for proposal in json.loads(row[0])["groups"]:
            visits = [sorted(f for f in visit if f in files and not files[f]["sensitive"])
                      for visit in proposal["visits"]]
            visits = sorted(v for v in visits if v)
            if len(visits) < 2:
                continue
            key = sha256(("series|" + json.dumps(visits)).encode()).hexdigest()
            members = [f for visit in visits for f in visit]
            if "named_series:" + key in named:
                continue
            groups[key] = Group(key, "Можлива серія", f"Окремих відвідувань: {len(visits)}",
                                proposal["found"], "", members, visits)
    if experiment and experiment.get("version", 1) >= 4:
        for kind, title, reason, param in (("places", "Спільний фон", "Схожий фон кадрів", "bg"),
                                            ("things", "Схожий предмет", "Схожі частини кадру", "thing"),
                                            ("sets", "Зйомка", "Спільна зйомка за аналізом кадрів", "shoot")):
            for g in experiment.get(kind, []):
                positions = g["m"] if kind != "sets" else [i for p in g["parts"] for i in p["m"]]
                candidate(g.get("day") or title, reason, experiment.get("computed", ""),
                          f"/experiment?{param}={g['id']}", (experiment["ids"][i] for i in positions))
    for group in groups.values():
        group.members.sort(key=lambda f: (files[f]["taken_at"] or "", f))
    return files, groups
