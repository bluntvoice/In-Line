import assert from 'node:assert/strict';
import { DatabaseSync } from 'node:sqlite';

const [mode, path] = process.argv.slice(2);
const db = new DatabaseSync(path, { readOnly: mode === 'verify' });
try {
  assert.equal(db.prepare('SELECT version FROM schema_meta').get().version, 16);
  if (mode === 'seed') {
    db.exec('PRAGMA busy_timeout=5000; BEGIN IMMEDIATE');
    db.prepare(
      "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<50000) " +
      "INSERT INTO tasks(permanent_number,daily_sequence,ticket_date,department,contact,task_type,title,details,status,created_at,updated_at,completed_at) " +
      "SELECT 'F5-'||n,n,'2026-11-30','海运业务部','张三','合同审查','合成备份批次 '||n,?,'completed', " +
      "'2026-11-30T09:00:00+08:00','2026-11-30T09:00:00+08:00','2026-11-30T09:00:00+08:00' FROM seq"
    ).run('合成正文'.repeat(340));
    db.exec('COMMIT');
  } else {
    const total = db.prepare("SELECT count(*) AS total FROM tasks WHERE permanent_number LIKE 'F5-%'").get().total;
    assert.equal(total, 50000);
    assert.equal(db.prepare('PRAGMA integrity_check').get().integrity_check, 'ok');
    assert.equal(db.prepare('SELECT count(*) AS total FROM f4_settings').get().total, 0);
    console.log(JSON.stringify({ archivedTasks: total, integrity: 'ok', privateStateExcluded: true }));
  }
} finally {
  db.close();
}
