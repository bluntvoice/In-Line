// Hosted debug build only. Observe the real renderer and native dialogs; never invoke product IPC.
import assert from 'node:assert/strict';
import { execFile, execFileSync, spawn } from 'node:child_process';
import { promisify } from 'node:util';
import { createHash, randomUUID } from 'node:crypto';
import { constants, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync,
  readFileSync, statSync, writeFileSync } from 'node:fs';
import { basename, join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { preview } from 'vite';
import { confirmEntries, driverSource } from './confirm-entries-native.mjs';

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
  if (bytesLogged+bytes.length>=4*1024*1024 && /^(batch|detail|plan|import|failure)\.png$/.test(name)) {
    record('pictureOverBudget',{name,bytes:bytes.length,sha:sha(bytes)});
    return;
  }
  bytesLogged += bytes.length;
  assert.ok(bytesLogged < 4*1024*1024);
  record('picture', {name, bytes:bytes.length, sha:sha(bytes)});
  const chunks = bytes.toString('base64').match(/.{1,3000}/g);
  chunks.forEach((part,i) => console.log('RO4_IMG',name,i,part));
}
async function waitFor(label, read, timeout=14000) {
  for (const until=Date.now()+timeout; Date.now()<until; await sleep(200)) {
    assert.ok(Date.now()<deadline,'native scenario time budget');
    const result = await read();
    if (result) return result;
    if (app.exitCode !== null) throw Error('app exited '+app.exitCode);
  }
  throw Error('timeout '+label);
}
// The test preview adds one script in memory. Leave dist and the app bundle untouched.
// No DevTools port, eval, IPC calls, dialog overrides or application state hooks.
function observe(endpoint,makeDriver) {
  if (location.hash!=='#/main') return;
  const driver=makeDriver();
  const kind=window.confirm.constructor.name;
  const source=Function.prototype.toString.call(window.confirm);
  const confirm={kind,native:source.includes('[native code]'),plugin:source.includes('plugin:dialog|confirm')};
  let ack=0;
  async function tick() {
    const panel=document.querySelector('.backup-usage');
    const rows=[...document.querySelectorAll('.backup-list article')];
    const total=panel?.querySelector('strong');
    const capacity=panel && {total:total.title, display:total.innerText, latest:panel.querySelector('span').innerText,
      groups:[...panel.querySelectorAll('li')].map(li=>[li.innerText,li.title]),
      rows:rows.map(row=>[row.querySelector('strong').innerText,row.querySelector('span').innerText,
        row.querySelector('span').title])};
    const modal=document.querySelector('dialog.action-confirm[open]');
    const accept=modal?.querySelector('button.primary');
    const rect=accept?.getBoundingClientRect();
    const x=rect?.x+rect?.width/2, y=rect?.y+rect?.height/2;
    const center=accept?.innerText.trim()==='确认删除' && accept.contains(document.elementFromPoint(x,y))
      ? {x:x/innerWidth,y:y/innerHeight} : null;
    const prompt=modal && {message:modal.querySelector('p').innerText,focus:document.activeElement.innerText.trim(),center,
      actions:[...modal.querySelectorAll('button')].map(b=>b.innerText.trim())};
    const allowed=modal?['取消']:['软件设置','立即备份','仅保留最近 5 个'];
    const buttons=[...(modal??document).querySelectorAll('button')].filter(b=>!b.disabled && allowed.includes(b.innerText.trim()));
    const reply=await fetch(endpoint,{method:'POST',body:JSON.stringify({ack,confirm,prompt,capacity,entry:driver.read(),
      buttons:buttons.map(b=>b.innerText.trim())})});
    const command=await reply.json();
    const {id,label,probe,next}=command;
    if(id>ack) {
      const button=buttons.find(b=>b.innerText.trim()===label);
      const element=label==='capacity'?panel:button??driver.target(command);
      if(element && !element.matches(':disabled')) {
        element.scrollIntoView({block:'center',behavior:'instant'});
        const r=element.getBoundingClientRect();
        if (element.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))) {
          ack=id;
          if(label==='date') {
            Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(element,next);
            element.dispatchEvent(new Event('input',{bubbles:true}));
            element.dispatchEvent(new Event('change',{bubbles:true}));
          } else if(!probe && label!=='capacity') element.click();
        }
      }
    }
    setTimeout(tick,180);
  }
  tick();
}
let view,order={id:0},requests=0;
const endpoint='/ro4-'+randomUUID();
const server = await preview({configFile:false,preview:{host:'127.0.0.1',port:1420,strictPort:true},
  plugins:[{name:'ro4-observer',configurePreviewServer(server){
    server.middlewares.use(async(req,res,next)=>{
      if(req.headers.host!=='127.0.0.1:1420') return next();
      if(req.url==='/' || req.url==='/index.html'){
        requests++;
        const html=readFileSync('dist/index.html','utf8');
        res.setHeader('Content-Type','text/html; charset=utf-8');
        return res.end(html.replace('</body>','<script src="'+endpoint+'.js"></script></body>'));
      }
      if(req.url===endpoint+'.js'){
        res.setHeader('Content-Type','application/javascript; charset=utf-8');
        return res.end('('+observe.toString()+')('+JSON.stringify(endpoint)+',()=>'+driverSource+')');
      }
      if(req.url!==endpoint || req.method!=='POST'||req.headers.origin!=='http://127.0.0.1:1420') return next();
      let body='';
      req.setEncoding('utf8');
      for await (const chunk of req) {
        body+=chunk;
        if(body.length>32768) return res.destroy();
      }
      view=JSON.parse(body);
      res.end(JSON.stringify(order));
    });
  }}]});
