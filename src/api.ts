import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { Image } from "@tauri-apps/api/image";
import { writeImage,writeText } from "@tauri-apps/plugin-clipboard-manager";
import type { ArchiveTaskInput,ArchiveTaskResult,BackupInfo,BackupOverview,BackupMergeResult,BootstrapData,CompleteTaskInput,CompleteTaskResult,CreateSubtaskInput,DeleteTaskInput,DeleteTaskResult,LegalTask,MasterData,MergeTaskInput,MoveDirection,QueueInput,ReorderSubtasksInput,StatisticsDetail,StatisticsResult,SubtaskCompletionState,TaskInput,TaskLog,TaskStatus,TaskUiAction,TaskView,TaskWorkEvent,TicketSnapshot,UpdateCheckResponse,UpdateProgress,WorkCalendarResult } from "./types";
import { renderTicketPng,renderTicketRgba,warmTicketRenderer } from "./lib/ticket-image";
import type {McpAuditState} from "./lib/mcp-audit";
import type { ContactPauseRequest, ContactSuggestion } from "./lib/contact-association-form";

let pngImageSupported=true;

if(typeof window!=="undefined"){
  const warmup=()=>{void warmTicketRenderer().catch(()=>undefined);};
  if("requestIdleCallback" in window)window.requestIdleCallback(warmup,{timeout:1500});
  else globalThis.setTimeout(warmup,0);
}

const withTimeout=<T>(request:Promise<T>,label:string,timeoutMs=12000)=>new Promise<T>((resolve,reject)=>{
  const timer=window.setTimeout(()=>reject(new Error(`${label}超时，请重新载入；如仍失败，请确认旧版程序已退出。`)),timeoutMs);
  request.then(value=>{
    window.clearTimeout(timer);
    resolve(value);
  },error=>{
    window.clearTimeout(timer);
    reject(error);
  });
});

