import assert from 'node:assert/strict';
import { appendFileSync, writeFileSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';

const [mode, path, samplePath] = process.argv.slice(2);
const title = '原生合成写事务 0422';
const db = new DatabaseSync(path, { readOnly: mode === 'verify' });
try {
  assert.equal(db.prepare('SELECT version FROM schema_meta').get().version, 16);
  if (mode === 'prepare') {
    db.exec("PRAGMA busy_timeout=5000; CREATE TABLE r1_native_gui_evidence (task_id INTEGER PRIMARY KEY, checksum INTEGER NOT NULL)");
    db.exec("CREATE TRIGGER r1_native_gui_write AFTER UPDATE OF title ON tasks " +
      "WHEN NEW.id=87101 AND NEW.title='原生合成写事务 0422' AND OLD.title<>NEW.title BEGIN " +
      "INSERT INTO r1_native_gui_evidence(task_id, checksum) SELECT NEW.id," +
      "(WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<350000) " +
      "SELECT sum(unicode(hex(randomblob(4096)))) FROM n); END");
  } else if (mode === 'observe') {
    const wait = new Int32Array(new SharedArrayBuffer(4));
    db.exec('PRAGMA busy_timeout=0');
    writeFileSync(samplePath + '.ready', String(Date.now()), { flag: 'wx' });
    let sawBusy = false;
    const until = Date.now() + 20000;
    while (Date.now() < until) {
      const sampleAt = Date.now();
      try {
        db.exec('BEGIN IMMEDIATE; ROLLBACK');
        if (sawBusy) {
          appendFileSync(samplePath, JSON.stringify({ t: sampleAt, busy: false }) + '\n');
          break;
        }
      } catch (error) {
        if (error.errcode !== 5) throw error;
        sawBusy = true;
        appendFileSync(samplePath, JSON.stringify({ t: sampleAt, busy: true }) + '\n');
      }
      Atomics.wait(wait, 0, 0, 20);
    }
    assert.ok(sawBusy, 'GUI did not hold the database writer lock');
  } else {
    assert.equal(mode, 'verify');
    assert.equal(db.prepare('SELECT title FROM tasks WHERE id=87101').get().title, title);
    assert.ok(db.prepare('SELECT checksum FROM r1_native_gui_evidence WHERE task_id=87101').get().checksum > 0);
    assert.equal(db.prepare('PRAGMA integrity_check').get().integrity_check, 'ok');
  }
} finally {
  db.close();
}