const app = spawn(exe, [], {stdio:'ignore', windowsHide:true, env:{...env,
  IN_LINE_MCP_TEST_DATA_ROOT:data, IN_LINE_MCP_TEST_SECURITY_ROOT:join(root,'security'),
  IN_LINE_MCP_TEST_CODEX_HOME:join(root,'codex')}});
// Leave time for the failure screenshot and normal tray shutdown before the hard stop.
const deadline=Date.now()+220000;
const watchdog = setTimeout(() => { app.kill(); process.exit(2); }, 300000);
record('start',{pid:app.pid,info,dist:sha(readFileSync('dist/index.html'))});
async function native(action, choice='', center=null) {
  if (action!=='exit' && action!=='failure') assert.ok(Date.now()<deadline,'native action time budget');
  const args = ['-NoProfile','-NonInteractive','-File','scripts/backup-native.ps1',String(app.pid),action];
  if (choice) args.push(choice);
  const file = join(root, action+'-'+choice+'.png');
  try {
    const {stdout} = await promisify(execFile)('pwsh',args,{encoding:'utf8',timeout:30000,windowsHide:true,
      env:{...env, RO4_OUTPUT:root, RO4_CENTER:JSON.stringify(center)}});
    const ui = JSON.parse(stdout);
    record('native',ui);
    assert.equal(ui.pid,app.pid);
    return ui;
  } finally {
    if (existsSync(file)) picture(action+(choice ? (choice==='取消'?'-cancel':'-save') : '')+'.png',readFileSync(file));
  }
}

