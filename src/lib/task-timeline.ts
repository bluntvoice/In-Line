import type { TaskLog, TaskStatus } from "../types";
import { isDeferredStatus, localizeStatusText } from "./task-utils";

type TimelineEntry = { log: TaskLog; text: string };

const automaticTypes = new Set([
  "created", "updated", "queue", "status", "urgent", "work", "archived", "deleted", "merged",
  "relation", "restored", "import_conflict", "scheduled_created", "scheduled_reactivated",
  "schedule_changed", "scheduled_activated", "scheduled_late", "scheduled_early",
  "scheduled_stopped", "queue_number_voided", "backup_number_remapped"
]);
const operationPattern = /^timeline:v[12]:[a-f0-9]{32}:[1-9][0-9]*$/;

export function timelineLogText(log: TaskLog) {
  return automaticTypes.has(log.logType) ? localizeStatusText(log.content) : log.content;
}

const primaryTypes = new Set(["work", "status", "restored", "created", "archived", "deleted", "merged"]);
const arrivalPattern = /^(重新加入|重新开启并加入) \d{4}-\d{2}-\d{2} 队列：(\d+)(（[\s\S]*）)?$/;
const exitPattern = /^退出 \d{4}-\d{2}-\d{2} 队列：\d+（([^）]+)）$/;

function queueExitMatches(primary: TaskLog, reason: string) {
  switch (primary.logType) {
    case "work":
      if (primary.content === "已记录本轮处理，事项进入暂缓队列") return reason === "本轮已处理";
      if (primary.content === "本轮已完成，事项整体结束") {
        return reason === "本轮已完成" || reason === "随所属任务一并完成";
      }
      return /^记录本次处理：[a-z_]+$/.test(primary.content) && reason === "记录本次处理并同步状态";
    case "archived":
      return primary.content === "事项已归档" && ["事项归档", "随所属任务一并归档"].includes(reason);
    case "deleted":
      return primary.content === "事项已移入回收站" && ["事项移入回收站", "随所属任务移入回收站"].includes(reason);
    default:
      return false;
  }
}

function projectOperation(records: TaskLog[], projection: Map<TaskLog, string | null>) {
  const queueRecords = records.filter(log => log.logType === "queue");
  const primaryRecords = records.filter(log => primaryTypes.has(log.logType));
  if (queueRecords.length > 1 || primaryRecords.length > 1) return;

  const [primary] = primaryRecords;
  const [queue] = queueRecords;
  const [arrival, arrivalAction, number, reason = ""] = queue?.content.match(arrivalPattern) ?? [];
  const exitReason = queue?.content.match(exitPattern)?.[1];
  const hasVoidedNumber = records.some(log => log.logType === "queue_number_voided");
  const combine = (first: TaskLog, second: TaskLog, text: string) => {
    const atOriginal = first.activityDisplay === "linked" || first.activityDisplay === "voided";
    const ordered = atOriginal || records.indexOf(first) < records.indexOf(second) ? [first, second] : [second, first];
    projection.set(ordered[0], text);
    projection.set(ordered[1], null);
  };

  if (primary?.logType === "created" && /^创建子任务(?:并取号|（未加入今日队列）)：/.test(primary.content)) {
    const relations = records.filter(log => log.logType === "relation");
    if (relations.length === 1 && relations[0].content.startsWith("设置所属任务：")) {
      combine(primary, relations[0], `${primary.content}；${relations[0].content}`);
    }
  } else if (primary?.logType === "restored" && primary.content === "事项已恢复并加入今日队列" &&
    arrival && reason === "（从回收站恢复）" && !hasVoidedNumber) {
    combine(primary, queue, `已从回收站恢复，加入待办队列：${number}`);
  } else if (primary?.logType === "status") {
    const status = primary.content.match(/^状态变更为：([a-z_]+)$/)?.[1];
    if (!status) return;
    const label = localizeStatusText(status);
    if (exitReason === `状态变更为 ${status}` && isDeferredStatus(status as TaskStatus) && !hasVoidedNumber) {
      combine(primary, queue, `${label}，移入暂缓事项`);
    } else if (label !== status) {
      projection.set(primary, `状态改为${label}`);
    }
  } else if (primary && exitReason && !hasVoidedNumber && queueExitMatches(primary, exitReason)) {
    combine(primary, queue, timelineLogText(primary));
  } else if (!primary && arrival && !hasVoidedNumber) {
    projection.set(queue, `${arrivalAction}待办队列：${number}${reason}`);
  } else if (primary?.logType === "merged") {
    projection.set(primary, timelineLogText(primary).replace(/，相关办理记录与历史记录已并入$/, ""));
  }
}

export function taskTimelineEntries(logs: TaskLog[]): TimelineEntry[] {
  const operations = new Map<string, TaskLog[]>();
  for (const log of logs) {
    if (!log.operationId || !operationPattern.test(log.operationId) || !automaticTypes.has(log.logType)) {
      continue;
    }

    const key = `${log.taskId}:${log.operationId}`;
    const existing = operations.get(key);
    if (existing) {
      existing.push(log);
    } else operations.set(key, [log]);
  }

  const projection = new Map<TaskLog, string | null>();
  for (const records of operations.values()) projectOperation(records, projection);
  return logs.flatMap(log => {
    const text = projection.get(log);
    return text === null || log.activityDisplay === "pairedVoidAudit" ? [] : [{ log, text: text ?? timelineLogText(log) }];
  });
}
