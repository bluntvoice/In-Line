// Hosted debug build only. Observe the real renderer and native dialogs; never invoke product IPC.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { constants, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync,
  readFileSync, statSync, writeFileSync } from 'node:fs';
import { basename, join, resolve } from 'node:path';
import { createServer } from 'node:net';
import { once } from 'node:events';
import { setTimeout as sleep } from 'node:timers/promises';
import { preview } from 'vite';

const env = process.env;
assert.equal(env.GITHUB_REPOSITORY, 'bluntvoice/In-Line');
assert.equal(env.GITHUB_REF, 'refs/heads/codex/mcp-readonly-20261215');
assert.equal(env.GITHUB_EVENT_NAME, 'push');
assert.equal(env.GITHUB_ACTIONS, 'true');
assert.equal(env.RUNNER_ENVIRONMENT, 'github-hosted');
assert.equal(process.platform, 'win32');
assert.equal(env.GITHUB_SHA, execFileSync('git', ['rev-parse','HEAD'], {encoding:'utf8'}).trim());
const exe = resolve('src-tauri/target/debug/in-line.exe');
assert.equal(resolve(process.argv[2]).toLowerCase(), exe.toLowerCase());
const info = JSON.parse(execFileSync(exe, ['--build-info'], {timeout:10000})).data.build;
assert.equal(info.exactCommit, env.GITHUB_SHA);
const root = mkdtempSync(join(env.RUNNER_TEMP, 'inline-ro4-'));
const data = join(root, 'data'), backups = join(data, 'backups');
const receipt = join(data, 'last-desktop-backup.json');
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const record = (event, details) => console.log('RO4_UI '+JSON.stringify({event, ...details}));
let bytesLogged = 0;
function picture(name, bytes) {
  bytesLogged += bytes.length;
  assert.ok(bytesLogged < 4*1024*1024);
  record('picture', {name, bytes:bytes.length, sha:sha(bytes)});
  const chunks = bytes.toString('base64').match(/.{1,3000}/g);
  chunks.forEach((part,i) => console.log('RO4_IMG',name,i,part));
}
async function waitFor(label, read, timeout=14000) {
  for (const until=Date.now()+timeout; Date.now()<until; await sleep(200)) {
    const result = await read();
    if (result) return result;
    if (app.exitCode !== null) throw Error('app exited '+app.exitCode);
  }
  throw Error('timeout '+label);
}
const server = await preview({configFile:false, preview:{host:'127.0.0.1',port:1420,strictPort:true}});
// WebView2 may not publish DevToolsActivePort. Use an ephemeral loopback port
// and one fresh browser profile for the WebViews belonging to this product.
const socket=createServer().listen(0,'127.0.0.1');
await once(socket,'listening');
const port=socket.address().port;
await new Promise(ok=>socket.close(ok));
const app = spawn(exe, [], {stdio:'ignore', windowsHide:true, env:{...env,
  IN_LINE_MCP_TEST_DATA_ROOT:data, IN_LINE_MCP_TEST_SECURITY_ROOT:join(root,'security'),
  IN_LINE_MCP_TEST_CODEX_HOME:join(root,'codex'), WEBVIEW2_USER_DATA_FOLDER:join(root,'webviews'),
  WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port='+port+
    ' --remote-debugging-address=127.0.0.1 --force-renderer-accessibility'}});
const watchdog = setTimeout(() => { app.kill(); process.exit(2); }, 235000);
record('start',{pid:app.pid,info,dist:sha(readFileSync('dist/index.html'))});
function native(action, choice='') {
  const args = ['-NoProfile','-NonInteractive','-File','scripts/backup-native.ps1',String(app.pid),action];
  if (choice) args.push(choice);
  const file = join(root, action+'-'+choice+'.png');
  try {
    const out = execFileSync('pwsh',args,{encoding:'utf8',timeout:30000,windowsHide:true,
      env:{...env, RO4_OUTPUT:root}});
    const ui = JSON.parse(out);
    record('native',ui);
    assert.equal(ui.pid,app.pid);
    return ui;
  } finally {
    if (existsSync(file)) picture(action+'-'+(choice==='取消'?'cancel':'save')+'.png',readFileSync(file));
  }
}

