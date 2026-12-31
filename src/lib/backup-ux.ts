import type { BackupInfo,BackupOverview } from "../types";

// A filename describes a source, never whether a backup was successfully created.
export function backupSource(file:BackupInfo){
  if(/(?:^|[\\/])mcp-created[\\/][^\\/]+$/i.test(file.path))return "历史 MCP";
  const kind=/^InLine-backup-\d{8}-\d{6}-(auto|manual|import|before-migration|before-restore)(?:-\d+)?\.db(?:\.gz)?$/i.exec(file.name)?.[1]?.toLowerCase();
  switch(kind){
    case "auto":return "自动";
    case "manual":return "手动";
    case "before-migration":return "迁移前保护";
    case "before-restore":return "恢复前保护";
    case "import":return "导入";
    default:return "来源未知";
  }
}

export function backupSize(bytes:number){
  if(bytes<1024)return bytes+" B";
  if(bytes<1024**2)return (bytes/1024).toFixed(1)+" KiB";
  if(bytes<1024**3)return (bytes/1024**2).toFixed(2)+" MiB";
  return (bytes/1024**3).toFixed(2)+" GiB";
}

// Use list_backups order directly. An imported file may be pinned only in the UI.
export function backupCleanupMessage(files:BackupInfo[]){
  if(files.length<=5)return null;
  const kept=files.slice(0,5).map(backupSource);
  const removed=files.slice(5).map(backupSource);
  const describe=(sources:string[])=>{
    const counts=new Map<string,number>();
    for(const source of sources)counts.set(source,(counts.get(source)??0)+1);
    return [...counts].map(([source,count])=>source+" "+count+" 份").join("、");
  };
  const ordinary=removed.filter(source=>source!=="历史 MCP").length;
  const isRegular=(source:string)=>source==="自动"||source==="手动";
  const lines:string[]=[];
  if(ordinary>0&&kept.every(source=>source==="历史 MCP")){
    lines.push("警告：全部 "+ordinary+" 份普通备份都将被删除！",
      "清理后只剩历史 MCP 备份，不含联系人智能关联的私有学习数据。","");
  }else if(removed.some(isRegular)&&!kept.some(isRegular)){
    lines.push("警告：清理后将没有可识别的自动或手动备份。","");
  }
  lines.push("当前共 "+files.length+" 份，按文件修改时间保留最近 5 份。",
    "将保留 5 份："+describe(kept),
    "预计删除 "+removed.length+" 份："+describe(removed),"",
    "已删除的备份无法恢复。当前事项数据和外部原文件不受影响。是否继续清理？");
  return lines.join("\n");
}

export function backupUsage(scan:BackupOverview){
  const groups=new Map<string,{count:number;bytes:number}>();
  let total=scan.otherBytes;
  for(const file of scan.backups){
    const source=backupSource(file);
    const group=groups.get(source)??{count:0,bytes:0};
    group.count++;
    group.bytes+=file.size;
    total+=file.size;
    groups.set(source,group);
  }
  if(scan.otherFiles)groups.set("其他及临时文件",{count:scan.otherFiles,bytes:scan.otherBytes});
  return {total,groups:[...groups]};
}

export type BackupFailureStage="import"|"restore";

export interface BackupFailureGuidance{
  reason:string;
  recommendation:string;
}

export function prioritizeBackups(values:BackupInfo[],pinnedPath:string|null){
  const unique=[...new Map(values.map(value=>[value.path,value])).values()];
  if(!pinnedPath)return unique;
  return unique.sort((left,right)=>Number(right.path===pinnedPath)-Number(left.path===pinnedPath));
}

export function backupFailureGuidance(error:unknown,stage:BackupFailureStage):BackupFailureGuidance{
  const reason=(error instanceof Error?error.message:String(error||"未知错误")).replace(/^Error:\s*/i,"").trim()||"未知错误";
  const normalizedReason=reason.toLowerCase();
  const common=stage==="restore"?"备份文件已保留在列表中，当前数据没有被覆盖。":"当前数据没有被改变。";
  if(reason.includes("更高版本"))return{reason,recommendation:`${common} 请先将 In Line 升级到与备份相同或更高的正式版本，再重新导入。`};
  if(reason.includes("版本过旧"))return{reason,recommendation:`${common} 请先用生成该备份的旧版 In Line 打开并完成数据库升级，再重新备份。`};
  if(reason.includes("校验失败")||normalizedReason.includes("integrity")||normalizedReason.includes("database disk image is malformed"))return{reason:"备份数据库已损坏或完整性校验未通过",recommendation:`${common} 请改用同一台旧电脑上的另一份手动或自动备份；不要继续删除现有数据。`};
  if(reason.includes("不是有效")||reason.includes(".db 格式")||reason.includes(".db.gz 格式")||normalizedReason.includes("not a database"))return{reason:"所选文件不是有效的 In Line 数据库备份",recommendation:`${common} 请选择由 In Line 生成的完整 .db 或 .db.gz 备份，不要选择 -wal、-shm 或改名后的其他文件。`};
  if(reason.includes("找不到")||reason.includes("无法打开"))return{reason,recommendation:`${common} 请先把备份复制到本机普通文件夹，确认文件未被微信、网盘或其他程序占用后重试。`};
  if(reason.includes("正忙")||reason.includes("locked")||reason.includes("busy"))return{reason,recommendation:`${common} 请关闭其他 In Line 窗口及占用数据库的程序，等待几秒后点击“重试恢复”。`};
  if(reason.includes("只能恢复"))return{reason,recommendation:`${common} 请重新使用“导入并恢复”选择外部备份，不要直接移动列表中的文件。`};
  return{reason,recommendation:`${common} 建议先保留原备份并重新打开软件再试；如仍失败，请记录此原因并提供备份文件进行检查。`};
}
