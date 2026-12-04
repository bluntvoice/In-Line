import { useEffect, useRef, useState } from "react";
import { api } from "../api";

const preference = "in-line-timeline-upgrade-notice-r1";

export default function TimelineUpgradeNotice() {
  const [visible, setVisible] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);

  useEffect(() => {
    let active = true;
    try {
      if (window.localStorage.getItem(preference) !== null) return;
    } catch {
      return;
    }
    void api.needsTimelineUpgradeNotice().then(needed => {
      if (!active) return;
      if (needed) setVisible(true);
      else window.localStorage.setItem(preference, "unneeded");
    }).catch(() => undefined);
    return () => { active = false; };
  }, []);

  useEffect(() => {
    const element = dialog.current;
    if (visible) element?.showModal();
    return () => element?.close();
  }, [visible]);

  const acknowledge = () => {
    try {
      window.localStorage.setItem(preference, "acknowledged");
    } catch {
      // The notice can still be dismissed in this session.
    }
    setVisible(false);
  };

  if (!visible) return null;
  return (
    <dialog ref={dialog} className="compact-dialog timeline-upgrade-notice" aria-labelledby="timeline-upgrade-title"
      onCancel={event => { event.preventDefault(); acknowledge(); }}>
      <header><h2 id="timeline-upgrade-title">事项时间线更新</h2></header>
      <form onSubmit={event => { event.preventDefault(); acknowledge(); }}>
        <p className="dialog-copy">本版本已优化事项时间线记录规则，减少重复的状态及队列变更信息。部分历史记录因采用旧版记录规则，仍可能显示多条相关信息，不影响事项数据及正常使用。</p>
        <footer><button className="button primary" autoFocus>知道了</button></footer>
      </form>
    </dialog>
  );
}
