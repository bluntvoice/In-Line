import { describe, expect, it } from "vitest";
import type { TaskLog } from "../types";
import { taskTimelineEntries } from "./task-timeline";

const makeLog = (id: number, logType: string, content: string, operationId?: string, taskId = 1): TaskLog => ({
  id, taskId, logType, content,
  operationId: operationId && `timeline:v2:${Array.from(operationId, c => c.charCodeAt(0).toString(16)).join("").padStart(32, "0")}:1`,
  createdAt: "2026-11-24T08:00:00+08:00"
});

describe("task timeline", () => {
  it("preserves the original work position and hides only the supported void audit", () => {
    const work = { ...makeLog(5, "work", "已记录本轮处理，事项进入暂缓队列", "handled"), activityDisplay: "linked" } as const;
    const logs = [
      makeLog(7, "queue", "退出 2026-12-01 队列：04（本轮已处理）", "handled"),
      makeLog(6, "note", "同一时段补正回执"),
      work,
      makeLog(4, "audit", "作废一条结构化处理活动"),
    ];
    const before = taskTimelineEntries(logs);
    const after = taskTimelineEntries([
      { ...makeLog(8, "audit", "作废一条结构化处理活动"), activityDisplay: "pairedVoidAudit" },
      ...logs.map(log => log.id === work.id ? { ...log, activityDisplay: "voided" as const } : log),
    ]);
    expect(before.map(row => row.log.id)).toEqual([6, 5, 4]);
    expect(after.map(row => row.log.id)).toEqual([6, 5, 4]);
    expect(after[1].log.activityDisplay).toBe("voided");
    expect(after[1].text).toBe(before[1].text);
    expect(after[2].log.activityDisplay).toBeUndefined();
  });

  it("shows reentry and a voided old number separately while hiding a proven processing exit", () => {
    const logs = [
      makeLog(8, "queue", "重新加入 2026-12-01 队列：04", "requeue"),
      makeLog(7, "queue_number_voided", "2026-11-25-08 已作废，永久不回收（重新加入今日队列）", "requeue"),
      makeLog(6, "work", "已记录本轮处理，事项进入暂缓队列", "handled"),
      makeLog(5, "queue", "退出 2026-12-01 队列：04（本轮已处理）", "handled"),
      makeLog(4, "note", "已发出补正通知", "handled"),
      makeLog(3, "work", "已记录本轮处理，事项进入暂缓队列"),
      makeLog(2, "queue", "退出 2026-12-01 队列：04（本轮已处理）"),
    ];
    const source = structuredClone(logs);
    const rows = taskTimelineEntries(logs);
    expect(rows.map(row => row.log.id)).toEqual([8, 7, 6, 4, 3, 2]);
    expect(rows.slice(0, 2).map(row => row.text)).toEqual([logs[0].content, logs[1].content]);
    expect(logs).toEqual(source);
  });

  it("keeps distinct outcomes and different queue numbers inside the same tagged group", () => {
    const logs = [
      makeLog(9, "work", "本轮已完成，事项整体结束", "mixed"),
      makeLog(8, "queue", "退出 2026-11-25 队列：04（本轮已完成）", "mixed"),
      makeLog(7, "work", "已记录本轮处理，事项进入暂缓队列", "mixed"),
      makeLog(6, "queue", "退出 2026-12-01 队列：04（本轮已处理）", "mixed"),
      makeLog(5, "status", "状态变更为：completed", "mixed"),
      makeLog(4, "queue", "重新开启并加入 2026-12-01 队列：05（收到补正材料）", "mixed"),
    ];
    const rows = taskTimelineEntries(logs);
    expect(rows.map(row => row.log.id)).toEqual([9, 8, 7, 6, 5, 4]);
    expect(rows.at(-1)?.text).toBe(logs.at(-1)?.content);
  });

  it("groups only matching operations, preserving notes, audit and same-time legacy rows", () => {
    const logs = [
      makeLog(10, "work", "已记录本轮处理，事项进入暂缓队列", "operation-2"),
      makeLog(9, "note", "保留 pending 原文", "operation-2"),
      makeLog(8, "work", "已记录本轮处理，事项进入暂缓队列", "operation-1"),
      makeLog(7, "queue", "退出 2026-11-24 队列：11（本轮已处理）", "operation-2"),
      makeLog(6, "queue", "退出 2026-11-24 队列：10（本轮已处理）", "operation-1"),
      makeLog(5, "audit", "作废一条结构化处理活动", "operation-1"),
      makeLog(4, "status", "状态变更为：processed"),
      makeLog(3, "queue", "退出 2026-11-24 队列：09"),
      makeLog(2, "work", "本轮已完成，事项整体结束", "operation-1", 2)
    ];
    const storedLogs = structuredClone(logs);
    const rows = taskTimelineEntries(logs);
    expect(rows.map(row => row.log.id)).toEqual([10, 9, 8, 5, 4, 3, 2]);
    expect(rows[1].text).toBe("保留 pending 原文");
    expect(rows[4].text).toBe("状态变更为：已处理");
    expect(rows[5].text).toBe(logs[7].content);
    expect(rows[0].text).toBe(rows[2].text);
    expect(logs).toEqual(storedLogs);
  });

  it("uses the queue number and distinguishes requeue, reopen and restore", () => {
    const queued = makeLog(8, "queue", "重新加入 2026-11-24 队列：10（继续办理）", "requeue");
    const opened = makeLog(7, "queue", "重新开启并加入 2026-11-24 队列：09", "reopen");
    const restored = makeLog(6, "restored", "事项已恢复并加入今日队列", "restore");
    const restoredQueue = makeLog(5, "queue", "重新加入 2026-11-24 队列：08（从回收站恢复）", "restore");
    const rows = taskTimelineEntries([queued, opened, restored, restoredQueue]);
    expect(rows.map(row => row.text)).toEqual([
      "重新加入待办队列：10（继续办理）", "重新开启并加入待办队列：09", "已从回收站恢复，加入待办队列：08"
    ]);
    expect(rows.map(row => row.log.id)).toEqual([8, 7, 6]);
  });

  it("selects the actual business outcome for grouped status, completion and subtask creation", () => {
    const rows = taskTimelineEntries([
      makeLog(7, "queue", "退出 2026-11-24 队列：11（状态变更为 waiting_materials）", "waiting"),
      makeLog(6, "status", "状态变更为：waiting_materials", "waiting"),
      makeLog(5, "work", "本轮已完成，事项整体结束", "completed"),
      makeLog(4, "queue", "退出 2026-11-24 队列：10（本轮已完成）", "completed"),
      makeLog(3, "relation", "设置所属任务：甲", "child"),
      makeLog(2, "created", "创建子任务并取号：20261124-10", "child")
    ]);
    expect(rows.map(row => row.text)).toEqual([
      "待补材料，移入暂缓事项", "本轮已完成，事项整体结束", "创建子任务并取号：20261124-10；设置所属任务：甲"
    ]);
  });

  it("keeps unknown and malformed rows independent and supports projected v1 groups", () => {
    const old = "timeline:v1:0123456789abcdef0123456789abcdef:91";
    const rows = taskTimelineEntries([
      {...makeLog(7, "work", "已记录本轮处理，事项进入暂缓队列"), operationId: old},
      {...makeLog(6, "queue", "退出 2026-11-24 队列：11（本轮已处理）"), operationId: old},
      {...makeLog(4, "future_unknown", "pending"), operationId: old},
      {...makeLog(2, "queue", "原始历史"), operationId: "timeline:v2:bad:1"},
    ]);
    expect(rows.map(row => row.log.id)).toEqual([7, 4, 2]);
    expect(rows[0].text).toBe("已记录本轮处理，事项进入暂缓队列");
    expect(rows[1].text).toBe("pending");
    expect(rows[2].text).toBe("原始历史");
  });

  it("keeps an exit whose reason cannot be tied to the tagged work", () => {
    const logs = [
      makeLog(2, "work", "已记录本轮处理，事项进入暂缓队列", "handled"),
      makeLog(1, "queue", "退出 2026-12-01 队列：04（修改加入日期）", "handled"),
    ];
    expect(taskTimelineEntries(logs).map(row => row.log.id)).toEqual([2, 1]);
  });
});
