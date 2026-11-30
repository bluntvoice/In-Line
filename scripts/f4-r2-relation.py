"""Validate synthetic relations on the isolated Windows runner, read-only."""
import json
import sqlite3
import sys
from pathlib import Path

path, phase = sys.argv[1:]
assert path.lower().replace("\\", "/").endswith("/in-line/inline.db")
assert phase in {"after", "reopen"}
db = sqlite3.connect(Path(path).resolve().as_uri() + "?mode=ro", uri=True)
db.row_factory = sqlite3.Row
assert db.execute("PRAGMA integrity_check").fetchall()[0][0] == "ok"
assert not db.execute("PRAGMA foreign_key_check").fetchall()
names = ("F4 R1 parent", "F4 R1 parent two", "F4 R1 child")
rows = [
    dict(row) for row in db.execute(
        "select id,title,permanent_number,parent_task_id,internal_notes,status from tasks where title in (?,?,?) order by id",
        names,
    )
]
assert [row["title"] for row in rows] == list(names), rows
assert [row["internal_notes"] for row in rows] == ["parent attribute", "second parent attribute", "child attribute"]
assert all(row["parent_task_id"] is None and row["status"] == "pending" for row in rows)
assert len({row["permanent_number"] for row in rows}) == 3
logs = [
    dict(row) for row in db.execute(
        "select content,created_at,operation_id from task_logs where task_id=? and log_type='relation' order by id",
        (rows[-1]["id"],),
    )
]
assert [row["content"] for row in logs] == [
    "设置所属任务：F4 R1 parent",
    "更换所属任务：F4 R1 parent → F4 R1 parent two",
    "解除所属任务：F4 R1 parent two",
], logs
assert all(row["created_at"] and row["operation_id"].startswith("timeline:v2:") for row in logs)
assert len({row["operation_id"] for row in logs}) == 3
print(json.dumps({"rows":rows,"logs":logs},ensure_ascii=False))
