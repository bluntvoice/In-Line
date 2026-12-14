import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join, basename } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';

assert.equal(process.platform, 'win32');
assert.equal(process.env.GITHUB_ACTIONS, 'true');
assert.equal(process.env.RUNNER_ENVIRONMENT, 'github-hosted');
assert.equal(process.env.GITHUB_REPOSITORY, 'bluntvoice/In-Line');
assert.equal(process.env.GITHUB_REF, 'refs/heads/diagnostics/v050-f5-r1-phase6-20261214');
const evidence = join(process.env.GITHUB_WORKSPACE, 'final-evidence');
const proof = JSON.parse(readFileSync(join(evidence, 'provenance.json'), 'utf8'));
const scenario = process.env.HISTORY;
assert.equal(proof.driver, process.env.GITHUB_SHA);
assert.equal(proof.scenario, scenario);
assert.equal(proof.runner, 'github-hosted');
assert.equal(proof.candidate, '73bbc2c3eca0b6dc1b31fa2e06055226a8add361');
const hash = value => createHash('sha256').update(value).digest('hex').toUpperCase();
const hashFile = file => hash(readFileSync(file));
assert.equal(hashFile(proof.installer), proof.digest);
if (proof.history) assert.equal(hashFile(proof.history.path), proof.history.hash);

const home = join(process.env.APPDATA, 'in-line');
const database = join(home, 'inline.db');
const source = join(process.env.RUNNER_TEMP, 'inline-phase2-restore-origin.db');
const install = join(process.env.RUNNER_TEMP, 'inline-phase2-installed');
const program = join(install, 'in-line.exe');
const debugPort = 39475;
const webview = 'http://127.0.0.1:' + debugPort;
const profile = join(process.env.RUNNER_TEMP, 'inline-phase2-webview');
const title = '核对合同补正材料';
const otherTitle = '复核授权委托书';
const taskId = 87101;
const oldPeriod = '2026-12-01T09:00:00+08:00';
const noticeKey = 'in-line-timeline-upgrade-notice-r1';
const strings = {
  work: '已记录本轮处理，事项进入暂缓队列',
  exit: '退出 2026-12-01 队列：04（本轮已处理）',
  arrival: '重新加入 2026-12-01 队列：04',
  voided: '2026-11-25-08 已作废，永久不回收（重新加入今日队列）',
  note: '收到补正材料，已安排复核',
};
const state = { scenario, candidate: proof.candidate, driver: proof.driver, image: process.env.ImageVersion, checks: [] };
const statePath = join(evidence, 'results.json');
function saveState() {
  writeFileSync(statePath, JSON.stringify(state, null, 2));
}
function passed(name, details) {
  state.checks.push({ name, details });
  saveState();
}
function powershell(script) {
  return execFileSync('pwsh', ['-NoLogo', '-NoProfile', '-Command', script], { encoding: 'utf8', timeout: 20000 });
}
function installProduct(file, label) {
  const result = spawnSync(file, ['/S', '/D=' + install], { windowsHide: true, timeout: 120000, encoding: 'utf8' });
  assert.ifError(result.error);
  assert.equal(result.status, 0, label + ' NSIS status');
  assert(existsSync(program), 'actual installed GUI is present');
  passed(label + ' NSIS', { hash: hashFile(file), exitCode: result.status });
}

async function waitFor(read, label, duration = 35000) {
  const end = Date.now() + duration;
  let last;
  while (Date.now() < end) {
    try {
      const value = await read();
      if (value) return value;
    } catch (error) {
      last = error;
    }
    await sleep(300);
  }
  throw new Error(label, { cause: last });
}

