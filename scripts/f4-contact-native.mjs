import assert from "node:assert/strict";
import {execFile,spawn} from "node:child_process";
import {promisify} from "node:util";
import {createInterface} from "node:readline";
import {createHash} from "node:crypto";
import {readFile,readdir,copyFile,writeFile,stat} from "node:fs/promises";
import {dirname,join} from "node:path";
import {fileURLToPath,pathToFileURL} from "node:url";

const {
  F4_NATIVE_LAB:lab,F4_NATIVE_EVIDENCE:output,F4_NATIVE_DATABASE:db,F4_NATIVE_EXE:exe,
  F4_NATIVE_APP_PID:pid,F4_NATIVE_DPI:dpi,F4_NATIVE_CDP:cdp,F4_NATIVE_PWSH:ps,
  F4_SYNTHETIC_ID:client,F4_SYNTHETIC_TOKEN:token,
}=process.env;
delete process.env.F4_SYNTHETIC_ID;
delete process.env.F4_SYNTHETIC_TOKEN;
const phase=process.argv[2];
assert.ok(["before-restart","after-restart"].includes(phase));
assert.match(cdp,/^http:\/\/127\.0\.0\.1:\d+$/);
const exec=promisify(execFile);
const script=fileURLToPath(new URL("./f4-win-controls.ps1",import.meta.url));
const os=(mode,...args)=>exec(ps,["-NoProfile","-STA","-File",script,"-Mode",mode,"-ProductPid",pid,...args],{timeout:25000,windowsHide:true});
const sql=async(q,args=[],file=db)=>{
  const source="import sqlite3,pathlib,sys,json; c=sqlite3.connect(pathlib.Path(sys.argv[1]).resolve().as_uri()+'?mode=ro',uri=True); print(json.dumps(c.execute(sys.argv[2],json.loads(sys.argv[3])).fetchall()))";
  return JSON.parse((await exec("python",["-c",source,file,q,JSON.stringify(args)],{timeout:15000,windowsHide:true})).stdout);
};
const digest=async(file)=>createHash("sha256").update(await readFile(file)).digest("hex");
const {chromium}=await import(pathToFileURL(join(lab,"node_modules/playwright/index.mjs")).href);
const browser=await chromium.connectOverCDP(cdp,{timeout:15000});
const all=()=>browser.contexts().flatMap(context=>context.pages());
const main=all().find(page=>/tauri|localhost/.test(page.url())&&!page.url().includes("#"));
assert.ok(main,"Native main WebView is required");
main.setDefaultTimeout(12000);
const route=async(name)=>{
  const until=Date.now()+12000;
  while(Date.now()<until){
    const page=all().find(candidate=>candidate.url().includes(name));
    if(page){page.setDefaultTimeout(12000);return page;}
    await new Promise(resolve=>setTimeout(resolve,100));
  }
  throw new Error("Native window not registered: "+name);
};
const sea="海运业务部",air="空运业务部",risk="风控部",foreign="海外事业部";
const zhang="张三",li="李四",wang="王五";
const button=(loc,name)=>loc.getByRole("button",{name,exact:true});
const panel=page=>page.locator(".task-form-panel");
const newTask=async()=>{await main.locator(".new-ticket").click();const f=panel(main);await f.waitFor();return f;};
const pick=async(f,n,value)=>{const edit=f.locator(".multi-contact input").nth(n);await edit.fill(value);await edit.press("Enter");};
const departments=f=>f.locator(".multi-contact").nth(0).locator(".contact-chip");
const list=async f=>departments(f).allTextContents();
const chip=(f,value)=>departments(f).filter({hasText:value});
const not=async(f,value)=>chip(f,value).waitFor({state:"hidden"});
const remove=async(f,field,value)=>button(f,"移除"+field+"“"+value+"”").click();
const hint=f=>f.getByText("已根据历史使用习惯自动填入",{exact:true});
const cancel=async(f)=>{await button(f,"取消").click();await f.waitFor({state:"hidden"});};
const title=(f,name)=>f.getByPlaceholder("一句话说明要处理的事项").fill(name);
const save=async(f)=>{await f.locator(".form-actions .primary").click();await f.waitFor({state:"hidden"});};
const choose=async(f,contact,expected=[])=>{
  await pick(f,1,contact);
  for(const x of expected)await chip(f,x).waitFor();
  if(expected.length)await hint(f).waitFor();
  else{
    await f.locator(".multi-contact").nth(1).locator(".contact-chip").filter({hasText:contact}).waitFor();
    // Let local async IPC callbacks settle before asserting the absence.
    await new Promise(resolve=>setTimeout(resolve,300));
    assert.deepEqual(await list(f),[]);
  }
};
const count=(table)=>sql("SELECT count(*) FROM "+table).then(rows=>rows[0][0]);
const evidence=[];
async function step(name,body){
  try{
    const observed=await body();
    evidence.push({name,status:"PASS",observed});
    console.log("F4 CONTACT PASS "+name);
  }catch(error){
    evidence.push({name,status:"FAIL",error:String(error)});
    await main.screenshot({path:join(output,phase+"-"+name+"-failure.png"),timeout:4500}).catch(()=>{});
    throw error;
  }finally{
    await writeFile(join(output,phase+".json"),JSON.stringify(evidence,null,2));
  }
}
async function manual(name,contact,depts){
  const f=await newTask();
  for(const d of depts)await pick(f,0,d);
  await pick(f,1,contact);
  await title(f,name);
  await save(f);
}
const row=name=>main.locator(".task-table tbody tr").filter({has:main.getByText(name,{exact:true})});
const viewQueue=()=>main.locator(".sidebar nav button").filter({hasText:"待办队列"}).click();
const enterSettings=()=>button(main,"软件设置").click();
const switchControl=()=>main.getByRole("checkbox",{name:"对接人智能关联"});
const pause=()=>sql("SELECT contact,department FROM f4_pauses ORDER BY contact,department");
const positive=()=>sql("SELECT count(*) FROM f4_evidence WHERE matched=1").then(rows=>rows[0][0]);
const currentSchema=()=>sql("SELECT version FROM schema_meta");
const appBackups=join(dirname(db),"backups");

