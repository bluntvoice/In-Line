import {describe,expect,it} from "vitest";
import type {BackupInfo} from "../types";
import {backupFailureGuidance,backupSize,backupSource,backupUsage,prioritizeBackups} from "./backup-ux";

const backup=(path:string):BackupInfo=>({name:path,path,size:1,modifiedAt:"2026-09-07T00:00:00Z"});

describe("backup ux",()=>{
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
    expect(guidance.recommendation).toContain("完整 .db 备份");
    expect(guidance.recommendation).toContain("-wal");
  });
});
