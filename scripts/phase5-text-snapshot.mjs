import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";

assert.equal(process.platform, "win32");
assert.equal(process.env.GITHUB_ACTIONS, "true");
assert.equal(process.env.RUNNER_ENVIRONMENT, "github-hosted");
assert.equal(process.env.GITHUB_REPOSITORY, "bluntvoice/In-Line");
assert.equal(process.env.GITHUB_REF, "refs/heads/diagnostics/v050-f5-r1-phase5-protocol-20261211");
const proof = JSON.parse(readFileSync(join(process.env.GITHUB_WORKSPACE, "phase5-evidence", "provenance.json"), "utf8"));
assert.equal(proof.candidate, "c88aeecd9d198f409de7a8ca4f77568e847aab62");
assert.equal(proof.driver, process.env.GITHUB_SHA);
const [title] = process.argv.slice(2);
assert(title && title.length <= 40);
const db = new DatabaseSync(join(process.env.APPDATA, "in-line", "inline.db"), { readOnly: true });
try {
  db.exec("PRAGMA busy_timeout=6000; PRAGMA foreign_keys=ON");
  assert.equal(db.prepare("SELECT MAX(version) AS version FROM schema_meta").get().version, 16);
  const task = db.prepare("SELECT id, title, details, status, updated_at FROM tasks WHERE title=?").get(title);
  console.log(JSON.stringify({
    task: task ?? null,
    notes: task ? db.prepare("SELECT id, content, created_at FROM task_logs WHERE task_id=? AND log_type='note' ORDER BY id").all(task.id) : [],
    work: task ? db.prepare("SELECT id, note, source, voided_at FROM task_work_events WHERE task_id=? ORDER BY id").all(task.id) : [],
  }));
} finally {
  db.close();
}
