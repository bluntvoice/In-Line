import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';

assert.equal(process.platform, 'win32');
assert.equal(process.env.GITHUB_ACTIONS, 'true');
assert.equal(process.env.RUNNER_ENVIRONMENT, 'github-hosted');
assert.equal(process.env.GITHUB_REPOSITORY, 'bluntvoice/In-Line');
assert.equal(process.env.GITHUB_REF, 'refs/heads/diagnostics/v050-f5-r1-phase3-20261207-r2');
const proof = JSON.parse(readFileSync(join(process.env.GITHUB_WORKSPACE, 'phase3-evidence', 'provenance.json'), 'utf8'));
assert.equal(proof.candidate, '1b644aff87675b50e39a5840851faf73a9b58d16');
assert.equal(proof.driver, process.env.GITHUB_SHA);
const [mode, task] = process.argv.slice(2);
assert(['snapshot', 'add-legacy'].includes(mode));
const database = join(process.env.APPDATA, 'in-line', 'inline.db');
const db = new DatabaseSync(database, { readOnly: mode === 'snapshot' });
try {
  db.exec('PRAGMA busy_timeout=6000; PRAGMA foreign_keys=ON');
  assert.equal(db.prepare('SELECT MAX(version) AS version FROM schema_meta').get().version, 16);
  assert.equal(db.prepare('PRAGMA integrity_check').get().integrity_check, 'ok');
  assert.deepEqual(db.prepare('PRAGMA foreign_key_check').all(), []);
  const matter = db.prepare('SELECT id,title,status,permanent_number,ticket_date,daily_sequence FROM tasks WHERE title=?').get(task);
  assert(matter, 'expected a named synthetic matter');
  if (mode === 'add-legacy') {
    assert.equal(task, '核对旧版办理留痕');
    assert.equal(db.prepare('SELECT COUNT(*) AS count FROM task_work_events WHERE task_id=?').get(matter.id).count, 0);
    const at = '2026-12-01T09:00:00+08:00';
    db.exec('BEGIN IMMEDIATE');
    db.prepare('INSERT INTO task_work_events(task_id,result_status,handled_at,task_type_snapshot,source,note,created_at,updated_at,voided_at) VALUES(?,?,?,?,?,?,?,?,?)')
      .run(matter.id, 'processed', at, '合同审查', 'manual', '原版无关联的办理', at, at, at);
    const log = db.prepare('INSERT INTO task_logs(task_id,log_type,content,created_at) VALUES(?,?,?,?)');
    log.run(matter.id, 'work', '旧版办理记录应该保持原样', at);
    log.run(matter.id, 'audit', '作废一条结构化处理活动', at);
    db.exec('COMMIT');
  }
  const id = matter.id;
  console.log(JSON.stringify({
    matter,
    logs: db.prepare('SELECT id,log_type,content,created_at,operation_id FROM task_logs WHERE task_id=? ORDER BY created_at DESC,id DESC').all(id),
    events: db.prepare('SELECT id,source,note,handled_at,voided_at,correction_of FROM task_work_events WHERE task_id=? ORDER BY id').all(id),
    queue: db.prepare('SELECT id,queue_date,daily_sequence,enqueued_at,closed_at FROM task_queue_entries WHERE task_id=? ORDER BY id').all(id),
  }));
} finally {
  db.close();
}
