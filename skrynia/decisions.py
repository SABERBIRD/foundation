"""Record label decisions and the evidence available when the archive asked."""

import hashlib
import json
from copy import deepcopy

from . import clip, db, label_schema


def proposals(con, session):
    if not session:
        return {}
    return {r["target"]: json.loads(r["evidence"]) for r in con.execute(
        "SELECT target, evidence FROM decision_proposals WHERE session=? AND answered=0", (session,))}


def show(con, session, files, labels, kind, confidence=None, details=None):
    if not session:
        return
    target = db.dumps([files, labels, kind])
    evidence = db.dumps({"files": files, "labels": labels, "kind": kind, "confidence": confidence, **(details or {})})
    con.execute("""INSERT INTO decision_proposals(session, target, evidence) VALUES(?,?,?)
                   ON CONFLICT(session, target) DO UPDATE SET evidence=excluded.evidence, answered=0
                   WHERE coalesce(json_extract(decision_proposals.evidence,'$.learning'),0)=0""",
                (session, target, evidence))


class Capture:
    def __init__(self, con, session=None):
        self.con = con
        self.session = session
        self.pending = proposals(con, session)
        row = con.execute("SELECT value FROM meta WHERE key='fusion_events'").fetchone()
        self.fusion = json.loads(row[0]) if row else {}
        weights = {k: self.fusion.get(k) for k in ("weights", "params", "prior")}
        self.versions = {
            "fusion": hashlib.sha256(db.dumps(weights).encode()).hexdigest() if weights["weights"] else None,
            "clip": clip.model_name(),
        }
        self.explainer = None
        self.members = {}

    def _file_evidence(self, fid, lid, label_type):
        rows = [dict(r) for r in self.con.execute("""
            SELECT source, model, sign, confidence, value, attribution, statement_source FROM legacy_file_labels
            WHERE file_id=? AND (label_id=? OR
                (source='model' AND json_extract(value,'$.мітка')=?))
            ORDER BY confidence DESC, source, model
            """, (fid, lid, lid))]
        archive = [r for r in rows if r["source"] == "model"]
        evidence = {"file": fid, "label": lid, "before": rows,
                    "confidence": archive[0]["confidence"] if archive else None,
                    "contributions": archive}
        if label_type == "event":
            evidence["graphs"] = self._event_evidence(fid, lid)
        return evidence

    def _event_evidence(self, fid, lid):
        if not self.versions["fusion"]:
            return {"pairs": 0, "reason": "fusion weights unavailable"}
        from . import facts, fusion, graphs
        if self.explainer is None:
            try:
                model = fusion.Model.from_table(self.fusion["weights"], self.fusion["prior"],
                                                graphs=deepcopy(graphs.EVENT_GRAPHS), params=self.fusion.get("params"))
            except KeyError:
                self.explainer = [], None, {}
            else:
                records = facts.load(self.con)
                self.explainer = records, model, {f.id: i for i, f in enumerate(records)}
        records, model, index = self.explainer
        if model is None:
            return {"pairs": 0, "reason": "stored fusion weights use an older graph layout"}
        if lid not in self.members:
            self.members[lid] = [r[0] for r in self.con.execute("""
                SELECT DISTINCT file_id FROM legacy_file_labels WHERE label_id=? AND sign=1
                AND NOT EXISTS (SELECT 1 FROM legacy_file_labels no WHERE no.label_id=?
                    AND no.file_id=legacy_file_labels.file_id AND no.source='user' AND no.sign=-1)
                ORDER BY file_id
                """, (lid, lid))]
        if fid not in index:
            return {"pairs": 0, "reason": "file facts unavailable"}
        others = [index[f] for f in self.members[lid] if f != fid and f in index]
        return fusion.explain(records, [index[fid]], others, model)

    def record(self, action, *, files=(), labels=(), details=None, proposal_kind=None):
        files, labels = list(files), list(labels)
        snapshots = []
        evidence = []
        for lid in labels:
            label = self.con.execute("SELECT type, name, extra FROM legacy_labels WHERE id=?", (lid,)).fetchone()
            if label:
                snapshot = {"id": lid, **dict(label)}
                if not files:
                    snapshot["members"] = [dict(r) for r in self.con.execute("""
                        SELECT file_id, source, model, sign, confidence FROM legacy_file_labels
                        WHERE label_id=? ORDER BY file_id, source, model
                        """, (lid,))]
                snapshots.append(snapshot)
                if files:
                    evidence.extend(self._file_evidence(fid, lid, label["type"]) for fid in files)
        targets = [key for key, item in self.pending.items()
                   if item["files"] == files and item["labels"] == labels and item["kind"] == proposal_kind]
        answers = [self.pending.pop(key) for key in targets]
        self.con.executemany("UPDATE decision_proposals SET answered=1 WHERE session=? AND target=?",
                             ((self.session, key) for key in targets))
        if action == "set" and answers:
            action = "confirm"
        confidence = next((item["confidence"] for item in answers if item["confidence"] is not None), None)
        if confidence is None and len(evidence) == 1:
            confidence = evidence[0]["confidence"]
        self.con.execute("""INSERT INTO decisions(at,user_id,action,files,labels,answered_proposal,confidence,
                          evidence,versions,session,unanswered,details,label_uuids) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)""",
                         (db.now(), 1, action, db.dumps(files), db.dumps(labels), bool(answers), confidence,
                          db.dumps({"labels": snapshots, "files": evidence, "proposals": answers}),
                          db.dumps(self.versions), self.session, db.dumps(list(self.pending.values())),
                          db.dumps(details or {}), db.dumps(label_schema.resolve_legacy(self.con, labels))))
        return action
