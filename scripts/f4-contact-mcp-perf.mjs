import assert from "node:assert/strict";
import {execFile, spawn} from "node:child_process";
import {createHash} from "node:crypto";
import {createReadStream, watch} from "node:fs";
import {readFile, readdir, stat, writeFile} from "node:fs/promises";
import {dirname, join} from "node:path";
import {createInterface} from "node:readline";
import {promisify} from "node:util";

const [exe, db, lab, output, pid, shell] = process.argv.slice(2);
const {F4_SYNTHETIC_ID: client, F4_SYNTHETIC_TOKEN: token} = process.env;
delete process.env.F4_SYNTHETIC_ID;
delete process.env.F4_SYNTHETIC_TOKEN;
assert.ok(client && token && /^\d+$/.test(pid));
assert.equal(process.env.RUNNER_ENVIRONMENT, "github-hosted");
const exec = promisify(execFile);
async function python(source, ...args) {
  return (await exec("python", ["-X", "utf8", "-c", source, ...args], {windowsHide:true,timeout:110000})).stdout.trim();
}
const ro = String.raw`
import json, pathlib, sqlite3, sys
path, sql = sys.argv[1:]
with sqlite3.connect(pathlib.Path(path).resolve().as_uri() + '?mode=ro', uri=True) as c:
    print(json.dumps(c.execute(sql).fetchall()))
`;
const read = async (sql, path=db) => JSON.parse(await python(ro,path,sql));
const seed = String.raw`
import sqlite3, sys
with sqlite3.connect(sys.argv[1], timeout=15) as c:
    assert c.execute('SELECT version FROM schema_meta').fetchone() == (16,)
    assert c.execute('SELECT count(*) FROM tasks').fetchone() == (0,)
    c.execute('PRAGMA foreign_keys=ON')
    c.executescript("""
    WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<100000)
    INSERT INTO tasks(id, permanent_number, daily_sequence, ticket_date, department, contact,
                      task_type,title,details,created_at,updated_at,status,archived_at)
    SELECT n,'SYN-' || n, n, '2026-01-04', '海运业务部',
      CASE WHEN n > 99990 THEN '性能见证人' ELSE '合成人员' || (n%1000) END,
      '合成运输','样例事项 ' || n, printf('%0120d',n),'2026-01-04T12:00:00Z',
      '2026-01-04T12:00:00Z','archived','2026-01-04T13:00:00Z' FROM seq;
    INSERT OR IGNORE INTO master_values(kind,name) VALUES
      ('contact','性能见证人'),('department','海运业务部');
    INSERT OR IGNORE INTO f4_task_samples SELECT id,contact,1767528000,0 FROM tasks;
    INSERT OR IGNORE INTO f4_task_origin(task_id,imported) VALUES(1,1);
    INSERT INTO f4_name_resets VALUES('department','退役合成部门','f4-synthetic-reset',90);
    INSERT INTO f4_seen_epochs VALUES('f4-synthetic-reset');
    INSERT INTO f4_pauses VALUES('f4-synthetic-pause','性能见证人','海运业务部');
    INSERT INTO f4_evidence VALUES('f4-synthetic-pause',100000,1);
    INSERT OR REPLACE INTO f4_settings VALUES(1,0);
    INSERT INTO f4_import_identity VALUES('f4-synthetic-snapshot',1,1);
    """)
`;
const free = JSON.parse(await python("import shutil,sys; print(shutil.disk_usage(sys.argv[1]).free)", lab));
assert.ok(free >= 1024**3, "Insufficient free space for a bounded fixture");
await python(seed,db);
const tables = ["f4_task_samples","f4_task_origin","f4_name_resets","f4_seen_epochs","f4_pauses","f4_evidence","f4_settings","f4_import_identity"];
const counts = "SELECT "+tables.map(name=>"(SELECT count(*) FROM "+name+")").join(",");
const privateBefore = (await read(counts))[0];
assert.equal(privateBefore[0],100000);
assert.ok(privateBefore.every(value=>value>0));
const lookup = await python(String.raw`
import json, sqlite3, sys, time
with sqlite3.connect(sys.argv[1]) as c:
    c.execute('PRAGMA query_only=ON')
    sql = """SELECT task_id FROM f4_task_samples WHERE contact='性能见证人'
       ORDER BY created_seconds DESC,created_nanos DESC,task_id DESC LIMIT 10"""
    assert len(c.execute(sql).fetchall())==10
    start=time.perf_counter()
    for i in range(1000):
        c.execute(sql).fetchall()
    print(json.dumps({'plan':c.execute('EXPLAIN QUERY PLAN '+sql).fetchone()[-1],
                      'averageMs':(time.perf_counter()-start)}))
`, db);
const sqliteIndex = JSON.parse(lookup);
assert.match(sqliteIndex.plan,/SEARCH.*f4_recent_by_contact/);
const beforeSize = (await stat(db)).size;
const peak = async () => Number((await exec(shell,["-NoProfile","-Command",
  "(Get-Process -Id "+pid+").PeakWorkingSet64"],{windowsHide:true,timeout:10000})).stdout.trim());
