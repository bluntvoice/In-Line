import { useEffect, useMemo, useState, type FormEvent, type KeyboardEvent } from "react";
import { AlertTriangle, Check, X } from "lucide-react";
import type { LegalTask, MasterData, Priority, TaskInput, TaskStatus, Workload } from "../types";
import { api } from "../api";
import { confirmAction } from "../lib/confirm-action";
import { dateOnly, isDeferredStatus } from "../lib/task-utils";
import { scheduleConfirmation,validatePlannedDate } from "../lib/scheduling";
import { useContactAssociationForm } from "../lib/contact-association-hook";
import ComboInput from "./ComboInput";
import DeadlinePicker from "./DeadlinePicker";
import MultiContactInput from "./MultiContactInput";

interface Props {
  task: LegalTask | null;
  masters: MasterData;
  commonDepartments: string[];
  commonContacts: string[];
  onClose: () => void;
  onSaved: () => void;
  onCompleteRequested?: (task: LegalTask) => Promise<void>;
}

type MasterKind = "department" | "task_type" | "contact";
const clearsUrgentStatus = (status: TaskStatus) => status === "completed" || isDeferredStatus(status);

const emptyTask = (defaultTaskType: string): TaskInput => ({
  plannedDate:dateOnly(),
  department: "",
  departments: [],
  contact: "",
  contacts: [],
  taskType: defaultTaskType,
  title: "",
  details: "",
  status: "pending",
  priority: "normal",
  workload: "standard",
  isUrgent: false,
  urgentRequester: "",
  urgentReason: "",
  requestedDeadline: null,
  requestedDeadlineLabel: null,
  internalNotes: ""
});

function toInput(task: LegalTask | null, defaultTaskType: string): TaskInput {
  if (!task) return emptyTask(defaultTaskType);
  return {
    id: task.id,
    plannedDate:task.plannedDate||task.ticketDate,
    department: task.department,
    departments: task.departments?.length ? task.departments : [task.department].filter(Boolean),
    contact: task.contact,
    contacts: task.contacts?.length ? task.contacts : [task.contact].filter(Boolean),
    taskType: task.taskType,
    title: task.title,
    details: task.details,
    status: task.status,
    priority: task.priority,
    workload: task.workload,
    isUrgent: task.isUrgent && !clearsUrgentStatus(task.status),
    urgentRequester: task.urgentRequester,
    urgentReason: task.urgentReason,
    requestedDeadline: task.requestedDeadline,
    requestedDeadlineLabel: task.requestedDeadlineLabel,
    internalNotes: task.internalNotes
  };
}

