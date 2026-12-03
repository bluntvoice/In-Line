import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync } from 'node:fs';
import { dirname } from 'node:path';
import { DatabaseSync } from 'node:sqlite';

const [operation, file, versionText] = process.argv.slice(2);
const version = Number(versionText);
const legacyCommit = '1baac96252af2665274f2a955b3adacfa80519fd';
const row = {
  id: 87101,
  title: 'F5 合成事项',
  department: '海运业务部',
  contact: '张三',
  taskType: '合同审查',
};

function schemaVersion(db) {
  return db.prepare('SELECT max(version) AS version FROM schema_meta').get().version;
}

function createV8(db) {
  const source = execFileSync('git', ['show', legacyCommit + ':src-tauri/src/database.rs'], { encoding: 'utf8' });
  const batches = Array.from(source.matchAll(/\.execute_batch\(\s*"([^"]+)"/g), match => match[1]);
  function executeBatch(needle) {
    const sql = batches.filter(batch => batch.includes(needle));
    assert.equal(sql.length, 1, 'exactly one historical SQL batch: ' + needle);
    db.exec(sql[0]);
  }
  function addColumn(table, name, definition) {
    const columns = db.prepare('SELECT name FROM pragma_table_info(?)').all(table);
    if (!columns.some(column => column.name === name)) {
      db.exec('ALTER TABLE ' + table + ' ADD COLUMN ' + name + ' ' + definition);
    }
  }

  executeBatch('CREATE TABLE IF NOT EXISTS schema_meta');
  addColumn('tasks', 'requested_deadline_label', 'TEXT');
  addColumn('master_values', 'usage_count', 'INTEGER NOT NULL DEFAULT 0');
  addColumn('master_values', 'manual_order', 'INTEGER');
  executeBatch('CREATE TABLE IF NOT EXISTS task_queue_entries');
  addColumn('tasks', 'is_import_conflict', 'INTEGER NOT NULL DEFAULT 0');
  addColumn('tasks', 'parent_task_id', 'INTEGER REFERENCES tasks(id) ON DELETE SET NULL');
  addColumn('tasks', 'subtask_sort_order', 'INTEGER NOT NULL DEFAULT 0');
  executeBatch('INSERT INTO schema_meta(version) VALUES(8)');
}

function seedRow(db) {
  const stamp = '2026-12-03T09:00:00+08:00';
  db.exec('PRAGMA foreign_keys=ON; BEGIN IMMEDIATE');
  db.prepare('INSERT INTO tasks (id,permanent_number,daily_sequence,ticket_date,department,contact,task_type,title,details,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)')
    .run(row.id, '20261203-01', 1, '2026-12-03', row.department, row.contact, row.taskType, row.title, '隔离原生验收', stamp, stamp);
  db.prepare('INSERT INTO task_queue_entries (task_id,queue_date,daily_sequence,enqueued_at,created_at,updated_at) VALUES (?,?,?,?,?,?)')
    .run(row.id, '2026-12-03', 1, stamp, stamp, stamp);
  db.exec('COMMIT');
}

assert(['seed-v8', 'seed', 'verify', 'verify-settings', 'verify-mcp-backup'].includes(operation));
assert(version === 8 || version === 16);
if (operation === 'seed-v8') {
  assert.equal(version, 8);
  assert.equal(existsSync(file), false);
  mkdirSync(dirname(file), { recursive: true });
} else {
  assert(existsSync(file), 'expected an existing isolated database');
}

const db = new DatabaseSync(file, { readOnly: operation.startsWith('verify') });
try {
  db.exec('PRAGMA busy_timeout=5000');
  if (operation === 'seed-v8') createV8(db);
  assert.equal(schemaVersion(db), version);
  if (!operation.startsWith('verify')) seedRow(db);
  if (operation === 'seed' && version === 16) {
    db.exec('INSERT INTO f4_settings VALUES (1, 0) ON CONFLICT(singleton) DO UPDATE SET enabled=excluded.enabled');
  }
  assert.equal(db.prepare('PRAGMA integrity_check').get().integrity_check, 'ok');
  assert.deepEqual(db.prepare('PRAGMA foreign_key_check').all(), []);
  const actual = db.prepare('SELECT id,title,department,contact,task_type AS taskType FROM tasks WHERE id=?').get(row.id);
  assert.deepEqual({ ...actual }, row);
  assert.equal(db.prepare('SELECT count(*) AS total FROM task_queue_entries WHERE task_id=?').get(row.id).total, 1);
  const archived = operation === 'verify-mcp-backup';
  if (archived) {
    const tables = ['f4_task_samples', 'f4_task_origin', 'f4_name_resets', 'f4_seen_epochs',
      'f4_pauses', 'f4_evidence', 'f4_settings', 'f4_import_identity'];
    for (const table of tables) {
      assert.equal(db.prepare('SELECT count(*) AS total FROM ' + table).get().total, 0);
    }
    assert.equal(db.prepare('SELECT count(*) AS total FROM f4_archive_marker').get().total, 1);
  } else if (operation === 'verify-settings') {
    assert.equal(db.prepare('SELECT enabled FROM f4_settings WHERE singleton=1').get().enabled, 0);
  }
  console.log(JSON.stringify({ version, integrity: 'ok', syntheticItemPreserved: true, privateStateExcluded: archived }));
} finally {
  db.close();
}