export const api={
  bootstrap:()=>withTimeout(invoke<BootstrapData>("bootstrap"),"队列初始化"),
  needsTimelineUpgradeNotice:()=>invoke<boolean>("needs_timeline_upgrade_notice"),
  listSystemFonts:()=>invoke<import("./types").SystemFont[]>("list_system_fonts"),
  getUIFontSelection:()=>invoke<import("./types").UiFontSelection>("get_ui_font_selection"),
  getUIScale:()=>invoke<string>("get_ui_scale"),
  getRecommendedFontStatus:()=>invoke<import("./types").RecommendedFontProgress>("get_recommended_font_status"),
  downloadRecommendedFont:()=>invoke<void>("download_recommended_font"),
  onRecommendedFontProgress:(callback:(progress:import("./types").RecommendedFontProgress)=>void)=>{
    let dispose:(()=>void)|undefined,disposed=false;
    void listen<import("./types").RecommendedFontProgress>("recommended-font-progress",event=>callback(event.payload)).then(value=>{if(disposed)value();else dispose=value;});
    return()=>{disposed=true;dispose?.();};
  },
  getTicketColors:()=>invoke<string|null>("get_ticket_colors"),
  listTasks:(view:TaskView)=>withTimeout(invoke<LegalTask[]>("list_tasks",{view}),"队列载入"),
  saveTask:(task:TaskInput,pauses:ContactPauseRequest[]=[],automaticDepartments:string[]=[])=>
    invoke<LegalTask>("save_associated_task",{task,pauses,automaticDepartments}),
  suggestContactDepartments:(contact:string)=>invoke<ContactSuggestion>("suggest_contact_departments",{contact}),
  setContactAssociationEnabled:(enabled:boolean)=>invoke<void>("set_contact_association_enabled",{enabled}),
  observeContactAssociationEnabled:(callback:(enabled:boolean)=>void)=>{
    let dispose:(()=>void)|undefined,disposed=false,eventReceived=false;
    const subscribed = listen<boolean>("contact-association-enabled-changed",event=>{
      eventReceived=true;
      if(!disposed)callback(event.payload);
    }).then(unlisten=>{if(disposed)unlisten();else dispose=unlisten;});
    void subscribed.catch(()=>undefined).then(()=>{
      if(disposed)return;
      return invoke<boolean>("contact_association_enabled").then(enabled=>{
        if(!disposed&&!eventReceived)callback(enabled);
      });
    }).catch(()=>undefined);
    return()=>{disposed=true;dispose?.();};
  },
  onQuickAddClosed:(callback:()=>void)=>{
    let dispose:(()=>void)|undefined,disposed=false;
    void listen("quick-add-closed",callback).then(unlisten=>{
      if(disposed)unlisten();else dispose=unlisten;
    }).catch(()=>undefined);
    return()=>{disposed=true;dispose?.();};
  },
  closeQuickAdd:()=>invoke<void>("close_quick_add"),
  setTaskTicketColor:(id:number,color:string|null)=>invoke<void>("set_task_ticket_color",{id,color}),
  createSubtask:(input:CreateSubtaskInput,pauses:ContactPauseRequest[]=[],automaticDepartments:string[]=[])=>
    invoke<LegalTask>("create_associated_subtask",{input,pauses,automaticDepartments}),
  setTaskStatus:(id:number,status:TaskStatus)=>invoke<void>("set_task_status",{id,status}),
  setTaskUrgent:(id:number,isUrgent:boolean,requester:string,reason:string)=>invoke<void>("set_task_urgent",{id,isUrgent,requester,reason}),
  moveTask:(id:number,direction:MoveDirection)=>invoke<void>("move_task",{id,direction}),
  deleteTask:(id:number)=>invoke<void>("delete_task",{id}),
  restoreTask:(id:number)=>invoke<void>("restore_task",{id}),
  permanentlyDeleteTasks:(ids:number[])=>invoke<number>("permanently_delete_tasks",{ids}),
  emptyTrash:()=>invoke<number>("empty_trash"),
  archiveTask:(id:number)=>invoke<void>("archive_task",{id}),
  mergeTasks:(input:MergeTaskInput)=>invoke<void>("merge_tasks",{input}),
  resolveImportConflict:(id:number)=>invoke<void>("resolve_import_conflict",{id}),
  listParentTaskCandidates:(taskId:number)=>invoke<LegalTask[]>("list_parent_task_candidates",{taskId}),
  listSubtasks:(parentTaskId:number)=>invoke<LegalTask[]>("list_subtasks",{parentTaskId}),
  setParentTask:(taskId:number,parentTaskId:number|null)=>invoke<void>("set_parent_task",{taskId,parentTaskId}),
  reorderSubtasks:(input:ReorderSubtasksInput)=>invoke<void>("reorder_subtasks",{input}),
  getSubtaskCompletionState:(taskId:number)=>invoke<SubtaskCompletionState|null>("get_subtask_completion_state",{taskId}),
  completeTask:(input:CompleteTaskInput)=>invoke<CompleteTaskResult>("complete_task",{input}),
  archiveTaskGroup:(input:ArchiveTaskInput)=>invoke<ArchiveTaskResult>("archive_task_group",{input}),
  deleteTaskGroup:(input:DeleteTaskInput)=>invoke<DeleteTaskResult>("delete_task_group",{input}),
  getLogs:(taskId:number)=>invoke<TaskLog[]>("get_logs",{taskId}),
  getWorkEvents:(taskId:number)=>invoke<TaskWorkEvent[]>("get_work_events",{taskId}),
  voidWorkEvent:(id:number,confirmHistoricalImpact=false)=>invoke<void>("void_work_event",{id,confirmHistoricalImpact}),
  processRound:(id:number)=>invoke<void>("process_round",{id}),
  completeRound:(id:number)=>invoke<void>("complete_round",{id}),
  enqueueTask:(input:QueueInput)=>invoke<void>("enqueue_task",{input}),
  reopenTask:(input:QueueInput)=>invoke<void>("reopen_task",{input}),
  getWorkCalendar:(start:string,end:string)=>invoke<WorkCalendarResult>("get_work_calendar",{start,end}),
  getStatistics:(start:string,end:string)=>invoke<StatisticsResult>("get_statistics",{start,end,timezoneOffsetMinutes:-new Date().getTimezoneOffset()}),
  getStatisticsDetails:(start:string,end:string,taskType:string)=>invoke<StatisticsDetail[]>("get_statistics_details",{start,end,taskType}),
  getStatisticsTrendDetails:(start:string,end:string,resultStatus:"processed"|"completed"|null)=>invoke<StatisticsDetail[]>("get_statistics_trend_details",{start,end,resultStatus}),
  addLog:(taskId:number,content:string)=>invoke<void>("add_log",{taskId,content}),
  updateLog:(logId:number,content:string)=>invoke<void>("update_log",{logId,content}),
  deleteLog:(logId:number)=>invoke<void>("delete_log",{logId}),
  addMaster:(kind:"department"|"task_type"|"contact",name:string)=>invoke<MasterData>("add_master",{kind,name}),
  deleteMaster:(kind:"department"|"task_type"|"contact",name:string)=>invoke<MasterData>("delete_master",{kind,name}),
  moveMaster:(kind:"department"|"task_type",name:string,direction:MoveDirection)=>invoke<MasterData>("move_master",{kind,name,direction}),
  listBackups:()=>invoke<BackupInfo[]>("list_backups"),
  backupOverview:()=>invoke<BackupOverview>("backup_overview"),
  createBackup:()=>invoke<BackupInfo|null>("create_backup"),
  importBackup:(path:string)=>invoke<BackupInfo>("import_backup",{path}),
  openBackupDirectory:()=>invoke<void>("open_backup_directory"),
  mcpConnectionGuide:()=>invoke<string>("mcp_connection_guide"),
  mcpFaultState:(filter:string)=>invoke<import("./lib/mcp-maintenance").FaultState>("mcp_fault_state",{filter}),
  mcpFaultAction:(id:string,action:string)=>invoke<void>("mcp_fault_action",{id,action}),
  mcpMaintenancePreview:(source:string,action:string,format:string,filter:string)=>invoke<import("./lib/mcp-maintenance").MaintenancePreview>("mcp_maintenance_preview",{source,action,format,filter}),
  mcpMaintenanceCancel:(nonce:string)=>invoke<void>("mcp_maintenance_cancel",{nonce}),
  mcpMaintenanceConfirm:(nonce:string,path:string|null)=>invoke<{saved?:boolean;removed?:number}>("mcp_maintenance_confirm",{nonce,path}),
  mcpAcknowledgeSensitiveNotice:()=>invoke<void>("mcp_acknowledge_sensitive_notice"),
  mcpSecurityState:()=>invoke<import("./lib/mcp-onboarding").McpSecurityState>("mcp_security_state"),
  mcpStorageState:()=>invoke<import("./lib/mcp-onboarding").McpStorageState>("mcp_storage_state"),
  mcpMigrateStorage:(expectedFileIdentity:string,confirmed:boolean)=>invoke<{sourcePreserved:boolean;clients:number;copiedFiles:number}>("mcp_migrate_storage",{expectedFileIdentity,confirmed}),
  mcpAuthorizationDiagnostic:(id:string|null)=>invoke<import("./lib/mcp-onboarding").McpAuthorizationDiagnostic>("mcp_authorization_diagnostic",{id}),
  mcpJobsState:()=>invoke<{items:{jobId:string;clientId:string;kind:string;state:string;finishedAt?:number|null;sourceSnapshotId?:string|null;progress:{processed:number;total:number};errorCode:string|null;rounds:{number:number;outcome:string|null}[];complete:boolean}[]}>("mcp_jobs_state"),
  mcpCacheState:()=>invoke<{cache:{bytes:number;entries:number;ttlSeconds:number;capacityBytes:number;capacityBypasses:number;sources:{snapshotId:string;computedAt:number;validationStatus:string}[]};health:{healthy:boolean;repairable:boolean;issues:string[]}}>("mcp_cache_state"),
  mcpClearCache:()=>invoke<{entriesRemoved:number;pagingSnapshotsRemoved:number;jobCheckpointsRemoved:number;auditRemoved:number;formalExportsRemoved:number}>("mcp_clear_cache"),
  mcpRebuildIndex:()=>invoke<{repaired:boolean}>("mcp_rebuild_index"),
  mcpCancelJob:(id:string)=>invoke<void>("mcp_cancel_job",{id}),
  mcpCleanupJobs:()=>invoke<{summariesRemoved:number;temporaryResultsCleared:number}>("mcp_cleanup_jobs"),
  mcpPrepareOnboarding:(args:{client:string;permissions:import("./lib/mcp-onboarding").McpPermissions;scope:import("./lib/mcp-onboarding").McpScope})=>invoke<import("./lib/mcp-onboarding").McpReceipt>("mcp_prepare_onboarding",{args}),
  mcpRotateOnboarding:(id:string)=>invoke<import("./lib/mcp-onboarding").McpReceipt>("mcp_rotate_onboarding",{id}),
  mcpReuseOnboarding:(id:string)=>invoke<import("./lib/mcp-onboarding").McpReceipt>("mcp_reuse_onboarding",{id}),
  mcpRevokeClient:(id:string)=>invoke<void>("mcp_revoke_client",{id}),
  mcpDeleteRevokedClient:(id:string)=>invoke<void>("mcp_delete_revoked_client",{id}),
  mcpUpdateClient:(id:string,permissions:import("./lib/mcp-onboarding").McpPermissions,scope:import("./lib/mcp-onboarding").McpScope)=>invoke<void>("mcp_update_client",{id,permissions,scope}),
  mcpSetGroups:(groups:import("./lib/mcp-onboarding").McpPermissions)=>invoke<void>("mcp_set_groups",{groups}),
  mcpSetPaused:(paused:boolean)=>invoke<void>("mcp_set_paused",{paused}),
  restoreBackup:(path:string)=>invoke<BackupMergeResult>("restore_backup",{path}),
  deleteBackup:(path:string)=>invoke<void>("delete_backup",{path}),
  cleanupBackups:(expected:BackupInfo[])=>invoke<import("./types").BackupCleanupResult>("cleanup_backups",{expected}),
  setSetting:(key:"show_deferred_in_queue"|"week_start_day"|"statistics_rate_mode"|"launch_at_login"|"ui_font_family"|"ui_scale"|"ticket_colors",value:boolean|string)=>invoke<void>("set_setting",{key,value:typeof value==="boolean"?(value?"true":"false"):value}),
  toggleFloating:()=>invoke<boolean>("toggle_floating"),
  getFloatingVisible:()=>invoke<boolean>("get_floating_visible"),
  setFloatingVisible:(visible:boolean)=>invoke<boolean>("set_floating_visible",{visible}),
  onFloatingVisibilityChanged:(callback:(visible:boolean)=>void)=>{
    let dispose:(()=>void)|undefined,disposed=false;
    void listen<boolean>("floating-visibility-changed",event=>callback(event.payload)).then(value=>{if(disposed)value();else dispose=value;}).catch(()=>undefined);
    return()=>{disposed=true;dispose?.();};
  },
  resizeFloating:(mini:boolean)=>invoke<void>("resize_floating",{mini}),
  showMain:()=>invoke<void>("show_main_window"),
  requestNewTask:()=>invoke<void>("request_new_task"),
  globalShortcutAvailable:()=>invoke<boolean>("global_shortcut_available"),
  setGlobalShortcut:(shortcut:string)=>invoke<void>("set_global_shortcut",{shortcut}),
  saveChartExport:(path:string,bytes:Uint8Array)=>invoke<void>("save_chart_export",{path,bytes:Array.from(bytes)}),
  checkForUpdate:()=>invoke<UpdateCheckResponse>("check_for_update"),
  getUpdateProgress:()=>invoke<UpdateProgress>("get_update_progress"),
  showUpdateProgress:()=>invoke<void>("show_update_progress"),
  hideUpdateProgress:()=>invoke<void>("hide_update_progress"),
  openTaskAction:(id:number,action:TaskUiAction["action"]|"archive"|"delete"|"restore")=>invoke<void>("open_task_action",{request:{id,action}}),
  getTask:(id:number)=>invoke<LegalTask>("copy_ticket_card",{id}),
  getVersion,
  copyText:(value:string)=>writeText(value),
  onDataChanged:(callback:()=>void)=>{
    let dispose:(()=>void)|undefined;
    let disposed=false;
    void listen("data-changed",callback).then((value)=>{
      if(disposed)value();else dispose=value;
    });
    return()=>{disposed=true;dispose?.();};
  },
  onNewTask:(callback:()=>void)=>{
    let dispose:(()=>void)|undefined;
    let disposed=false;
    void listen("new-task",callback).then((value)=>{
      if(disposed)value();else dispose=value;
    });
    return()=>{disposed=true;dispose?.();};
  },
  onTaskUiAction:(callback:(action:TaskUiAction)=>void)=>{
    let dispose:(()=>void)|undefined;
    let disposed=false;
    void listen<TaskUiAction>("task-ui-action",event=>callback(event.payload)).then((value)=>{
      if(disposed)value();else dispose=value;
    });
    return()=>{disposed=true;dispose?.();};
  },
  onUpdateProgress:(callback:(progress:UpdateProgress)=>void)=>{
    let dispose:(()=>void)|undefined;
    let disposed=false;
    void listen<UpdateProgress>("update-progress",event=>callback(event.payload)).then((value)=>{
      if(disposed)value();else dispose=value;
    });
    return()=>{disposed=true;dispose?.();};
  },
  copyTicketImage:async(taskOrId:LegalTask|number)=>{
    const id=typeof taskOrId==="number"?taskOrId:taskOrId.id;
    const snapshot=await invoke<TicketSnapshot>("ticket_snapshot",{id});
    let image:Image;
    if(pngImageSupported){
      try{
        image=await Image.fromBytes(await renderTicketPng(snapshot.task,snapshot.queueAhead));
      }catch{
        pngImageSupported=false;
        const rendered=await renderTicketRgba(snapshot.task,snapshot.queueAhead);
        image=await Image.new(rendered.rgba,rendered.width,rendered.height);
      }
    }else{
      const rendered=await renderTicketRgba(snapshot.task,snapshot.queueAhead);
      image=await Image.new(rendered.rgba,rendered.width,rendered.height);
    }
    try{
      await writeImage(image);
    }finally{
      await image.close();
    }
    return snapshot.task;
  },
  mcpAuditState:()=>invoke<McpAuditState>("mcp_audit_state"),
  mcpBatchState:()=>invoke<{batchLimit:number;pending:{id:number;clientId:string;request:{reason:string;operations:unknown[]};preview:{items:{taskId:number;differences:{field:string;before?:unknown;after?:unknown;taskId?:number}[]}[]};createdAt:string}[]}>("mcp_batch_state"),
  mcpSetBatchLimit:(value:number)=>invoke<void>("mcp_set_batch_limit",{value}),
  mcpResolveBatch:(requestId:number,approve:boolean)=>invoke("mcp_resolve_batch",{requestId,approve}),
  mcpResolveUndo:(requestId:number,approve:boolean)=>invoke("mcp_resolve_undo",{requestId,approve}),
  setLaunchAtLogin:(enabled:boolean)=>invoke<void>("set_launch_at_login",{enabled}),
  launchAtLogin:()=>invoke<boolean>("get_launch_at_login")
};