let ws, sequence=0, prompt;
const pending = new Map();
async function connect() {
  let previous;
  const target = await waitFor('main renderer',async () => {
    const res=await fetch('http://127.0.0.1:'+port+'/json/list',{signal:AbortSignal.timeout(1500)}).catch(()=>null);
    if(!res?.ok) return;
    const pages=await res.json();
    const views=pages.filter(p=>p.type==='page' && /^http:\/\/(127\.0\.0\.1:1420|tauri\.localhost)\//.test(p.url));
    const routes=views.map(p=>new URL(p.url).hash).sort().join(',');
    if (previous!==routes) record('views',{routes,count:pages.length});
    previous=routes;
    return views.find(p=>new URL(p.url).hash==='#/main');
  },30000);
  const url = new URL(target.webSocketDebuggerUrl);
  assert.equal(Number(url.port),port);
  assert.ok(['localhost','127.0.0.1'].includes(url.hostname));
  url.hostname='127.0.0.1';
  ws = new WebSocket(url);
  await new Promise((ok,fail)=>{ ws.onopen=ok; ws.onerror=()=>fail(Error('CDP')); });
  ws.onmessage = ({data}) => {
    const msg = JSON.parse(data);
    if (msg.method==='Page.javascriptDialogOpening') prompt=msg.params;
    if (pending.has(msg.id)) pending.get(msg.id)(msg);
  };
  await send('Page.enable');
}
function send(method,params={}) {
  return new Promise((ok,fail)=>{
    const id=++sequence;
    const timeout=setTimeout(()=>fail(Error('CDP timeout '+method)),12000);
    pending.set(id,msg=>{
      pending.delete(id);
      clearTimeout(timeout);
      if(msg.error) fail(Error(msg.error.message)); else ok(msg.result);
    });
    ws.send(JSON.stringify({id,method,params}));
  });
}
async function dom(fn,arg) {
  const answer = await send('Runtime.evaluate',{expression:'('+fn+')('+JSON.stringify(arg)+')',returnByValue:true});
  assert.ok(!answer.exceptionDetails,'renderer read');
  return answer.result.value;
}
async function click(label) {
  const point = await waitFor(label,()=>dom(text=>{
    const button = [...document.querySelectorAll('button')].find(b=>b.innerText.trim()===text && !b.disabled);
    if (!button) return;
    button.scrollIntoView({block:'center',behavior:'instant'});
    const r=button.getBoundingClientRect(), x=r.x+r.width/2, y=r.y+r.height/2;
    if (button.contains(document.elementFromPoint(x,y))) return {x,y};
  },label));
  for (const type of ['mousePressed','mouseReleased'])
    await send('Input.dispatchMouseEvent',{type,...point,button:'left',clickCount:1});
}
async function capture(name) {
  const shot = await send('Page.captureScreenshot',{format:'png'});
  picture(name+'.png',Buffer.from(shot.data,'base64'));
}
function snapshot(label) {
  const files = readdirSync(backups,{recursive:true,withFileTypes:true}).filter(f=>f.isFile()).map(f=>{
    const path=join(f.parentPath,f.name), stat=statSync(path);
    return {name:f.name,folder:basename(f.parentPath),bytes:stat.size,mtime:stat.mtimeMs,sha:sha(readFileSync(path))};
  }).sort((a,b)=>a.name.localeCompare(b.name));
  const bytes=readFileSync(receipt);
  const result={files,receipt:sha(bytes),latest:JSON.parse(bytes).name};
  record('inventory',{label,...result});
  return result;
}
function size(n) {
  if (n<1024) return n+' B';
  if (n<1048576) return (n/1024).toFixed(1)+' KiB';
  return (n/1048576).toFixed(2)+' MiB';
}
async function usage(label, state, groups) {
  const db=state.files.filter(x=>x.name.endsWith('.db'));
  const view=await waitFor('capacity '+label,()=>dom(count=>{
    const panel=document.querySelector('.backup-usage');
    const rows=[...document.querySelectorAll('.backup-list article')];
    if (!panel || rows.length!==count) return;
    panel.scrollIntoView({block:'center',behavior:'instant'});
    const total=panel.querySelector('strong');
    return {total:total.title, display:total.innerText, latest:panel.querySelector('span').innerText,
      groups:[...panel.querySelectorAll('li')].map(li=>[li.innerText,li.title]),
      rows:rows.map(row=>[row.querySelector('strong').innerText,row.querySelector('span').innerText,
        row.querySelector('span').title])};
  },db.length));
  record('capacity',{label,...view});
  await capture(label);
  const total=state.files.reduce((sum,f)=>sum+f.bytes,0);
  assert.equal(view.total,total+' 字节');
  assert.equal(view.display,'目录合计 '+size(total));
  assert.ok(view.latest.startsWith('最近生成成功 · '+(state.latest.includes('-auto')?'自动':'手动')));
  assert.equal(view.groups.length,groups.length);
  for (const [source,pattern] of groups) {
    const files=state.files.filter(f=>pattern.test(f.name));
    const bytes=files.reduce((sum,f)=>sum+f.bytes,0);
    assert.ok(view.groups.some(([text,title])=>title===bytes+' 字节' &&
      text===source+' '+files.length+' 份 · '+size(bytes)),source);
    for (const f of files.filter(f=>f.name.endsWith('.db'))) {
      assert.ok(view.rows.some(([name,desc,title])=>name===f.name && desc.startsWith(source+' · ') &&
        desc.endsWith(' · '+size(f.bytes)) && title===f.bytes+' 字节'),f.name);
    }
  }
}

async function backup(action, choice, state) {
  if (action==='settings') await click('立即备份');
  const ui=native(action,choice);
  assert.ok(ui.body.includes('5 分钟内已于') && ui.body.includes('继续将另存一份，取消将保留现有备份'));
  assert.ok(ui.body.includes(state.latest.includes('-auto')?'一份自动备份':'一份手动备份'));
  assert.ok(ui.buttons.includes('取消') && ui.buttons.includes('继续备份'));
  assert.equal(ui.choice,choice);
  if (choice==='继续备份') await waitFor('new receipt',()=>sha(readFileSync(receipt))!==state.receipt);
  await sleep(900);
  const next=snapshot(action+'-'+choice);
  if (choice==='取消') assert.deepEqual(next,state);
  else {
    assert.equal(next.files.length,state.files.length+1);
    assert.match(next.latest,/-manual(-\d+)?\.db$/);
    assert.deepEqual(next.files.filter(f=>f.name!==next.latest),state.files);
    assert.ok(next.files.find(f=>f.name===next.latest).bytes>0);
  }
  return next;
}

async function run() {
  await waitFor('auto',()=>existsSync(receipt),40000);
  assert.ok(native('maximize').maximized);
  await connect();
  await click('软件设置');
  const confirm=await dom(()=>({kind:window.confirm.constructor.name,
    native:Function.prototype.toString.call(window.confirm).includes('[native code]'),
    plugin:Function.prototype.toString.call(window.confirm).includes('plugin:dialog|confirm')}));
  record('confirm',confirm);
  if (confirm.kind==='AsyncFunction' && confirm.plugin) {
    // A harmless question, with no business action connected to the answer.
    const probe=await send('Runtime.evaluate',{expression:`(async()=>{
      const answer=window.confirm('合成确认测试，不执行任何操作');
      const synchronousBranch=Boolean(answer);
      try { return {synchronousBranch,resolved:await answer}; }
      catch { return {synchronousBranch,rejected:true}; }
    })()`,awaitPromise:true,returnByValue:true});
    record('neutralProbe',probe.result.value);
  }
  let state=snapshot('auto');
  assert.equal(state.files.length,1);
  assert.match(state.latest,/-auto\.db$/);
  const groups=[['自动',/-auto\.db$/]];
  await usage('auto',state,groups);
  for (const entry of ['settings','tray']) {
    state=await backup(entry,'取消',state);
    state=await backup(entry,'继续备份',state);
    if (entry==='settings') groups.push(['手动',/-manual(-\d+)?\.db$/]);
    await usage(entry,state,groups);
  }
  const original=join(backups,state.latest);
  const copy=path=>copyFileSync(original,join(backups,path),constants.COPYFILE_EXCL);
  copy('InLine-backup-20261210-100000-before-restore.db');
  copy('来源不明.db');
  writeFileSync(join(backups,'pending.tmp'),Buffer.alloc(71),{flag:'wx'});
  mkdirSync(join(backups,'mcp-created'));
  await sleep(1100);
  for (let i=1;i<=5;i++) copy('mcp-created/manual-mcp-'+i+'.db');
  // CopyFile on Windows preserves last-write time. Only touch the new fixtures.
  const {utimesSync}=await import('node:fs');
  for (let i=1;i<=5;i++) {
    const now=new Date();
    utimesSync(join(backups,'mcp-created/manual-mcp-'+i+'.db'),now,now);
  }
  state=snapshot('mixed');
  groups.push(['恢复前保护',/-before-restore/],['来源未知',/^来源/],['历史 MCP',/^manual-mcp/],
    ['其他及临时文件',/\.tmp$/]);
  await usage('mixed',state,groups);
  if (!confirm.native || confirm.kind!=='Function') {
    record('cleanupBlocked',{reason:'synchronous call site requires native boolean confirm',clicked:false});
    throw Error('unsafe confirmation contract');
  }
  await click('仅保留最近 5 个');
  await waitFor('cleanup dialog',()=>prompt);
  record('cleanup',{type:prompt.type,message:prompt.message,accept:false});
  assert.equal(prompt.type,'confirm');
  await send('Page.handleJavaScriptDialog',{accept:false});
  await waitFor('cancel complete',()=>dom(()=>[...document.querySelectorAll('.backup-toolbar button')]
    .some(b=>!b.disabled && b.innerText.trim()==='仅保留最近 5 个')));
  await sleep(2800);
  assert.deepEqual(snapshot('cancel-cleanup'),state);
  for (const line of ['警告：全部 5 份普通备份都将被删除！','不含联系人智能关联的私有学习数据',
    '将保留 5 份：历史 MCP 5 份','预计删除 5 份：','手动 2 份','自动 1 份','恢复前保护 1 份','来源未知 1 份'])
    assert.ok(prompt.message.includes(line),line);
}
try {
  await run();
  record('pass',{pid:app.pid});
} catch (error) {
  record('failure',{message:error.message.slice(0,260),at:error.stack.split('\n').find(s=>s.includes('backup-native.mjs:'))});
  if (ws?.readyState===1 && !prompt) await capture('failure').catch(()=>{});
  process.exitCode=1;
} finally {
  ws?.close();
  if (app.exitCode===null) {
    try {
      native('exit');
      for (let i=0;i<50 && app.exitCode===null;i++) await sleep(200);
      assert.equal(app.exitCode,0);
      record('exit',{code:app.exitCode});
    } catch {
      record('abnormalExit',{code:app.exitCode});
      if (app.exitCode===null) app.kill();
      process.exitCode=1;
    }
  }
  await server.close();
  clearTimeout(watchdog);
}