let child, page;
async function openApp(label) {
  const environment = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
    !/TOKEN|SECRET|PASSWORD|CREDENTIAL|^IN_LINE_MCP_/i.test(key)));
  child = spawn(program, [], {
    cwd: install,
    env: {
      ...environment,
      WEBVIEW2_USER_DATA_FOLDER: profile,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=' + debugPort,
    },
    stdio: 'ignore',
  });
  let target;
  try {
    target = await waitFor(async () => {
      assert.equal(child.exitCode, null);
      const response = await fetch(webview + '/json/list', { signal: AbortSignal.timeout(2500) });
      const targets = await response.json();
      state.webviewTargets = targets.map(item => ({ type: item.type, title: item.title, url: item.url }));
      return targets.find(item => item.type === 'page' && item.url.includes('tauri.localhost') &&
        /#\/main(?:$|[/?])/.test(item.url));
    }, 'No native main WebView target', 48000);
  } catch (error) {
    saveLaunchEvidence(label);
    throw error;
  }
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.addEventListener('open', resolve, { once: true });
    socket.addEventListener('error', reject, { once: true });
  });
  let sequence = 0;
  const pending = new Map();
  socket.addEventListener('message', event => {
    const message = JSON.parse(event.data);
    const complete = pending.get(message.id);
    if (complete) {
      pending.delete(message.id);
      complete(message);
    }
  });
  const cdp = (method, params = {}) => new Promise((resolve, reject) => {
    const id = ++sequence;
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(new Error(method + ' timed out'));
    }, 9000);
    pending.set(id, message => {
      clearTimeout(timer);
      if (message.error) reject(new Error(JSON.stringify(message.error)));
      else resolve(message.result);
    });
    socket.send(JSON.stringify({ id, method, params }));
  });
  const evaluate = async expression => {
    const result = await cdp('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
    if (result.exceptionDetails) throw new Error(JSON.stringify(result.exceptionDetails));
    return result.result.value;
  };
  page = {
    cdp, evaluate, socket,
    invoke: (name, args = {}) => evaluate('window.__TAURI_INTERNALS__.invoke(' + JSON.stringify(name) + ',' + JSON.stringify(args) + ')'),
  };
  await waitFor(() => page.evaluate('Boolean(document.querySelector(".task-table"))'), label + ' GUI did not render a task table');
  const size = await page.evaluate('({width:innerWidth,height:innerHeight,scale:devicePixelRatio,screenWidth:screen.availWidth,screenHeight:screen.availHeight})');
  try {
    const window = await cdp('Browser.getWindowForTarget');
    await cdp('Browser.setWindowBounds', { windowId: window.windowId, bounds: { windowState: 'maximized' } });
  } catch (error) {
    state.windowMaximize = String(error);
    const adapter = [
      '$ErrorActionPreference="Stop"',
      "Add-Type -MemberDefinition '[DllImport(\"user32.dll\")] public static extern bool ShowWindowAsync(System.IntPtr handle,int flags);' -Name P2Window -Namespace Acceptance",
      '$p=Get-Process -Id ' + child.pid,
      'if($p.MainWindowHandle){[void][Acceptance.P2Window]::ShowWindowAsync($p.MainWindowHandle,3)}',
    ].join('\n');
    powershell(adapter);
  }
  passed(label + ' native GUI', { pid: child.pid, url: target.url, viewport: size });
}

function saveLaunchEvidence(label) {
  const script = [
    '$ErrorActionPreference="Stop"',
    '$appId=' + child.pid,
    '$process=Get-Process -Id $appId -ErrorAction SilentlyContinue',
    '$browser=@(Get-CimInstance Win32_Process -Filter "Name = \'msedgewebview2.exe\'" | Where-Object { $_.ParentProcessId -eq $appId })',
    '$listeners=@(Get-NetTCPConnection -ErrorAction SilentlyContinue | Where-Object { $_.LocalPort -eq ' + debugPort + ' })',
    '$diagnostic=@{appId=$appId;mainWindow=[string]$process.MainWindowHandle;title=$process.MainWindowTitle;browser=@($browser | ForEach-Object { @{id=$_.ProcessId;hasDebugPort=$_.CommandLine.Contains("--remote-debugging-port=");hasCustomProfile=$_.CommandLine.Contains("inline-phase2-webview")} });listeners=@($listeners | Select-Object LocalAddress,LocalPort,State)}',
    '$diagnostic | ConvertTo-Json -Depth 7 -Compress',
  ].join('\n');
  try {
    state.launchFailure = {
      label, hasDatabase: existsSync(database), hasProfile: existsSync(profile),
      exitCode: child.exitCode, windows: JSON.parse(powershell(script)),
    };
  } catch (error) {
    state.launchEvidenceError = String(error);
  }
}

async function closeApp() {
  if (!child) return;
  page?.socket.close();
  await sleep(1000);
  if (child.exitCode === null && child.signalCode === null) {
    const closed = new Promise(resolve => child.once('exit', resolve));
    child.kill();
    await Promise.race([closed, sleep(9000).then(() => { throw new Error('Isolated GUI did not stop'); })]);
  }
  page = child = null;
  await waitFor(async () => {
    try {
      await fetch(webview + '/json/list', { signal: AbortSignal.timeout(500) });
      return false;
    } catch {
      return true;
    }
  }, 'Isolated WebView processes did not exit', 12000);
}

