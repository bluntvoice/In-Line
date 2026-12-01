import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "./api";
import type { BootstrapData, MasterData } from "./types";
import { commonContacts, commonDepartments } from "./lib/task-utils";
import TaskForm from "./components/TaskForm";

const emptyMasters: MasterData = { departments: [], taskTypes: [], contacts: [] };

export default function QuickAddWindow() {
  const [data, setData] = useState<BootstrapData | null>(null);
  const [error, setError] = useState("");
  const [formSession, setFormSession] = useState(0);
  const load = async () => {
    setError("");
    try { setData(await api.bootstrap()); }
    catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
  };
  useEffect(() => { void load(); return api.onDataChanged(() => void load()); }, []);
  useEffect(() => api.onNewTask(() => void load()), []);
  useEffect(() => api.onQuickAddClosed(() => setFormSession(value => value + 1)), []);
  const history = useMemo(() => data ? [...data.queue, ...data.archive].sort((a, b) => a.updatedAt.localeCompare(b.updatedAt)) : [], [data]);
  const departments = useMemo(() => commonDepartments(history), [history]);
  const contacts = useMemo(() => commonContacts(history), [history]);
  const close = useCallback(() => {
    void api.closeQuickAdd().catch(reason => setError(String(reason)));
  }, []);
  useEffect(() => {
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.defaultPrevented) {
        event.preventDefault();
        close();
      }
    };
    window.addEventListener("keydown", escape);
    return () => window.removeEventListener("keydown", escape);
  }, [close]);

  if (!data) return <main className="quick-add-loading"><img src="/inline-mark.svg"/><strong>{error ? "暂时无法载入新增页面" : "正在准备新增取号…"}</strong>{error && <><p>{error}</p><button className="button primary" onClick={() => void load()}>重试</button></>}</main>;
  return <div className="quick-add-window">
    {error && <p role="alert">{error}</p>}
    <TaskForm key={formSession} task={null} masters={data.masters ?? emptyMasters} commonDepartments={departments} commonContacts={contacts} onClose={close} onSaved={close}/>
  </div>;
}
