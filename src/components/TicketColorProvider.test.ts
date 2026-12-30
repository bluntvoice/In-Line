import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../api";
import { DEFAULT_TICKET_COLORS } from "../lib/ticket-colors";
import { watchTicketColors } from "./TicketColorProvider";

vi.mock("../api", () => ({ api: { getTicketColors: vi.fn(), onDataChanged: vi.fn() } }));

describe("TicketColorProvider", () => {
  const colors = { ...DEFAULT_TICKET_COLORS, normal: "#123456" };
  const read = vi.mocked(api.getTicketColors);
  const update = vi.fn();
  const dispose = vi.fn();
  const request = { current: 0 };
  let stop: () => void;

  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("window", new EventTarget());
    vi.mocked(api.onDataChanged).mockReturnValue(dispose);
    read.mockRejectedValue(new Error("database not ready"));
    stop = watchTicketColors(request, update);
  });

  afterEach(() => {
    stop();
    vi.unstubAllGlobals();
    vi.useRealTimers();
    vi.resetAllMocks();
  });

  it("retries after 150, 500 and 1500 ms without flashing a warning", async () => {
    for (const [index, delay] of [150, 500, 1500].entries()) {
      await vi.advanceTimersByTimeAsync(delay - 1);
      expect(read).toHaveBeenCalledTimes(index + 1);
      expect(update).not.toHaveBeenCalled();
      if (index === 2) read.mockResolvedValue(JSON.stringify(colors));
      await vi.advanceTimersByTimeAsync(1);
      expect(read).toHaveBeenCalledTimes(index + 2);
    }
    expect(update).toHaveBeenCalledExactlyOnceWith({ colors, unavailable: false });
  });

  it.each(["focus", "data change"])("clears an exhausted warning on %s", async (event) => {
    await vi.advanceTimersByTimeAsync(2149);
    expect(update).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(update).toHaveBeenCalledExactlyOnceWith({ colors: DEFAULT_TICKET_COLORS, unavailable: true });
    read.mockResolvedValue(JSON.stringify(colors));
    if (event === "focus") window.dispatchEvent(new Event("focus"));
    else vi.mocked(api.onDataChanged).mock.calls[0][0]();
    await vi.advanceTimersByTimeAsync(0);
    expect(update).toHaveBeenLastCalledWith({ colors, unavailable: false });
  });

  it("ignores a pending retry after a successful save invalidates the request", async () => {
    await vi.advanceTimersByTimeAsync(100);
    ++request.current;
    await vi.runAllTimersAsync();
    expect(read).toHaveBeenCalledTimes(1);
    expect(update).not.toHaveBeenCalled();
  });

  it("disposes pending retries and listeners on unmount", async () => {
    await vi.advanceTimersByTimeAsync(100);
    stop();
    window.dispatchEvent(new Event("focus"));
    await vi.runAllTimersAsync();
    expect(dispose).toHaveBeenCalledOnce();
    expect(read).toHaveBeenCalledTimes(1);
    expect(update).not.toHaveBeenCalled();
  });
});
