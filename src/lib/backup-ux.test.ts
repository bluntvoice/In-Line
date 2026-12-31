import {describe,expect,it} from "vitest";
import type {BackupInfo} from "../types";
import {backupCleanupMessage,backupFailureGuidance,backupSize,backupSource,backupUsage,prioritizeBackups} from "./backup-ux";

const backup=(path:string):BackupInfo=>({name:path,path,size:1,modifiedAt:"2026-09-07T00:00:00Z"});

describe("backup cleanup confirmation",()=>{
  const regular=(kind:string,i:number)=>backup("InLine-backup-20261218-103000-"+kind+"-"+i+".db");
  const mcp=Array.from({length:6},(_,i)=>backup("C:\\backups\\mcp-created\\manual-mcp-"+i+".db"));
  const ordinary=Array.from({length:5},(_,i)=>regular("manual",i+2));

  it("does not request cleanup at or below five files",()=>{
    for(let count=0;count<=5;count++)expect(backupCleanupMessage(ordinary.slice(0,count))).toBeNull();
  });

  it("warns only when the ordinary files will all be lost in the four mixed orders",()=>{
    for(const count of [3,5]){
      for(const ordinaryFirst of [true,false]){
        const a=ordinary.slice(0,count),b=mcp.slice(0,8-count);
        const files=ordinaryFirst?[...a,...b]:[...b,...a];
        const original=files.slice();
        const message=backupCleanupMessage(files)!;
        expect(files).toEqual(original);
        expect(message).toContain("预计删除 3 份："+(ordinaryFirst?"历史 MCP":"手动")+" 3 份");
        expect(message.startsWith("警告")).toBe(!ordinaryFirst&&count===3);
        if(!ordinaryFirst&&count===3){
          expect(message).toContain("全部 3 份普通备份");
          expect(message).toContain("不含联系人智能关联的私有学习数据");
          expect(message).toContain("将保留 5 份：历史 MCP 5 份");
        }
      }
    }
    expect(backupCleanupMessage(mcp)).not.toContain("警告");
  });

  it("keeps the backend order for ties and a pinned import and distinguishes protection from ordinary saves",()=>{
    const imported=regular("import",2);
    const files=[...mcp.slice(0,2),regular("before-migration",2),regular("before-restore",2),
      backup("unknown.db"),regular("auto",2),ordinary[0],imported];
    expect(prioritizeBackups(files,imported.path)[0]).toBe(imported);
    const message=backupCleanupMessage(files)!;
    expect(message).toContain("将没有可识别的自动或手动备份");
    expect(message).not.toContain("只剩历史 MCP");
    expect(message).toContain("将保留 5 份：历史 MCP 2 份、迁移前保护 1 份、恢复前保护 1 份、来源未知 1 份");
    expect(message).toContain("预计删除 3 份：自动 1 份、手动 1 份、导入 1 份");
    expect(message).not.toContain(imported.path);
  });
});

describe("backup ux",()=>{
  it.each([".db",".db.gz",".DB.GZ"])("recognizes ordinary and protected %s files",extension=>{
    const kinds=["auto","manual-2","before-restore","before-migration","import-3"];
    expect(kinds.map(kind=>backupSource(backup("InLine-backup-20261218-103000-"+kind+extension))))
      .toEqual(["自动","手动","恢复前保护","迁移前保护","导入"]);
    expect(backupSource(backup("InLine-backup-20261218-103000-manual"+extension+".tmp"))).toBe("来源未知");
  });
  it("accounts for all visible bytes without counting imports or protected copies as manual",()=>{
    const names=["auto","manual-2","before-restore","before-migration","import","legacy"];
    const backups=names.map(kind=>backup("InLine-backup-20261218-103000-"+kind+".db"));
    backups.push(backup("C:\\backups\\mcp-created\\manual-mcp-123.db"),backup("user-auto.db"));
    expect(backups.map(backupSource)).toEqual(["自动","手动","恢复前保护","迁移前保护","导入","来源未知","历史 MCP","来源未知"]);
    const usage=backupUsage({backups,otherBytes:1016,otherFiles:1,incomplete:true,latest:null});
    expect(usage.total).toBe(1024);
    expect(usage.groups).toContainEqual(["来源未知",{count:2,bytes:2}]);
    expect(usage.groups).toContainEqual(["其他及临时文件",{count:1,bytes:1016}]);
    expect([0,1,1024,2404352,1024**3].map(backupSize)).toEqual(["0 B","1 B","1.0 KiB","2.29 MiB","1.00 GiB"]);
  });
  it("pins a newly imported backup without duplicating it",()=>{
    const values=prioritizeBackups([backup("old"),backup("import"),backup("import")],"import");
    expect(values.map(value=>value.path)).toEqual(["import","old"]);
  });

  it("recommends upgrading for a newer backup schema",()=>{
    const guidance=backupFailureGuidance("该备份来自更高版本的 In Line，请先升级软件","import");
    expect(guidance.reason).toContain("更高版本");
    expect(guidance.recommendation).toContain("升级");
  });

  it("keeps an imported backup available after a restore failure",()=>{
    const guidance=backupFailureGuidance(new Error("数据库正忙，请稍后重试"),"restore");
    expect(guidance.reason).toBe("数据库正忙，请稍后重试");
    expect(guidance.recommendation).toContain("备份文件已保留在列表中");
    expect(guidance.recommendation).toContain("重试恢复");
  });

  it("translates sqlite invalid-database errors into actionable guidance",()=>{
    const guidance=backupFailureGuidance("file is not a database","import");
    expect(guidance.reason).toBe("所选文件不是有效的 In Line 数据库备份");
    expect(guidance.recommendation).toContain("完整 .db 或 .db.gz 备份");
    expect(guidance.recommendation).toContain("-wal");
  });
});