function sqlite(readOnly, action, path = database) {
  const db = new DatabaseSync(path, { readOnly });
  try {
    db.exec('PRAGMA busy_timeout=6000; PRAGMA foreign_keys=ON');
    return action(db);
  } finally {
    db.close();
  }
}
function snapshot(path = database) {
  return sqlite(true, db => {
    const integrity = db.prepare('PRAGMA integrity_check').get().integrity_check;
    const schema = db.prepare('SELECT MAX(version) version FROM schema_meta').get().version;
    const columns = db.prepare("SELECT name FROM pragma_table_info('task_logs')").all().map(row => row.name);
    const rows = db.prepare('SELECT id,task_id,log_type,content,created_at,' +
      (columns.includes('operation_id') ? 'operation_id' : 'NULL AS operation_id') +
      ' FROM task_logs ORDER BY id').all();
    const tasks = db.prepare('SELECT id,permanent_number,daily_sequence,ticket_date,status,title FROM tasks ORDER BY id').all();
    const queue = db.prepare('SELECT id,task_id,queue_date,daily_sequence,closed_at FROM task_queue_entries ORDER BY id').all();
    const work = db.prepare('SELECT id,task_id,result_status,handled_at,voided_at,source FROM task_work_events ORDER BY id').all();
    assert.equal(integrity, 'ok');
    assert.deepEqual(db.prepare('PRAGMA foreign_key_check').all(), []);
    return { schema, rows, tasks, work, queue, logHash: hash(JSON.stringify(rows)), integrity };
  }, path);
}

function seedHistory(path = database, format = scenario) {
  sqlite(false, db => {
    const tagColumn = format !== 'v8';
    const insertTask = db.prepare(
      'INSERT INTO tasks (id,permanent_number,daily_sequence,ticket_date,department,contact,task_type,title,details,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)');
    const insertQueue = db.prepare(
      'INSERT INTO task_queue_entries (task_id,queue_date,daily_sequence,enqueued_at,created_at,updated_at) VALUES (?,?,?,?,?,?)');
    const insertWork = db.prepare(
      'INSERT INTO task_work_events (task_id,result_status,handled_at,task_type_snapshot,source,note,created_at,updated_at,voided_at) VALUES (?,?,?,?,?,?,?,?,?)');
    const insertLog = db.prepare(tagColumn
      ? 'INSERT INTO task_logs(task_id,log_type,content,created_at,operation_id) VALUES(?,?,?,?,?)'
      : 'INSERT INTO task_logs(task_id,log_type,content,created_at) VALUES(?,?,?,?)');
    const log = (kind, content, operation = null, id = taskId) => {
      const args = [id, kind, content, oldPeriod];
      if (tagColumn) args.push(operation);
      insertLog.run(...args);
    };
    db.exec('BEGIN IMMEDIATE');
    insertTask.run(taskId, '20261201-04', 4, '2026-12-01', '综合业务部', '孙同事', '合同审查', title, '跟进材料，核实版本。', oldPeriod, oldPeriod);
    insertTask.run(taskId + 1, '20261201-05', 5, '2026-12-01', '诉讼业务部', '王同事', '证据复核', otherTitle, '检查复印件。', oldPeriod, oldPeriod);
    insertQueue.run(taskId, '2026-12-01', 4, oldPeriod, oldPeriod, oldPeriod);
    insertQueue.run(taskId + 1, '2026-12-01', 5, oldPeriod, oldPeriod, oldPeriod);
    insertWork.run(taskId, 'processed', oldPeriod, '合同审查', 'manual', '已核对协议草案', oldPeriod, oldPeriod, null);
    insertWork.run(taskId + 1, 'processed', oldPeriod, '证据复核', 'manual', '误录办理，已作废', oldPeriod, oldPeriod, oldPeriod);
    log('note', '委托书已归档', null, taskId + 1);
    if (format !== 'v16') {
      log('work', strings.work);
      log('queue', strings.exit);
      log('queue', strings.arrival);
      log('queue_number_voided', strings.voided);
    }
    if (tagColumn) {
      const v1 = 'timeline:v1:1234567890abcdef1234567890abcdef:87101:';
      const v2 = 'timeline:v2:2234567890abcdef1234567890abcdef:87101';
      const v2requeue = 'timeline:v2:3234567890abcdef1234567890abcdef:87101';
      log(v1 + 'queue', strings.exit);
      log(v1 + 'work', strings.work);
      log('queue', strings.exit, v2);
      log('work', strings.work, v2);
      log('queue_number_voided', strings.voided, v2requeue);
      log('queue', strings.arrival, v2requeue);
      if (format === 'v15') log('timeline:v1:bad:queue', '旧标识残缺，保留退出记录');
    }
    log('note', strings.note);
    db.exec('COMMIT');
  }, path);
}