async function collectMcp(){
  assert.ok(client&&token);
  const child=spawn(join(dirname(exe),"in-line-mcp.exe"),[],{env:{...process.env,IN_LINE_MCP_CLIENT_ID:client,IN_LINE_MCP_TOKEN:token},windowsHide:true,stdio:["pipe","pipe","ignore"]});
  const reader=createInterface({input:child.stdout});
  const waiting=new Map();
  let next=0;
  reader.on("line",line=>{try{const value=JSON.parse(line);waiting.get(value.id)?.(value);}catch{}});
  const rpc=(method,params)=>new Promise((resolve,reject)=>{
    const id=++next;
    const timer=setTimeout(()=>{waiting.delete(id);reject(new Error("MCP timeout "+method));},20000);
    waiting.set(id,message=>{waiting.delete(id);clearTimeout(timer);if(message.error)reject(new Error("MCP error "+message.error.code));else resolve(message.result);});
    child.stdin.write(JSON.stringify({jsonrpc:"2.0",id,method,params})+"\n");
  });
  try{
    await rpc("initialize",{protocolVersion:"2024-11-05",capabilities:{},clientInfo:{name:"f4-privacy-fixture",version:"1"}});
    child.stdin.write(JSON.stringify({jsonrpc:"2.0",method:"notifications/initialized"})+"\n");
    const list=await rpc("tools/list",{});
    assert.equal(list.tools.length,16);
    const call=async(name,args)=>(await rpc("tools/call",{name,arguments:args})).structuredContent;
    const capability=await call("get_capabilities",{});
    assert.equal(capability.mcpVersion,1);
    assert.equal(capability.schemaVersion,16);
    assert.equal(capability.permissions.fullRead,false);
    const args={action:"backup",idempotencyKey:"f4-native-privacy",reason:"合成备份验收",intent:{summary:"合成资料备份验收",explicitUserRequest:true,confirmedRealWork:true}};
    const start=performance.now();
    const backup=await call("manage_business_data",args);
    const elapsedMs=performance.now()-start;
    const repeat=await call("manage_business_data",args);
    assert.equal(repeat.artifactName,backup.artifactName);
    assert.equal(repeat.replayed,true);
    const file=join(appBackups,"mcp-created",backup.artifactName);
    assert.equal((await readdir(dirname(file))).filter(name=>name.endsWith(".db")).length,1);
    for(const table of ["f4_task_samples","f4_task_origin","f4_name_resets","f4_seen_epochs","f4_pauses","f4_evidence","f4_settings","f4_import_identity"]){
      assert.deepEqual(await sql("SELECT count(*) FROM "+table,[],file),[[0]]);
    }
    assert.deepEqual(await sql("SELECT count(*) FROM f4_archive_marker",[],file),[[1]]);
    assert.deepEqual(await sql("PRAGMA integrity_check",[],file),[["ok"]]);
    assert.deepEqual(await sql("PRAGMA foreign_key_check",[],file),[]);
    assert.deepEqual(await sql("SELECT count(*) FROM tasks",[],file),[[await count("tasks")]]);
    return {elapsedMs,format:"sqlite-v16",artifactBytes:(await stat(file)).size,sourceBytes:(await stat(db)).size,tools:16,protocol:1,privateRows:0,replay:true,sha256:await digest(file)};
  }finally{
    const exited=new Promise(resolve=>{if(child.exitCode!==null)resolve();else child.once("exit",resolve);});
    child.stdin.end();
    const timer=setTimeout(()=>child.kill(),4000);
    await exited;clearTimeout(timer);reader.close();
  }
}

