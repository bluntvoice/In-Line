import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createInterface } from 'node:readline';
import { DatabaseSync } from 'node:sqlite';

const db = new DatabaseSync(process.argv[3], { readOnly: process.argv[2] === 'verify' });
if (process.argv[2] === 'verify') {
  try {
    const task = db.prepare('SELECT count(*) AS count FROM tasks WHERE title=? AND department=?')
      .get('安装等待中的合成事项', '海运业务部');
    assert.equal(task.count, 1);
    assert.equal(db.prepare('PRAGMA integrity_check').get().integrity_check, 'ok');
    console.log(JSON.stringify({committedItems: task.count, integrity: 'ok'}));
  } finally {
    db.close();
  }
} else {
  db.exec('PRAGMA busy_timeout=5000; BEGIN IMMEDIATE');
  const input = createInterface({ input: process.stdin });
  const closed = once(input, 'close');
  const timer = setTimeout(() => input.close(), 8000);
  process.stdout.write('busy\n');
  try {
    await closed;
    db.exec('ROLLBACK');
  } finally {
    clearTimeout(timer);
    input.close();
    db.close();
  }
}