const hasNotice = () => page.evaluate('Boolean(document.querySelector(".timeline-upgrade-notice[open]"))');
const preference = () => page.evaluate('localStorage.getItem(' + JSON.stringify(noticeKey) + ')');
const logText = () => page.evaluate('Array.from(document.querySelectorAll(".timeline-entry > p"), p => p.textContent)');
async function capture(label) {
  state.lastPage = await page.evaluate('document.body.innerText');
  const result = await page.cdp('Page.captureScreenshot', { format: 'png' });
  writeFileSync(join(evidence, label + '.png'), Buffer.from(result.data, 'base64'));
}
async function openTask(name, text) {
  await waitFor(() => page.evaluate('(name => {const row = [...document.querySelectorAll(".task-table tbody tr")].find(row => row.innerText.includes(name)); row?.click(); return Boolean(row);})(' +
    JSON.stringify(name) + ')'), 'Task was not visible: ' + name);
  await waitFor(async () => (await logText()).includes(text), 'Timeline did not show: ' + text);
}
function stats() {
  return page.invoke('get_statistics', { start: '2026-11-25', end: '2026-12-31', timezoneOffsetMinutes: -480 });
}

async function verifyScopedCli() {
  const receipt = await page.invoke('mcp_prepare_onboarding', {
    args: {
      client: 'powershell-cli', permissions: { regularRead: true, fullRead: false, write: false },
      scope: { departments: ['综合业务部'], taskTypes: null },
    },
  });
  const cli = (args, expected = 'ok') => {
    const result = spawnSync(join(install, 'in-line-cli.exe'), [...args, '--format', 'json'], {
      encoding: 'utf8', timeout: 25000, windowsHide: true,
    });
    assert(!result.error, 'Installed CLI execution failure');
    const envelope = JSON.parse(result.stdout);
    if (expected === 'ok') {
      assert.equal(envelope.status, 'ok', 'CLI failed: ' + (envelope.error?.code ?? 'unknown'));
      assert.equal(result.status, 0);
      return envelope.data;
    }
    assert.notEqual(result.status, 0);
    assert.equal(envelope.error?.code, expected);
    return null;
  };
  try {
    assert.match(receipt.packageId, /^[a-f0-9]{64}$/);
    const imported = cli(['client', 'import', '--package', receipt.packageId]);
    const use = ['--profile', imported.profileName];
    assert.equal(imported.cliConnectionVerified, true);
    const history = cli(['task', 'history', String(taskId), ...use]);
    assert(history.items.some(item => item.kind === 'queue' || item.kind === 'work'));
    const serialized = JSON.stringify(history);
    assert(!serialized.includes('operationId') && !serialized.includes(strings.note));
    cli(['task', 'history', String(taskId + 1), ...use], 'not_found');
    passed('Installed CLI scoped history and original protocol redaction', {
      count: history.items.length, kinds: [...new Set(history.items.map(item => item.kind))],
      redactedFields: history.redactedFields, outsideScope: 'not_found',
    });
  } finally {
    await page.invoke('mcp_revoke_client', { id: receipt.clientId });
  }
}

const fixtureAction = process.argv[2];
if (fixtureAction) {
  assert(['seed-history', 'snapshot'].includes(fixtureAction));
  if (fixtureAction === 'seed-history') {
    assert(proof.history);
    assert.equal(snapshot().schema, Number(scenario.slice(1)));
    seedHistory();
  }
  console.log(JSON.stringify(snapshot()));
  process.exit(0);
}

assert(!existsSync(home) && !existsSync(install) && !existsSync(join(process.env.USERPROFILE, '.in-line')));
assert.equal(powershell(
  '[Environment]::UserInteractive -and (Get-Process -Id $PID).SessionId -gt 0 -and !(Get-Process -Name in-line,in-line-mcp,in-line-cli -ErrorAction SilentlyContinue)'
).trim(), 'True');