export default function TaskForm({ task, masters, commonDepartments, commonContacts, onClose, onSaved, onCompleteRequested }: Props) {
  const [form, setForm] = useState<TaskInput>(() => toInput(task, masters.taskTypes[0] ?? ""));
  const association = useContactAssociationForm(form.contacts, form.departments, task ? "original" : "manual");
  const close = () => { association.cancel(); onClose(); };
  const [localMasters, setLocalMasters] = useState(masters);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    setLocalMasters(masters);
    if (!task) {
      setForm((current) => current.taskType ? current : { ...current, taskType: masters.taskTypes[0] ?? "" });
    }
  }, [masters, task]);
  const title = task ? `编辑 ${task.permanentNumber}` : "新增取号";
  const quickDepartments = useMemo(() => [...new Set(commonDepartments)].slice(0, 3), [commonDepartments]);
  const quickContacts = useMemo(() => [...new Set(commonContacts)].slice(0, 3), [commonContacts]);

  const update = <K extends keyof TaskInput>(key: K, value: TaskInput[K]) => {
    setForm((current) => ({ ...current, [key]: value }));
  };
  const updateStatus = (status: TaskStatus) => {
    setForm((current) => ({
      ...current,
      status,
      isUrgent: clearsUrgentStatus(status) ? false : current.isUrgent
    }));
  };
  const removeMaster = async (kind: MasterKind, name: string) => {
    setError("");
    try {
      setLocalMasters(await api.deleteMaster(kind, name));
      if (kind !== "task_type") association.removeOption(kind, name);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  };
  const moveMaster = async (kind: "department" | "task_type", name: string, direction: "up" | "down") => {
    setError("");
    try {
      setLocalMasters(await api.moveMaster(kind, name, direction));
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  };

  const submit = async (event?: FormEvent,forcePlan=false) => {
    event?.preventDefault();
    const terminal=Boolean(task&&(task.archivedAt||["completed","archived"].includes(task.status)));
    const effectiveForm=terminal&&(forcePlan||form.plannedDate!==(task?.plannedDate||task?.ticketDate))?{...form,requestedDeadline:null,requestedDeadlineLabel:null}:form;
    const planError=validatePlannedDate(effectiveForm,task);
    if(planError){setError(planError);return;}
    const confirmation=task?scheduleConfirmation(task,effectiveForm,dateOnly(),forcePlan):null;
    if(confirmation&&!await confirmAction(confirmation,"保存新计划"))return;
    const selection = association.beginSave();
    if (!selection) return;
    const submitted = {
      ...effectiveForm,
      confirmScheduleChange: Boolean(confirmation),
      contacts: selection.contacts,
      contact: selection.contacts.join("、"),
      departments: selection.departments,
      department: selection.departments.join("、"),
    };
    setSaving(true);
    setError("");
    try {
      if (!confirmation && task && form.status === "completed" && task.status !== "completed" && onCompleteRequested) {
        const saved = await api.saveTask({ ...submitted, status: task.status }, selection.pauses, selection.automaticDepartments);
        await onCompleteRequested(saved);
      } else {
        await api.saveTask(submitted, selection.pauses, selection.automaticDepartments);
      }
      onSaved();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      association.finishSave();
      setSaving(false);
    }
  };

  const enterToSave = (event: KeyboardEvent<HTMLFormElement>) => {
    if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
    const target = event.target as HTMLElement;
    if (target.tagName === "TEXTAREA" || target.tagName === "BUTTON" || (target as HTMLInputElement).type === "datetime-local") return;
    event.preventDefault();
    void submit();
  };

  return (
    <div className="modal-layer" role="presentation" onMouseDown={(event) => event.target === event.currentTarget && close()}>
      <section className="task-form-panel" role="dialog" aria-modal="true" aria-labelledby="task-form-title">
        <header className="form-header">
          <div><span className="form-kicker">事项登记</span><h2 id="task-form-title">{title}</h2></div>
          <button className="icon-button" onClick={close} aria-label="关闭"><X size={18} /></button>
        </header>

        <form onSubmit={submit} onKeyDown={enterToSave}>
          {error && <div className="form-error"><AlertTriangle size={15} />{error}</div>}
          <div className="form-grid">
            <label className="paired-control-field">
              <span>部门 / 团队 *</span>
              <MultiContactInput values={association.departments} options={localMasters.departments} commonOptions={quickDepartments} itemLabel="部门 / 团队" placeholder="输入或选择部门 / 团队"
                onChange={association.changeDepartment} onDelete={(value) => removeMaster("department", value)} />
              {association.automaticDepartments.length > 0 && <small className="contact-association-hint" role="status">已根据历史使用习惯自动填入</small>}
            </label>
            <label className="paired-control-field">
              <span>对接人 *</span>
              <MultiContactInput values={association.contacts} options={localMasters.contacts} commonOptions={quickContacts}
                onChange={association.changeContact}
                onDelete={(value) => removeMaster("contact", value)} />
            </label>
            <label className="paired-control-field">
              <span>事项类型 *</span>
              <ComboInput value={form.taskType} options={localMasters.taskTypes} onChange={(value) => update("taskType", value)} onDelete={(value) => removeMaster("task_type", value)} onMove={(value, direction) => moveMaster("task_type", value, direction)} placeholder="输入或选择事项类型" />
            </label>
            <label className="paired-control-field">
              <span>优先级</span>
              <select value={form.priority} onChange={(event) => update("priority", event.target.value as Priority)}>
                <option value="normal">普通</option><option value="elevated">较急</option><option value="urgent">紧急</option><option value="critical">重大紧急</option>
              </select>
            </label>
            <label className="paired-control-field">
              <span>加入日期 *</span>
              <input type="date" required min={task&&form.plannedDate===(task.plannedDate||task.ticketDate)&&form.plannedDate<dateOnly()?form.plannedDate:dateOnly()} value={form.plannedDate??dateOnly()} onChange={event=>update("plannedDate",event.target.value)}/>
              {task&&(task.archivedAt||["completed","archived"].includes(task.status))&&<button type="button" className="button secondary small" onClick={()=>void submit(undefined,true)}>重新激活并应用加入日期</button>}
            </label>
            <label className="paired-control-field">
              <span>要求完成时间</span>
              <DeadlinePicker value={form.requestedDeadline} label={form.requestedDeadlineLabel} onChange={(value, label) => setForm((current) => ({ ...current, requestedDeadline: value, requestedDeadlineLabel: label }))} />
            </label>
            <label className="span-2">
              <span>事项标题 *</span>
              <input maxLength={100} value={form.title} onChange={(event) => update("title", event.target.value)} placeholder="一句话说明要处理的事项" />
            </label>
            <label className="span-2">
              <span>事件详情</span>
              <textarea rows={3} value={form.details} onChange={(event) => update("details", event.target.value)} placeholder="选填：补充背景、具体要求、关键时间点或现有材料" />
            </label>
            <label>
              <span>当前状态</span>
              <select value={form.status} onChange={(event) => updateStatus(event.target.value as TaskStatus)}>
                <option value="pending">待处理</option><option value="processing">处理中</option><option value="waiting_materials">待补充材料</option><option value="waiting_confirmation">待内部确认</option><option value="waiting_counterparty_confirmation">待对方确认</option><option value="paused">已暂停</option><option value="processed">已处理</option><option value="completed">已完成</option><option value="cancelled">已取消</option>{task?.status==="archived"&&<option value="archived">已归档</option>}
              </select>
            </label>
            <label>
              <span>预计工作量</span>
              <select value={form.workload} onChange={(event) => update("workload", event.target.value as Workload)}>
                <option value="simple">简单</option><option value="standard">一般</option><option value="complex">复杂</option><option value="major">重大</option>
              </select>
            </label>
            <label className="urgent-check"><input type="checkbox" checked={form.isUrgent} disabled={clearsUrgentStatus(form.status)} onChange={(event) => update("isUrgent", event.target.checked)} /><span>标记为加急事项</span></label>
            {form.isUrgent && <div className="urgent-fields span-2">
              <label><span>加急申请人 *</span><input value={form.urgentRequester} onChange={(event) => update("urgentRequester", event.target.value)} /></label>
              <label><span>加急原因 *</span><input value={form.urgentReason} onChange={(event) => update("urgentReason", event.target.value)} /></label>
            </div>}
            <label className="span-2"><span>内部备注</span><textarea rows={2} value={form.internalNotes} onChange={(event) => update("internalNotes", event.target.value)} placeholder="记录判断、风险或后续计划，仅保存在本机" /></label>
          </div>
          <footer className="form-actions">
            <span className="keyboard-hint">Tab 依次填写 · 时间选择后请点“确认”</span>
            <div><button type="button" className="button secondary" onClick={close}>取消</button><button className="button primary" disabled={saving}><Check size={16} />{saving ? "保存中" : task ? "保存修改" : "保存并取号"}</button></div>
          </footer>
        </form>
      </section>
    </div>
  );
}