try{
  await main.locator(".sidebar").waitFor();
  await step("real-window",async()=>{
    const dimensions=JSON.parse((await os("maximize")).stdout.trim());
    assert.equal(dimensions.dpi,Number(dpi));
    assert.deepEqual(await currentSchema(),[[16]]);
    return dimensions;
  });
  if(phase==="before-restart"){
    await step("threshold-and-shared-sources",async()=>{
      for(let i=1;i<=6;i++)await manual("跨境海运协议 "+i,zhang,[sea]);
      for(let i=1;i<=5;i++)await manual("空运合规资质 "+i,li,[sea,risk]);
      assert.deepEqual(await sql("SELECT count(*) FROM f4_task_samples WHERE contact=?", [zhang]),[[6]]);
      const f=await newTask();
      await pick(f,0,air);
      await pick(f,1,zhang);await chip(f,sea).waitFor();
      await pick(f,1,li);await chip(f,risk).waitFor();
      await pick(f,1,wang);
      assert.equal(await chip(f,sea).count(),1);
      await remove(f,"对接人",zhang);await chip(f,sea).waitFor();
      await remove(f,"对接人",li);await not(f,sea);await not(f,risk);
      await chip(f,air).waitFor();
      await cancel(f);
      assert.deepEqual(await pause(),[]);
    });
    await step("failure-cancellation-and-valid-pause",async()=>{
      const prior=await count("tasks");
      let f=await newTask();await choose(f,zhang,[sea]);
      await os("snapshot","-Path",join(output,"native-association-form.png"));
      await remove(f,"部门 / 团队",sea);await title(f,"无部门保存失败");
      await f.locator(".form-actions .primary").click();
      await f.locator(".form-error").waitFor();
      assert.equal(await count("tasks"),prior);
      assert.deepEqual(await pause(),[]);
      await cancel(f);
      f=await newTask();await choose(f,zhang,[sea]);
      await remove(f,"部门 / 团队",sea);await pick(f,0,air);
      await title(f,"供应商补充材料核查");await save(f);
      assert.deepEqual(await pause(),[[zhang,sea]]);
      assert.equal(await positive(),0);
      f=await newTask();await choose(f,zhang);await cancel(f);
    });
    await step("persist-off",async()=>{
      await enterSettings();await switchControl().waitFor();
      assert.equal(await switchControl().isChecked(),true);
      await switchControl().uncheck();
      await main.waitForFunction(()=>!document.querySelector('[aria-labelledby="contact-association-label"]').checked);
      assert.deepEqual(await sql("SELECT enabled FROM f4_settings"),[[0]]);
      await os("snapshot","-Path",join(output,"native-association-settings.png"));
    });
  }else{
    await step("restart-and-auto-backup",async()=>{
      assert.deepEqual(await pause(),[[zhang,sea]]);
      assert.deepEqual(await sql("SELECT enabled FROM f4_settings"),[[0]]);
      const auto=(await readdir(appBackups)).filter(name=>name.endsWith("-auto.db"));
      assert.equal(auto.length,1);
      assert.deepEqual(await sql("SELECT contact,department FROM f4_pauses",[],join(appBackups,auto[0])),[[zhang,sea]]);
      const f=await newTask();await choose(f,li);await cancel(f);
      await enterSettings();assert.equal(await switchControl().isChecked(),false);
      await switchControl().check();await viewQueue();
    });
    await step("three-real-saves-and-backup-replay",async()=>{
      for(let i=1;i<=3;i++){
        const f=await newTask();await choose(f,zhang);
        await pick(f,0,sea);await title(f,"海运业务恢复样例 "+i);await save(f);
        assert.equal(await positive(),i);
        if(i===2){
          await enterSettings();await button(main,"立即备份").click();
          const until=Date.now()+10000;
          while(!(await readdir(appBackups)).some(name=>name.endsWith("-manual.db"))){
            if(Date.now()>=until)throw new Error("Manual application backup did not appear");
            await new Promise(resolve=>setTimeout(resolve,100));
          }
          await viewQueue();
        }
      }
      const f=await newTask();await choose(f,zhang,[sea]);await cancel(f);
      const source=(await readdir(appBackups)).find(name=>name.endsWith("-manual.db"));
      assert.ok(source);
      const original=join(appBackups,source),external=join(lab,"合成关联备份.db");
      assert.deepEqual(await sql("SELECT count(*) FROM f4_evidence WHERE matched=1",[],original),[[2]]);
      await copyFile(original,external);
      const hash=await digest(external);
      const saved=await count("tasks");
      await enterSettings();
      for(let i=0;i<3;i++){
        main.once("dialog",dialog=>dialog.accept());
        await Promise.all([button(main,"导入并恢复").click(),os("open","-Path",external)]);
        await main.locator(".backup-result-notice").getByText(/新增 0 项/).waitFor();
        assert.equal(await count("tasks"),saved);
        assert.equal(await positive(),3);
      }
      assert.equal(await digest(external),hash);
      assert.equal(await digest(original),hash);
      await viewQueue();
      return {positive:3,mergedThree:true,sourceSha256:hash};
    });
    await step("future-edit-child-and-native-launchers",async()=>{
      let f=await newTask();
      const future=new Date();future.setDate(future.getDate()+2);
      const day=[future.getFullYear(),String(future.getMonth()+1).padStart(2,"0"),String(future.getDate()).padStart(2,"0")].join("-");
      await f.locator('input[type="date"]').first().fill(day);
      await choose(f,zhang,[sea]);await title(f,"未来货运条件复核");await save(f);
      assert.deepEqual(await sql("SELECT planned_date,is_scheduled FROM tasks WHERE title='未来货运条件复核'"),[[day,1]]);
      await manual("总包协议复核",wang,[foreign]);
      await row("总包协议复核").click();
      const detail=main.locator(".detail-panel");
      await button(detail,"编辑").click();
      f=panel(main);await chip(f,foreign).waitFor();
      assert.equal(await hint(f).count(),0);
      await pick(f,1,li);await chip(f,sea).waitFor();
      await remove(f,"对接人",li);await not(f,sea);await chip(f,foreign).waitFor();await cancel(f);
      await detail.getByRole("button",{name:/添加第一个子任务/}).click();
      const child=main.getByRole("dialog",{name:"添加子任务"});
      await child.getByRole("button",{name:/更多设置/}).click();
      await chip(child,foreign).waitFor();await pick(child,1,li);await chip(child,sea).waitFor();
      await remove(child,"对接人",wang);await chip(child,foreign).waitFor();
      await child.getByPlaceholder("一句话说明要处理的子任务").fill("运输资质子任务复核");
      await save(child);
      assert.equal((await sql("SELECT count(*) FROM tasks c JOIN tasks p ON p.id=c.parent_task_id WHERE c.title='运输资质子任务复核' AND p.title='总包协议复核'"))[0][0],1);
      await detail.locator("header").first().getByRole("button",{name:"关闭",exact:true}).click();
      await os("hotkey");
      const quick=await route("quick-add");f=panel(quick);await f.waitFor();
      await choose(f,zhang,[sea]);await button(f,"取消").click();
      await enterSettings();
      const floatingToggle=main.getByRole("switch",{name:"显示桌面悬浮窗"});
      await floatingToggle.check();
      const floating=await route("floating");
      if(await floating.locator(".floating-mini").count())await floating.getByTitle("展开悬浮窗").click();
      await button(floating,"新增取号").click();
      f=panel(quick);await f.waitFor();await choose(f,zhang,[sea]);await button(f,"取消").click();
      return {futureDate:day};
    });
    if(process.env.F4_CONTACT_ENDPOINTS==="1")await step("authenticated-mcp-backup-private-projection",collectMcp);
  }
} finally{
  await browser.close();
}