async function click(label,options={}) {
  order={label,id:order.id+1,...options};
  if (label==='仅保留最近 5 个') return sleep(1300);
  await waitFor(label,()=>view?.ack===order.id,label==='import'?32000:14000);
}
function snapshot(label,log=true) {
  const files = readdirSync(backups,{recursive:true,withFileTypes:true}).filter(f=>f.isFile()).map(f=>{
    const path=join(f.parentPath,f.name), stat=statSync(path);
    return {name:f.name,folder:basename(f.parentPath),bytes:stat.size,mtime:stat.mtimeMs,sha:sha(readFileSync(path))};
  }).sort((a,b)=>a.name.localeCompare(b.name));
  const bytes=readFileSync(receipt);
  const result={files,receipt:sha(bytes),latest:JSON.parse(bytes).name};
  if(log) record('inventory',{label,...result});
  return result;
}
function size(n) {
  if (n<1024) return n+' B';
  if (n<1048576) return (n/1024).toFixed(1)+' KiB';
  return (n/1048576).toFixed(2)+' MiB';
}
async function usage(label, state, groups) {
  const db=state.files.filter(x=>x.name.endsWith('.db'));
  await waitFor('capacity '+label,()=>view?.capacity?.rows.length===db.length);
  await click('capacity');
  const current=view.capacity;
  record('capacity',{label,...current});
  if (label==='auto'||label==='mixed') await native(label);
  const total=state.files.reduce((sum,f)=>sum+f.bytes,0);
  assert.equal(current.total,total+' 字节');
  assert.equal(current.display,'目录合计 '+size(total));
  assert.ok(current.latest.startsWith('最近生成成功 · '+(state.latest.includes('-auto')?'自动':'手动')));
  assert.equal(current.groups.length,groups.length);
  for (const [source,pattern] of groups) {
    const files=state.files.filter(f=>pattern.test(f.name));
    const bytes=files.reduce((sum,f)=>sum+f.bytes,0);
    assert.ok(current.groups.some(([text,title])=>title===bytes+' 字节' &&
      text===source+' '+files.length+' 份 · '+size(bytes)),source);
    for (const f of files.filter(f=>f.name.endsWith('.db'))) {
      assert.ok(current.rows.some(([name,desc,title])=>name===f.name && desc.startsWith(source+' · ') &&
        desc.endsWith(' · '+size(f.bytes)) && title===f.bytes+' 字节'),f.name);
    }
  }
}

async function backup(action, choice, state) {
  if (action==='settings') await click('立即备份');
  const ui=await native(action,choice);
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
  assert.ok((await native('maximize')).maximized);
  await waitFor('observer',()=>view,25000);
  const {confirm}=view;
  record('confirm',confirm);
  await click('软件设置');
  assert.equal(view.prompt,null);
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
  // The plugin may still be async. The approved page must use the app modal first.
  const settings=readFileSync('src/components/SettingsPanel.tsx','utf8');
  assert.ok(!settings.includes('window.confirm') &&
    settings.includes('if(!await confirmAction(message,"确认清理"))return;'));
  await click('仅保留最近 5 个');
  const prompt=await waitFor('cleanup warning',()=>view.prompt);
  record('cleanup',prompt);
  assert.equal(prompt.focus,'取消');
  assert.deepEqual(prompt.actions,['取消','确认清理']);
  await native('cleanup');
  await click('取消');
  await waitFor('cancel complete',()=>!view.prompt && view.buttons.includes('仅保留最近 5 个'));
  await sleep(2800);
  assert.deepEqual(snapshot('cancel-cleanup'),state);
  for (const line of ['警告：全部 5 份普通备份都将被删除！','不含联系人智能关联的私有学习数据',
    '将保留 5 份：历史 MCP 5 份','预计删除 5 份：','手动 2 份','自动 1 份','恢复前保护 1 份','来源未知 1 份'])
    assert.ok(prompt.message.includes(line),line);
  await confirmEntries({data,root,state,click,read:()=>view,waitFor,native,snapshot,record,sha});
}
try {
  await run();
  assert.equal(app.exitCode,null);
} catch (error) {
  record('failure',{message:error.message.slice(0,260),at:error.stack.split('\n').find(s=>/backup-native\.mjs:|confirm-entries-native\.mjs:/.test(s))});
  record('preview',{requests,observed:!!view});
  if (Date.now()<deadline) {
    try { await native('failure'); } catch { record('screenshotUnavailable',{}); }
  } else record('screenshotUnavailable',{reason:'reserved for exit'});
  process.exitCode=1;
} finally {
  if (app.exitCode===null && app.signalCode===null) {
    try {
      await native('exit');
      for (let i=0;i<50 && app.exitCode===null;i++) await sleep(200);
      assert.equal(app.exitCode,0);
      record('exit',{code:app.exitCode});
      if (!process.exitCode) record('pass',{pid:app.pid,bytesLogged});
    } catch {
      record('abnormalExit',{code:app.exitCode});
      if (app.exitCode===null) app.kill();
      process.exitCode=1;
    }
  } else {
    record('unexpectedExit',{code:app.exitCode,signal:app.signalCode});
    process.exitCode=1;
  }
  await server.close();
  clearTimeout(watchdog);
}