const backups=join(dirname(db),"backups");
const artifactDir=join(backups,"mcp-created");
const dirs=[lab,artifactDir];
const {mkdir}=await import("node:fs/promises");
await mkdir(artifactDir,{recursive:true});
const before=await Promise.all(dirs.map(dir=>readdir(dir)));

const observed=new Set();
const scans=new Map();
const matches=new Set();
const sentinels=["f4-synthetic-reset","f4-synthetic-pause","f4-synthetic-snapshot"].map(value=>Buffer.from(value));
const watches=dirs.map((dir,index)=>watch(dir,(_event,name)=>{
  if(!name)return;
  const key=index+":"+name;
  observed.add(key);
  if(!/\.(db|sqlite|partial|tmp)(-|$)/i.test(name)||scans.has(key))return;
  scans.set(key,readFile(join(dir,name)).then(bytes=>{
    if(sentinels.some(sentinel=>bytes.includes(sentinel)))matches.add(key);
    return {bytes:bytes.length};
  }).catch(error=>({readError:error.code})));
}));
const child=spawn(join(dirname(exe),"in-line-mcp.exe"),[],{
  env:{...process.env,IN_LINE_MCP_CLIENT_ID:client,IN_LINE_MCP_TOKEN:token},
  windowsHide:true,stdio:["pipe","pipe","ignore"],
});
const lines=createInterface({input:child.stdout});
const pending=new Map();
let sequence=0;
lines.on("line",line=>{try{const message=JSON.parse(line);pending.get(message.id)?.(message);}catch{}});
function rpc(method,params) {
  return new Promise((resolve,reject)=>{
    const id=++sequence;
    const timer=setTimeout(()=>{pending.delete(id);reject(new Error("Timeout: "+method));},60000);
    pending.set(id,result=>{
      clearTimeout(timer);pending.delete(id);
      if(result.error)reject(new Error("Protocol error: "+result.error.code));
      else resolve(result.result);
    });
    child.stdin.write(JSON.stringify({jsonrpc:"2.0",id,method,params})+"\n");
  });
}
const raw = async (name,args={}) => (await rpc("tools/call",{name,arguments:args})).structuredContent;
async function call(name,args) {
  const result=await raw(name,args);
  assert.equal(result?.status,"ok",name+" status "+(result?.error?.code??"missing"));
  return result.data;
}
const report={sourceBytes:beforeSize,fixtureRows:100000,sqliteIndex,sourcePrivateCounts:privateBefore};
try {
  await rpc("initialize",{protocolVersion:"2024-11-05",capabilities:{},clientInfo:{name:"F4-hosted-resources",version:"1"}});
  child.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n');
  assert.equal((await rpc("tools/list",{})).tools.length,16);
  const caps=await call("get_capabilities");
  assert.equal(caps.commit,process.env.F4_PRODUCT_COMMIT);
  assert.equal(caps.mcpVersion,1);
  assert.equal(caps.schemaVersion,16);
  assert.equal(caps.permissions.fullRead,false);
  assert.deepEqual(caps.scope.departments,["海运业务部"]);
  const args={action:"backup",idempotencyKey:"f4-perf-100k",reason:"隔离环境合成备份验收",
    intent:{summary:"隔离环境合成备份验收",explicitUserRequest:true,confirmedRealWork:true}};
  report.peakBeforeBytes=await peak();
  const start=performance.now();
  const result=await call("manage_business_data",args);
  report.elapsedMs=performance.now()-start;
  report.peakAfterBytes=await peak();
  assert.equal(result.commitStatus,"artifact_created");
  assert.equal(result.replayed,false);
  assert.match(result.artifactName,/^manual-mcp-[a-f0-9]+\.db$/);
  const bad=await raw("manage_business_data",{...args,format:"csv",idempotencyKey:"f4-invalid"});
  assert.equal(bad?.error?.code,"invalid_arguments");
  const conflict=await raw("manage_business_data",{...args,reason:"相同幂等键下的不同输入"});
  assert.equal(conflict?.error?.code,"idempotency_conflict");
  const replay=await call("manage_business_data",args);
  assert.equal(replay.artifactName,result.artifactName);
  assert.equal(replay.auditId,result.auditId);
  assert.equal(replay.verificationStatus,"verified_after_commit");
  assert.equal(Object.hasOwn(replay,"contentHash"),false);
  assert.equal(replay.replayed,true);
  const file=join(artifactDir,result.artifactName);
  assert.deepEqual(await read(counts,file),[tables.map(()=>0)]);
  assert.deepEqual(await read("SELECT * FROM f4_archive_marker",file),[[1]]);
  assert.deepEqual(await read("SELECT version FROM schema_meta",file),[[16]]);
  assert.deepEqual(await read("SELECT count(*) FROM tasks",file),[[100000]]);
  assert.deepEqual(await read("PRAGMA integrity_check",file),[["ok"]]);
  assert.deepEqual(await read("PRAGMA foreign_key_check",file),[]);
  assert.deepEqual((await read(counts))[0],privateBefore);
  const hash=createHash("sha256");
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  report.artifactSha256=hash.digest("hex");
  report.artifactBytes=(await stat(file)).size;
  assert.equal(report.artifactBytes,result.bytes);
  const after=await Promise.all(dirs.map(dir=>readdir(dir)));
  assert.deepEqual(after[1].filter(name=>!before[1].includes(name)),[result.artifactName]);
  const residue=after[0].filter(name=>!before[0].includes(name)&&/\.(db|sqlite|partial|tmp)(-|$)/i.test(name));
  assert.deepEqual(residue,[]);

  const candidates=[...observed].filter(entry=>!entry.endsWith(":"+result.artifactName)&&/\.(db|sqlite|partial|tmp)(-|$)/i.test(entry));
    const permitted=["-journal",".partial",".partial-journal"].map(suffix=>"1:"+result.artifactName+suffix);
  const unexpected=candidates.filter(entry=>!permitted.includes(entry));
  assert.deepEqual(unexpected,[]);
  const inspected=await Promise.all(candidates.map(async entry=>await scans.get(entry)));
  assert.deepEqual([...matches],[]);

  const preferences=await call("manage_preferences",{action:"get"});
  assert.doesNotMatch(JSON.stringify(preferences),/f4_settings|contact_association|association_enabled/);
  report.peakAfterPreferencesBytes=await peak();
  Object.assign(report,{outputJournalObserved:candidates.length,outputJournalInspected:inspected.filter(value=>value?.bytes!==undefined).length,
    outputJournalBytes:inspected.flatMap(value=>value?.bytes===undefined?[]:[value.bytes]),unexpectedTemporaryResidue:residue.length,
    unauthorizedTemporaryFileEvents:unexpected.length,privateSentinelsObserved:matches.size,privateArtifactRows:0,
    verify:"integrity_check=ok; foreign_key_check=empty",protocol:1,tools:16,replay:true,negative:2,status:"PASS"});
} catch(error) {
  report.status="FAIL";
  report.error=String(error);
  throw error;
} finally {
  for(const watcher of watches) watcher.close();
  const exited=new Promise(resolve=>{if(child.exitCode!==null)resolve();else child.once("exit",resolve);});
  child.stdin.end();
  const timer=setTimeout(()=>child.kill(),4000);
  await exited;clearTimeout(timer);lines.close();
  await writeFile(join(output,"mcp-resource-report.json"),JSON.stringify(report,null,2));
}
