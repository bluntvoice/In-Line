import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { checkInstallerMaintenance } from "./installer-maintenance";

const events = vi.hoisted(() => ({
  listeners: new Map<string, (event: { payload: string }) => void>(),
  emitted: vi.fn(async () => {}),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, callback: (event: { payload: string }) => void) => {
    events.listeners.set(name, callback);
    return () => events.listeners.delete(name);
  },
  emit: events.emitted,
}));

const nonce = "a".repeat(64);
let body: { inert: boolean };
let selectors: Map<string, unknown>;

beforeEach(() => {
  events.listeners.clear();
  events.emitted.mockClear();
  body = { inert: false };
  selectors = new Map();
  vi.stubGlobal("document", { body, querySelector: (selector: string) => selectors.get(selector) ?? null });
});

afterEach(() => vi.unstubAllGlobals());

async function start(label: "main" | "floating") {
  const dispose = checkInstallerMaintenance(label);
  await Promise.resolve();
  return dispose;
}

function check() {
  events.listeners.get("installer-maintenance-check")?.({ payload: nonce });
}

describe("installer maintenance renderer", () => {
  it("keeps an unsaved timeline note editable and reports that to the main-window check", async () => {
    selectors.set(".log-compose input", { value: "待补充的处理备注" });
    const dispose = await start("main");
    check();
    expect(events.emitted).toHaveBeenCalledWith(`installer-maintenance-ready-${nonce}-main`, false);
    expect(body.inert).toBe(false);
    dispose();
  });

  it("refuses the floating-window check while an editor dialog is open", async () => {
    selectors.set('[role="dialog"], dialog[open], .modal-layer, .log-edit', {});
    const dispose = await start("floating");
    check();
    expect(events.emitted).toHaveBeenCalledWith(`installer-maintenance-ready-${nonce}-floating`, false);
    expect(body.inert).toBe(false);
    dispose();
  });

  it("protects an idle renderer until the same cancelled preparation releases it", async () => {
    const dispose = await start("main");
    check();
    expect(events.emitted).toHaveBeenCalledWith(`installer-maintenance-ready-${nonce}-main`, true);
    expect(body.inert).toBe(true);
    const release = events.listeners.get("installer-maintenance-release");
    release?.({ payload: "b".repeat(64) });
    expect(body.inert).toBe(true);
    release?.({ payload: nonce });
    expect(body.inert).toBe(false);
    dispose();
  });

  it("acknowledges a retried request without changing the frozen renderer or accepting a different nonce", async () => {
    const dispose = await start("main");
    check();
    check();
    const otherNonce = "b".repeat(64);
    events.listeners.get("installer-maintenance-check")?.({ payload: otherNonce });
    expect(events.emitted.mock.calls).toEqual([
      [`installer-maintenance-ready-${nonce}-main`, true],
      [`installer-maintenance-ready-${nonce}-main`, true],
      [`installer-maintenance-ready-${otherNonce}-main`, false],
    ]);
    expect(body.inert).toBe(true);
    events.listeners.get("installer-maintenance-release")?.({ payload: nonce });
    expect(body.inert).toBe(false);
    dispose();
  });
});
