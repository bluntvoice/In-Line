// Hosted fixture only. Seed the app-created v16 database after all RO4 backup checks.
import assert from 'node:assert/strict';
import { DatabaseSync } from 'node:sqlite';
import { constants, copyFileSync, existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

const titles=['合同条款复核','合同条款复核（冲突）','旧版报价核对','过期申请复查'];

export function seedEntries(db) {
  try {
    db.exec('PRAGMA busy_timeout=5000; PRAGMA foreign_keys=ON; BEGIN IMMEDIATE');
    assert.equal(db.prepare('PRAGMA foreign_keys').get().foreign_keys,1);
    assert.equal(db.prepare('SELECT version FROM schema_meta').get().version,16);
    assert.equal(db.prepare('SELECT count(*) AS n FROM tasks').get().n,0);
    const {day,next}=db.prepare("SELECT date('now','localtime') day,date('now','localtime','+2 days') next").get();
    const stamp=new Date().toISOString();
    db.prepare('INSERT INTO daily_sequences(ticket_date,last_sequence) VALUES(?,?)').run(day,titles.length);
    for (const [index,title] of titles.entries()) {
      const id=index+1, number=day.replaceAll('-','')+'-0'+id;
      const deleted=id>2?stamp:null;
      db.prepare(`INSERT INTO tasks(id,permanent_number,daily_sequence,ticket_date,planned_date,
        department,contact,task_type,title,details,created_at,updated_at,custom_sort_order,
        deleted_at,is_import_conflict) VALUES(?,?,?,?,?,'业务部','合成经办人','合同审查',?,?,?,?,?,?,?)`)
        .run(id,number,id,day,day,title,'隔离样例 '+id,stamp,stamp,id,deleted,Number(id===2));
      db.prepare(`INSERT INTO queue_number_allocations(task_id,permanent_number,queue_date,daily_sequence,
        allocated_at,activated_at) VALUES(?,?,?,?,?,?)`).run(id,number,day,id,stamp,stamp);
      db.prepare(`INSERT INTO task_queue_entries(task_id,queue_date,daily_sequence,enqueued_at,
        closed_at,close_reason,created_at,updated_at) VALUES(?,?,?,?,?,?,?,?)`)
        .run(id,day,id,stamp,deleted,deleted?'deleted':'',stamp,stamp);
    }
    db.prepare("INSERT INTO task_logs(task_id,log_type,content,created_at) VALUES(2,'note','核对附件版本',?)").run(stamp);
    db.prepare(`INSERT INTO task_work_events(task_id,result_status,handled_at,task_type_snapshot,
      source,note,created_at,updated_at) VALUES(2,'processed',?,'合同审查','manual','已核对清单',?,?)`)
      .run(stamp,stamp,stamp);
    assert.deepEqual(db.prepare('PRAGMA foreign_key_check').all(),[]);
    assert.equal(db.prepare('PRAGMA integrity_check').get().integrity_check,'ok');
    db.exec('COMMIT');
    return {day,next};
  } catch (error) {
    if (db.isTransaction) db.exec('ROLLBACK');
    throw error;
  }
}

function businessRows(file) {
  const db=new DatabaseSync(file,{readOnly:true});
  try {
    db.exec('PRAGMA busy_timeout=5000; BEGIN');
    const tables=['tasks','task_logs','task_work_events','task_queue_entries','queue_number_allocations',
      'daily_sequences','status_history','urgent_records','settings','master_values'];
    return Object.fromEntries(tables.map(name=>[name,db.prepare('SELECT * FROM '+name+' ORDER BY rowid').all()]));
  } finally { db.close(); }
}

// Serialized into the loopback preview. Only known controls are addressable.
export function entryDriver(titles) {
  const one=(selector,root=document)=>{
    const matches=root.querySelectorAll(selector);
    return matches.length===1?matches[0]:null;
  };
  const byText=(selector,text)=>[...document.querySelectorAll(selector)].find(b=>b.innerText.trim()===text);
  const row=title=>one('.task-table tbody .task-title-line strong[title="'+title+'"]');
  const detail=()=>one('.detail-panel .detail-title-copy')?.innerText.trim();
  const nav=text=>byText('.sidebar nav button > span',text)?.closest('button');
  let lastClick=null,opened=0,initialFocus=null;
  const modalSelector='dialog.action-confirm[open]';
  new MutationObserver(records=>{
    const modal=one(modalSelector);
    if (modal && records.some(r=>[...r.addedNodes].includes(modal))) {
      opened++;
      initialFocus=document.activeElement===modal.querySelector('button')?document.activeElement.innerText.trim():null;
    }
  }).observe(document.body,{childList:true});
  document.addEventListener('click',event=>{
    const button=event.target.closest('dialog.action-confirm[open] button');
    if (button) lastClick={opened,label:button.innerText.trim(),trusted:event.isTrusted};
  },true);
  function target({label,backup}) {
    if (document.querySelector(modalSelector)) {
      if (label==='reject-script') return one('dialog.action-confirm[open] button.primary');
      return null;
    }
    const bulk='.trash-bulk-actions button';
    switch(label) {
      case 'trash': return nav('回收站');
      case 'single': return row(titles[2])?.closest('tr').querySelector('.row-actions button[title="永久删除"]');
      case 'select': return byText(bulk,'全选当前列表');
      case 'batch': return byText(bulk,'永久删除选中项（2）');
      case 'empty': return byText(bulk,'清空回收站');
      case 'trash-row': return row(titles[3]);
      case 'detail-delete': return detail()===titles[3] && byText('.detail-actions button','永久删除');
      case 'queue': return nav('待办队列');
      case 'conflict-row': return row(titles[1]);
      case 'note': return detail()===titles[1] && one('.timeline-entry:has(.timeline-note) button[title="删除"]');
      case 'event': return detail()===titles[1] && one('.work-event button[title="删除办理记录"]');
      case 'conflict': return detail()===titles[1] && byText('.import-conflict-banner button','已复核');
      case 'edit': return detail()===titles[1] && byText('.detail-actions button','编辑');
      case 'date': return one('.task-form-panel input[type="date"]');
      case 'plan': return byText('.task-form-panel .form-actions button','保存修改');
      case 'close-form': return byText('.task-form-panel .form-actions button','取消');
      case 'import': return byText('.backup-toolbar button','导入并恢复');
      case 'restore':
      case 'remove': {
        const article=byText('.backup-list article strong',backup)?.closest('article');
        return article?.querySelector(label==='restore'?'.restore-backup-button':'button[title="删除此备份"]');
      }
    }
  }
  return {target,read:()=>({opened,initialFocus,lastClick})};
}
export const driverSource='('+entryDriver.toString()+')('+JSON.stringify(titles)+')';

export async function confirmEntries({data,root,state,click,read,waitFor,native,snapshot,record,sha}) {
  const file=join(data,'inline.db');
  assert.equal(data,join(root,'data'));
  assert.ok(existsSync(file));
  const db=new DatabaseSync(file);
  let day,next;
  try { ({day,next}=seedEntries(db)); } finally { db.close(); }
  const baseline=businessRows(file);
  assert.equal(baseline.tasks.filter(t=>t.deleted_at).length,2);
  assert.equal(baseline.tasks[1].is_import_conflict,1);
  assert.equal(baseline.task_logs[0].log_type,'note');
  assert.equal(baseline.task_work_events[0].voided_at,null);
  const manual=state.files.filter(f=>/-manual(-\d+)?\.db$/.test(f.name) && f.name!==state.latest);
  assert.equal(manual.length,1);
  const backup=manual[0].name;
  const fixture=join(root,'ro4-import.db');
  copyFileSync(join(data,'backups',backup),fixture,constants.COPYFILE_EXCL);
  const digest=rows=>sha(JSON.stringify(rows));
  const expected=digest(baseline);
  record('seed',{day,next,backup,expected,counts:Object.fromEntries(Object.entries(baseline).map(([k,v])=>[k,v.length]))});
  function preserved(label,inventory=state) {
    const rows=businessRows(file);
    assert.deepEqual(rows,baseline,label+' database');
    assert.deepEqual(snapshot(label,false),inventory,label+' backups');
    assert.equal(sha(readFileSync(fixture)),manual[0].sha);
    record('preserved',{label,database:digest(rows),inventory:digest(inventory),fixture:manual[0].sha});
  }
  const cancelled=[];
  async function check(label,action,keywords,shot,mode='cancel') {
    const before=read().entry.opened;
    assert.equal(read().prompt,null);
    if (label==='import') {
      // Keep the loopback server responsive even if the system picker suspends renderer timers.
      const [,picker]=await Promise.all([click(label,{backup}),native('pick')]);
      assert.equal(picker.sha256,manual[0].sha);
    } else await click(label,{backup});
    const prompt=await waitFor(label+' modal',()=>read().prompt);
    const opened=before+1;
    const validate=()=>{
      const {entry,prompt:current}=read();
      assert.equal(entry.opened,opened,label);
      assert.equal(entry.initialFocus,'取消',label);
      assert.equal(current.focus,'取消',label);
      assert.deepEqual(current.actions,['取消',action],label);
      for (const word of keywords) assert.ok(current.message.includes(word),label+' '+word);
    };
    validate();
    await waitFor(label+' still open',()=>read().prompt!==prompt);
    validate();
    record('confirmation',{label,mode,opened,initialFocus:read().entry.initialFocus,...prompt});
    preserved(label+'-open');
    if (shot) await native(shot);
    const accept=mode==='trusted';
    if (accept) {
      assert.equal(label,'remove');
      assert.ok(prompt.center);
      await native('accept','',prompt.center);
    } else {
      await click(mode==='script'?'reject-script':'取消');
    }
    await waitFor(label+' dismissed',()=>!read().prompt && read().entry.lastClick?.opened===opened);
    const event=read().entry.lastClick;
    assert.deepEqual(event,{opened,label:mode==='cancel'?'取消':action,trusted:accept});
    record('decision',{entry:label,mode,...event});
    if (accept) {
      await waitFor('one backup removed',()=>!existsSync(join(data,'backups',backup)) &&
        read().capacity?.rows.length===9 && !read().capacity.rows.some(([name])=>name===backup));
      preserved('trusted-delete',{...state,files:state.files.filter(f=>f.name!==backup)});
    } else {
      // Re-locate the original control and require an enabled, unobscured hit target.
      await click(label,{backup,probe:true});
      await sleep(500);
      assert.equal(read().prompt,null);
      assert.equal(read().entry.opened,opened);
      preserved(label+'-'+mode);
      if (mode==='cancel') cancelled.push(label);
    }
  }

  await click('trash');
  await check('single','永久删除',[titles[2],'全部办理记录将不可恢复']);
  await click('select');
  await check('batch','永久删除',['永久删除选中的 2 项','全部办理记录将不可恢复'],'batch');
  await check('empty','清空回收站',['清空回收站中的 2 项','全部事项及办理记录将不可恢复']);
  await click('trash-row');
  await check('detail-delete','永久删除',[titles[3],'全部办理记录将不可恢复']);
  await click('queue');
  await click('conflict-row');
  await check('note','删除备注',['删除这条普通处理备注']);
  await check('event','删除办理记录',['最早的有效办理记录','删除这条办理记录','不再计入处理轮次和统计'],'detail');
  await check('conflict','解除标识',['无需合并','解除“导入冲突”标识']);
  await click('edit');
  await click('date',{next});
  await check('plan','保存新计划',[day+' → '+next,'原队列编号：'+day,'永久不回收','转为未来事项','确认保存新计划'],'plan');
  await click('close-form');
  await click('软件设置');
  await check('import','导入并恢复',['校验所选备份','与当前数据安全合并','恢复前会自动备份当前数据'],'import');
  await check('restore','确认恢复',['将所选备份与当前数据合并','软件设置会覆盖当前设置','先自动备份当前数据']);
  const deletion=['确定删除备份“'+backup+'”','删除后无法恢复'];
  await check('remove','确认删除',deletion);
  assert.equal(new Set(cancelled).size,11);
  await check('remove','确认删除',deletion,null,'script');
  await check('remove','确认删除',deletion,null,'trusted');
  record('entriesPassed',{cancelled,deleted:backup});
}