try {
  if (proof.history) {
    installProduct(proof.history.path, 'original ' + scenario);
    await openApp('original');
    await closeApp();
    seedHistory();
    state.before = snapshot();
    assert.equal(state.before.schema, Number(scenario.slice(1)));
    passed('Original schema and fixture', state.before.logHash);
  }
  installProduct(proof.installer, 'candidate');
  for (const record of proof.payload.records) {
    assert.equal(hashFile(join(install, record.name + '.exe')), record.sha256.toUpperCase());
  }
  passed('Installed GUI, CLI and MCP all match the verified artifact');
  await openApp('candidate initial');
  if (scenario === 'v8' || scenario === 'v15') {
    await waitFor(hasNotice, 'Upgrade notice did not open for unlinked historical records');
    assert.match(await page.evaluate('document.querySelector(".timeline-upgrade-notice").innerText'), /部分历史记录因采用旧版记录规则/);
    await capture('01-first-upgrade-notice');
    await page.evaluate('document.querySelector(".timeline-upgrade-notice button").click()');
    await waitFor(async () => (await preference()) === 'acknowledged' && !(await hasNotice()), 'The notice was not persisted');
  } else {
    await waitFor(async () => (await preference()) === 'unneeded', 'Clean or fully associated library did not initialize the preference');
    assert.equal(await hasNotice(), false);
    await capture('01-no-upgrade-notice');
  }
  passed('Upgrade notice eligibility and persistent preference', await preference());
  if (proof.history) {
    const beforeStats = await stats();
    await openTask(title, strings.note);
    state.visibleHistory = await logText();
    if (scenario === 'v8') {
      assert.deepEqual(state.visibleHistory, [strings.note, strings.voided, strings.arrival, strings.exit, strings.work]);
    } else {
      assert.equal(state.visibleHistory.filter(text => text === strings.work).length, scenario === 'v15' ? 3 : 2);
      assert.equal(state.visibleHistory.filter(text => text === strings.exit).length, scenario === 'v15' ? 1 : 0);
      assert.equal(state.visibleHistory.filter(text => text === strings.voided).length, scenario === 'v15' ? 2 : 1);
      assert.equal(state.visibleHistory.filter(text => text === strings.arrival).length, scenario === 'v15' ? 2 : 1);
      assert.equal(state.visibleHistory.includes('旧标识残缺，保留退出记录'), scenario === 'v15');
    }
    await page.evaluate('document.querySelector(".timeline").scrollIntoView({block:"start"})');
    await capture('02-actual-timeline');
    await openTask(otherTitle, '委托书已归档');
    assert.deepEqual(await logText(), ['委托书已归档']);
    await openTask(title, strings.note);
    assert.deepEqual(await logText(), state.visibleHistory);
    assert.equal(await hasNotice(), false);
    const afterStats = await stats();
    assert.deepEqual(afterStats, beforeStats);
    state.statisticsProjection = beforeStats;
    state.after = snapshot();
    assert.equal(state.after.schema, 16);
    for (const key of ['logHash', 'tasks', 'queue', 'work']) assert.deepEqual(state.after[key], state.before[key]);
    passed('Historical GUI row order, parallel events, source database and statistics stayed consistent', state.after.logHash);
    if (scenario === 'v16') await verifyScopedCli();

    const notes = '补正材料复核完毕，待签发';
    await page.evaluate('(value => {const input = document.querySelector(".log-compose input"); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,"value").set.call(input,value); input.dispatchEvent(new Event("input",{bubbles:true}));})(' + JSON.stringify(notes) + ')');
    await page.evaluate('document.querySelector(".log-compose button").click()');
    await waitFor(async () => (await logText()).includes(notes), 'GUI note did not persist');
    const storedNote = snapshot().rows.find(log => log.content === notes);
    assert.equal(storedNote.operation_id, null);
    const revised = '补正材料复核完毕，交送签发';
    await page.evaluate('(value => [...document.querySelectorAll(".timeline-entry")].find(row => row.querySelector("p")?.textContent === value).querySelector("[title=编辑]").click())(' + JSON.stringify(notes) + ')');
    await page.evaluate('(value => {const input = document.querySelector(".log-edit"); Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype,"value").set.call(input,value); input.dispatchEvent(new Event("input",{bubbles:true}));})(' + JSON.stringify(revised) + ')');
    await page.evaluate('document.querySelector(".timeline-entry [title=保存]").click()');
    await waitFor(async () => (await logText()).includes(revised), 'GUI note edit did not persist');
    assert.deepEqual({ ...snapshot().rows.find(log => log.id === storedNote.id) }, { ...storedNote, content: revised });

    const oldWorkCount = (await logText()).filter(text => text === strings.work).length;
    await page.invoke('process_round', { id: taskId });
    await page.invoke('enqueue_task', { input: { id: taskId, inheritDeadline: false, reason: '完成补正后重新排队' } });
    await page.invoke('process_round', { id: taskId });
    const rawWork = snapshot().rows.filter(log => log.task_id === taskId && log.log_type === 'work');
    const lastTwo = rawWork.slice(-2);
    assert.equal(lastTwo.length, 2);
    assert.notEqual(lastTwo[0].operation_id, lastTwo[1].operation_id);
    assert(lastTwo.every(log => log.operation_id?.startsWith('timeline:v2:')));
    for (const item of lastTwo) {
      assert(snapshot().rows.some(log => log.operation_id === item.operation_id && log.log_type === 'queue'));
    }
    await page.evaluate('[...document.querySelectorAll("nav button")].find(button => button.innerText.includes("暂缓")).click()');
    await openTask(title, revised);
    await waitFor(async () => (await logText()).filter(text => text === strings.work).length === oldWorkCount + 2, 'Separate new processing rounds did not render');
    const backup = await page.invoke('create_backup');
    const saved = snapshot(backup.path);
    assert.equal(saved.logHash, snapshot().logHash);
    const firstRestore = await page.invoke('restore_backup', { path: backup.path });
    const secondRestore = await page.invoke('restore_backup', { path: backup.path });
    assert.equal(firstRestore.addedTasks + secondRestore.addedTasks, 0);
    assert.equal(snapshot().logHash, saved.logHash);
    passed('Two genuine Windows product processing rounds, edited timeline and repeated restore', {
      noteId: storedNote.id, newWork: lastTwo, backup: basename(backup.path), firstRestore, secondRestore,
    });
  } else {
    const created = await page.invoke('save_task', {
      task: {
        id: null, title: '核对履约通知', taskType: '合同审查', department: '综合业务部',
        contact: '陈同事', details: '复核通知正文', status: 'pending', priority: 'normal',
        workload: 'standard', isUrgent: false, requestedDeadline: null, requestedDeadlineLabel: null,
      },
    });
    assert.equal(created.title, '核对履约通知');
    assert.equal(await hasNotice(), false);
    execFileSync(process.execPath, ['scripts/f5-native-fixture.mjs', 'seed-v8', source, '8'], { timeout: 12000 });
    sqlite(false, db => {
      db.prepare("UPDATE tasks SET title='历史保全确认' WHERE id=?").run(taskId);
      const add = db.prepare('INSERT INTO task_logs(task_id,log_type,content,created_at) VALUES(?,?,?,?)');
      add.run(taskId, 'queue', strings.exit, oldPeriod);
      add.run(taskId, 'work', strings.work, oldPeriod);
    }, source);
    const original = snapshot(source);
    const restore = await page.invoke('restore_backup', { path: source });
    assert.equal(restore.addedTasks, 1);
    const again = await page.invoke('restore_backup', { path: source });
    assert.equal(again.addedTasks, 0);
    assert.deepEqual(snapshot(source), original);
    assert.equal(await hasNotice(), false);
    assert.equal(await preference(), 'unneeded');
    passed('New profile imported the same historical database twice and kept the original source', { restore, again });
  }
  await closeApp();
  await openApp('candidate restarted');
  assert.equal(await hasNotice(), false);
  assert.equal(await preference(), scenario === 'v8' || scenario === 'v15' ? 'acknowledged' : 'unneeded');
  await closeApp();
  installProduct(proof.installer, 'candidate same-package cover');
  await openApp('candidate after same-package cover');
  assert.equal(await hasNotice(), false);
  assert.equal(await preference(), scenario === 'v8' || scenario === 'v15' ? 'acknowledged' : 'unneeded');
  await capture('03-after-restart-and-cover');
  passed('Restart and real same-package reinstall preserved the notice decision');
} catch (error) {
  state.failure = {
    message: String(error), stack: error.stack, cause: String(error.cause ?? ''),
    diagnosticCode: error.cause?.cause?.code,
  };
  if (page) {
    try { await capture('failure'); } catch { /* retain the primary failure */ }
  }
  throw error;
} finally {
  saveState();
  await closeApp();
}
