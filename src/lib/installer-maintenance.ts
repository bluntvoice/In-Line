import * as events from "@tauri-apps/api/event";
import type { UnlistenFn } from "@tauri-apps/api/event";

export function checkInstallerMaintenance(label: "main" | "floating"): () => void {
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
      if (pending?.nonce === nonce) {
        void events.emit(`installer-maintenance-ready-${nonce}-${label}`, true).catch(() => undefined);
        return;
      }
      const note = document.querySelector<HTMLInputElement>(".log-compose input");
      const canStop = !pending && !note?.value.trim() &&
        !document.querySelector('[role="dialog"], dialog[open], .modal-layer, .log-edit');
      if (canStop) {
        pending = { nonce, previouslyInert: document.body.inert };
        document.body.inert = true;
      }
      void events.emit(`installer-maintenance-ready-${nonce}-${label}`, canStop).catch(() => release(nonce));
    }));
  })().catch(() => release());

  return () => {
    active = false;
    subscriptions.forEach(unlisten => unlisten());
    release();
  };
}
