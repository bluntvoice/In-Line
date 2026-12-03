import * as events from "@tauri-apps/api/event";
import type { UnlistenFn } from "@tauri-apps/api/event";

export function checkInstallerMaintenance(): () => void {
  const subscriptions: UnlistenFn[] = [];
  let active = true;
  let pending: { nonce: string; previouslyInert: boolean } | undefined;

  function release(nonce?: string) {
    if (pending && (!nonce || pending.nonce === nonce)) {
      document.body.inert = pending.previouslyInert;
      pending = undefined;
    }
  }

  function subscribe(unlisten: UnlistenFn) {
    if (active) subscriptions.push(unlisten);
    else unlisten();
  }

  void (async () => {
    subscribe(await events.listen<string>("installer-maintenance-release", event => release(event.payload)));
    if (!active) return;
    subscribe(await events.listen<string>("installer-maintenance-check", event => {
      const nonce = event.payload;
      if (!active || !/^[a-f0-9]{64}$/.test(nonce)) return;
      const canStop = !pending && !document.querySelector('[role="dialog"], dialog[open], .modal-layer');
      if (canStop) {
        pending = { nonce, previouslyInert: document.body.inert };
        document.body.inert = true;
      }
      void events.emit(`installer-maintenance-ready-${nonce}`, canStop).catch(() => release(nonce));
    }));
  })().catch(() => release());

  return () => {
    active = false;
    subscriptions.forEach(unlisten => unlisten());
    release();
  };
}
