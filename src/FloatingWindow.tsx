import { useEffect,useMemo,useState } from "react";
import { ArrowDown,ArrowUp,ClockAlert,Copy,ExternalLink,Grip,Maximize2,Minimize2,Plus,X } from "lucide-react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api } from "./api";
import { checkInstallerMaintenance } from "./lib/installer-maintenance";
import type { LegalTask } from "./types";
import { displayTicket,isOverdue,visibleQueueTasks } from "./lib/task-utils";
import { isMiniFloatingHeight } from "./lib/floating-window";
import StatusBadge from "./components/StatusBadge";
import TaskContextMenu,{type ContextAction} from "./components/TaskContextMenu";
import TaskTicketColorDialog from "./components/TaskTicketColorDialog";
import TicketNumber from "./components/TicketNumber";
import SubtaskProgressControl from "./components/SubtaskProgressControl";
import { groupSubtasks } from "./lib/subtask-progress";

export default function FloatingWindow(){
  useEffect(() => checkInstallerMaintenance("floating"), []);
  const [tasks,setTasks]=useState<LegalTask[]>([]);const [structureTasks,setStructureTasks]=useState<LegalTask[]>([]);const [mini,setMini]=useState(()=>isMiniFloatingHeight(window.innerHeight));const [message,setMessage]=useState("");const [menu,setMenu]=useState<{task:LegalTask;x:number;y:number}|null>(null);
  const [loading,setLoading]=useState(true);const [loadError,setLoadError]=useState("");
  const [ticketColorTask,setTicketColorTask]=useState<LegalTask|null>(null);
  const refresh=async()=>{
    setLoading(true);setLoadError("");
    try{const data=await api.bootstrap();setTasks(visibleQueueTasks(data.queue));setStructureTasks([...data.queue,...data.archive,...data.trash]);}
    catch(error){setLoadError(error instanceof Error?error.message:String(error));}
    finally{setLoading(false);}
  };
  useEffect(()=>{void refresh();return api.onDataChanged(()=>void refresh());},[]);
  useEffect(()=>{
    const syncMode=()=>setMini(isMiniFloatingHeight(window.innerHeight));
    window.addEventListener("resize",syncMode);
    syncMode();
    return()=>window.removeEventListener("resize",syncMode);
  },[]);
  const toast=(text:string)=>{setMessage(text);window.setTimeout(()=>setMessage(""),1600);};
  const copy=async(task:LegalTask)=>{try{await api.copyTicketImage(task);toast("已复制："+displayTicket(task));}catch(error){toast("复制失败："+String(error));}};
  const openDetails=async(task:LegalTask)=>{try{await api.openTaskAction(task.id,"view");}catch(error){toast("无法打开事项："+String(error));}};
  const move=async(event:React.MouseEvent,task:LegalTask,direction:"up"|"down")=>{
    event.stopPropagation();
    try{await api.moveTask(task.id,direction);}
    catch(error){toast("调整失败："+String(error));}
  };
  const action=async(value:ContextAction)=>{
    if(value.type==="ticketColor"){setTicketColorTask(value.task);return;}
    if(["view","edit","status","urgent"].includes(value.type)){
      await api.openTaskAction(value.task.id,value.type as "view"|"edit"|"status"|"urgent");
      return;
    }
    if(value.type==="addSubtask"){await api.openTaskAction(value.task.id,"addSubtask");return;}
    if(value.type==="process")await api.processRound(value.task.id);
    if(value.type==="complete"){await api.openTaskAction(value.task.id,"complete");return;}
    if(value.type==="enqueue"||value.type==="reopen"){
      await api.openTaskAction(value.task.id,"view");toast("请在事项详情中确认是否继承截止时间");return;
    }
    if(value.type==="delete")await api.deleteTask(value.task.id);
    if(value.type==="restore")await api.restoreTask(value.task.id);
    toast("操作已完成");
  };
  const resize=async(value:boolean)=>{
    // Reserve 12 px on every side for the CSS shadow while keeping the
    // visible floating content at 420 × 540 (or 420 × 48 in mini mode).
    await api.resizeFloating(value);
    setMini(value);
  };
  const startDrag=(event:React.MouseEvent<HTMLElement>)=>{
    if(event.button!==0)return;
    event.preventDefault();
    void getCurrentWindow().startDragging();
  };
  const startBlankDrag=(event:React.MouseEvent<HTMLElement>)=>{
    if(event.target===event.currentTarget)startDrag(event);
  };
  const firstTask=tasks[0];
  const taskById=useMemo(()=>new Map(structureTasks.map(task=>[task.id,task])),[structureTasks]);
  const subtasksByParent=useMemo(()=>groupSubtasks(structureTasks),[structureTasks]);
  const toggleSubtaskCompletion=async(task:LegalTask)=>{
    if(task.status==="completed"){await api.setTaskStatus(task.id,"pending");toast("已取消完成并重新加入今日队列");return;}
    await api.openTaskAction(task.id,"complete");
  };
  const toolbar=<header className="floating-toolbar">
    <button className="floating-drag-handle" onMouseDown={startDrag} title="拖动悬浮窗" aria-label="拖动悬浮窗"><Grip size={16}/></button>
    <div className="floating-toolbar-content">
      {mini?(firstTask?<button className="mini-main" onClick={()=>void copy(firstTask)}><TicketNumber task={firstTask}/><strong>{firstTask.title}</strong>{firstTask.isUrgent?<span className="mini-urgent">加急</span>:<StatusBadge status={firstTask.status} overdue={isOverdue(firstTask)}/>}</button>:<span className="mini-empty" onMouseDown={startDrag}>{loadError?"队列载入失败":loading?"正在载入…":"目前没有排队事项"}</span>):<div className="floating-brand" onMouseDown={startDrag}><img src="/inline-mark.svg" alt=""/><strong>In Line</strong><span>{tasks.length} 项</span></div>}
    </div>
    <div className="floating-window-actions">
      <button className="float-icon" onClick={()=>void api.showMain()} title="打开主界面"><ExternalLink size={15}/></button>
      <button className="float-icon" onClick={()=>void resize(!mini)} title={mini?"展开悬浮窗":"迷你模式"}>{mini?<Maximize2 size={15}/>:<Minimize2 size={15}/>}</button>
      <button className="float-icon" onClick={()=>void api.toggleFloating()} title="隐藏"><X size={15}/></button>
    </div>
  </header>;

  if(mini){
    return <div className="floating-mini">{toolbar}{message&&<span className="float-toast">{message}</span>}</div>;
  }
  return <div className="floating-expanded">
    {toolbar}
    {ticketColorTask&&<TaskTicketColorDialog task={ticketColorTask} onClose={()=>setTicketColorTask(null)} onSaved={()=>toast("已保存事项编号配色")}/>}
    <div className="floating-list" onMouseDown={startBlankDrag}>{loadError?<div className="floating-error" role="alert"><strong>队列载入失败</strong><p>{loadError}</p><button onClick={()=>void refresh()}>重新载入</button></div>:tasks.slice(0,12).map((task,index)=>{const taskOverdue=isOverdue(task);const parent=task.parentTaskId===null?null:taskById.get(task.parentTaskId)??null;const subtasks=subtasksByParent.get(task.id)??[];const canMoveUp=index>0&&isOverdue(tasks[index-1])===taskOverdue;const canMoveDown=index<tasks.length-1&&isOverdue(tasks[index+1])===taskOverdue;return <article key={task.id} className={`floating-card${task.isUrgent?" urgent":""}${taskOverdue?" overdue":""}`} onClick={()=>void openDetails(task)} onContextMenu={event=>{event.preventDefault();setMenu({task,x:event.clientX,y:event.clientY});}}>
      <TicketNumber task={task}/><div className="floating-copy"><div className="floating-title-line"><strong title={task.title}>{task.title}</strong>{subtasks.length>0&&<SubtaskProgressControl parent={task} subtasks={subtasks} onOpenTask={child=>void openDetails(child)} onAddSubtask={value=>void api.openTaskAction(value.id,"addSubtask").catch(error=>toast(String(error)))} onToggleCompletion={toggleSubtaskCompletion}/>}</div><span className={parent?"floating-parent-line":undefined}>{parent?<><button type="button" title={parent.title} onClick={event=>{event.stopPropagation();void openDetails(parent);}}>所属：{parent.title}</button>{(parent.archivedAt||parent.status==="archived")&&<em>已归档</em>}</>:<>{task.department} · {task.contact}</>}{isOverdue(task)&&<i className="floating-overdue"><ClockAlert size={11}/>已逾期</i>}{task.isImportConflict&&<i className="floating-conflict">导入冲突</i>}</span></div>
      <div className="float-row-actions"><button onClick={event=>{event.stopPropagation();void copy(task);}} title="复制"><Copy size={15}/></button><button disabled={!canMoveUp} onClick={event=>void move(event,task,"up")} title="上移"><ArrowUp size={15}/></button><button disabled={!canMoveDown} onClick={event=>void move(event,task,"down")} title="下移"><ArrowDown size={15}/></button></div>
    </article>})}{!loadError&&!loading&&!tasks.length&&<div className="floating-empty" onMouseDown={startDrag}><img src="/inline-mark.svg" alt=""/><p>目前没有排队事项</p></div>}</div>
    <footer className="floating-footer" onMouseDown={startBlankDrag}><button onClick={()=>void api.requestNewTask().catch(error=>toast("无法新增："+String(error)))}><Plus size={15}/>新增取号</button><span>单击查看详情 · 右键管理</span></footer>{menu&&<TaskContextMenu {...menu} view="queue" onAction={value=>void action(value).catch(error=>toast(String(error)))} onClose={()=>setMenu(null)}/>} {message&&<div className="float-toast expanded">{message}</div>}
  </div>;
}
