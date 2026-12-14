import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";

assert.equal(process.platform, "win32");
assert.equal(process.env.GITHUB_ACTIONS, "true");
assert.equal(process.env.RUNNER_ENVIRONMENT, "github-hosted");
assert.equal(process.env.GITHUB_REPOSITORY, "bluntvoice/In-Line");
assert.equal(process.env.GITHUB_REF, "refs/heads/diagnostics/v050-f5-r1-sidebar-20261211");
const proof = JSON.parse(readFileSync(join(process.env.GITHUB_WORKSPACE, "sidebar-evidence", "provenance.json"), "utf8"));
assert.equal(proof.candidate, "3d77abb37cbf75e690d630a731da5707da23e4f0");
assert.equal(proof.driver, process.env.GITHUB_SHA);

const [mode] = process.argv.slice(2);
assert(["scale", "populate"].includes(mode));
const database = join(process.env.APPDATA, "in-line", "inline.db");
const db = new DatabaseSync(database);
try {
  db.exec("PRAGMA busy_timeout=10000; PRAGMA foreign_keys=ON");
  assert.equal(db.prepare("SELECT MAX(version) AS version FROM schema_meta").get().version, 16);
  const rows = db.prepare("SELECT id,title,daily_sequence,ticket_date,department,contact,task_type FROM tasks").all();
  assert.equal(rows.length, 1);
  const anchor = rows[0];
  assert.equal(anchor.title, "核对合成侧栏样本");
  db.exec("BEGIN IMMEDIATE");
  if (mode === "scale") {
    db.prepare("INSERT INTO settings(key,value) VALUES('ui_scale','150') ON CONFLICT(key) DO UPDATE SET value=excluded.value").run();
  } else {
    const createTask = db.prepare(`INSERT INTO tasks(permanent_number,daily_sequence,ticket_date,department,contact,task_type,title,
      details,status,requested_deadline,created_at,updated_at,completed_at,archived_at,custom_sort_order,planned_date)
      VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)`);
    const queue = db.prepare(`INSERT INTO task_queue_entries(task_id,queue_date,daily_sequence,enqueued_at,created_at,updated_at)
      VALUES(?,?,?,?,?,?)`);
    const now = new Date().toISOString();
    let next = anchor.daily_sequence + 1;
    const add = (title,status,deadline,archived) => {
      const seq = next++;
      const ticket = anchor.ticket_date.replaceAll("-", "") + "-" + String(seq).padStart(2, "0");
      const done = archived ? now : null;
      const record = createTask.run(ticket,seq,anchor.ticket_date,anchor.department,anchor.contact,anchor.task_type,
        title,"隔离合成计数验收",status,deadline,now,now,done,done,seq,anchor.ticket_date);
      if (status === "pending") queue.run(record.lastInsertRowid,anchor.ticket_date,seq,now,now,now);
    };
    for (let i=1;i<=7;i++) add("待核对合成事项 "+i,"pending",null,false);
    for (let i=1;i<=163;i++) add("暂缓合成事项 "+i,"waiting_materials",i<=2 ? "2025-01-01T12:00:00+08:00" : null,false);
    for (let i=1;i<=301;i++) add("归档合成事项 "+i,"completed",null,true);
  }
  db.exec("COMMIT");
  assert.deepEqual(db.prepare("PRAGMA foreign_key_check").all(), []);
  const states = db.prepare("SELECT status,count(*) as count FROM tasks GROUP BY status ORDER BY status").all();
  console.log(JSON.stringify({ mode,states, scale:db.prepare("SELECT value FROM settings WHERE key='ui_scale'").get().value }));
} finally {
  db.close();
}
